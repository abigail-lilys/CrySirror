// SPDX-License-Identifier: MPL-2.0
//! LUCA System sector archives. Native numeric IDs are local to a mount.
//! Harmonia FHD Win64 reads the descriptor list and aligned directory at
//! RVA 0xE6470, binds names at 0xE6170 and consumes sector/size pairs at 0xE6720.
use crate::{Archive, ArchiveEntry, ArchiveFormat, DecodeContext, Probe, read_exact_at, subrange};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::AssetReader,
    state::ClientId,
};
use std::{collections::BTreeMap, sync::Arc};

pub struct LucaPak;

/// Select one complete Vorbis stream from a LUCA OGGPAK directory.
/// The Win32 banks contain separate 44.1 and 48 kHz encodings, each
/// preceded by a sample rate and byte length. Never concatenate them.
pub fn ogg_variant(data: &[u8], preferred: u32) -> Result<&[u8]> {
    let mut rest = data
        .strip_prefix(b"OGGPAK\0")
        .context("missing OGGPAK signature")?;
    let mut selected = None;
    let mut rates = std::collections::BTreeSet::new();
    while !rest.is_empty() {
        let head = rest.split_off(..8).context("short OGGPAK header")?;
        let rate = word(head, 0);
        ensure!(
            (8000..=192000).contains(&rate) && rates.len() < 16 && rates.insert(rate),
            "invalid OGGPAK rate table"
        );
        let stream = rest
            .split_off(..word(head, 4) as usize)
            .context("truncated OGGPAK stream")?;
        ensure!(
            stream.starts_with(b"OggS\0\x02")
                && stream.len() >= 44
                && stream[26] == 1
                && stream[27] >= 30
                && stream.len() >= 28 + usize::from(stream[27])
                && &stream[28..35] == b"\x01vorbis"
                && word(stream, 40) == rate,
            "invalid OGGPAK Vorbis header"
        );
        if selected.is_none() || rate == preferred {
            selected = Some(stream);
        }
    }
    selected.context("empty OGGPAK")
}
const PREFIX: usize = 34;

fn word(data: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap())
}

fn prefix(source: &dyn AssetReader, classic: bool) -> Result<Option<[u8; PREFIX]>> {
    let total = source.len()?;
    if total < PREFIX as u64 {
        return Ok(None);
    }
    let mut bytes = [0; PREFIX];
    read_exact_at(source, 0, &mut bytes)?;
    let size = word(&bytes, 0);
    let count = word(&bytes, 4);
    let unit = word(&bytes, 12);
    let valid = matches!(unit, 4 | 2048)
        && size % unit == 0
        && u64::from(size) <= total
        && count > 0
        && count <= size / 8
        && word(&bytes, 8).checked_add(count - 1).is_some()
        && (matches!(bytes[32], 1..=8) && matches!(bytes[33], 6 | 7)
            || classic && bytes[32] <= 8 && matches!(bytes[33], 0..=3 | 6 | 7))
        && bytes[20..32] == [0; 12];
    Ok(valid.then_some(bytes))
}

impl ArchiveFormat for LucaPak {
    fn id(&self) -> &'static str {
        "luca/pak"
    }
    fn probe(&self, source: &dyn AssetReader) -> Result<Probe> {
        Ok(if prefix(source, false)?.is_some() {
            Probe { confidence: 80 }
        } else {
            Probe::NO
        })
    }

    fn open(&self, source: Arc<dyn AssetReader>, cx: &DecodeContext) -> Result<Box<dyn Archive>> {
        Self::open_named(source, cx, false)
    }
}

impl LucaPak {
    /// Classic numeric or Shift-JIS directories, including the pre-attribute layout.
    /// Only use for releases with an explicit legacy script profile.
    pub fn open_classic(
        source: Arc<dyn AssetReader>,
        cx: &DecodeContext,
    ) -> Result<Box<dyn Archive>> {
        Self::open_named(source, cx, true)
    }

    fn open_named(
        source: Arc<dyn AssetReader>,
        cx: &DecodeContext,
        classic: bool,
    ) -> Result<Box<dyn Archive>> {
        cx.check_cancelled()?;
        let h = prefix(source.as_ref(), classic)?.context("unsupported LUCA PAK header")?;
        let size = word(&h, 0) as usize;
        let count = word(&h, 4) as usize;
        let first = word(&h, 8);
        let unit = u64::from(word(&h, 12));
        ensure!(
            size as u64 <= cx.limits.max_index_size && count <= cx.limits.max_entries,
            "LUCA PAK index budget"
        );
        let descriptors = usize::from(h[32]);
        let start = (PREFIX + 6 * descriptors).next_multiple_of(4);
        let table = start + 4;
        let rows = table
            .checked_add(count * 8)
            .context("LUCA directory size")?;
        let fixed = rows
            .checked_add(if h[33] & 1 != 0 {
                count.checked_mul(12).context("LUCA dimensions")?
            } else {
                0
            })
            .context("LUCA directory size")?;
        let named = h[33] & 2 != 0;
        ensure!(
            fixed < size || (!named && fixed == size),
            "truncated LUCA PAK directory"
        );
        let mut data = vec![0; size];
        data[..PREFIX].copy_from_slice(&h);
        read_exact_at(source.as_ref(), PREFIX as u64, &mut data[PREFIX..])?;
        let names = word(&data, start) as usize;
        let extra = word(&h, 16) as usize;
        ensure!(
            if named {
                names >= fixed && names < size && (extra == 0 && names == fixed || extra == fixed)
            } else {
                names == 0 && extra == 0
            },
            "LUCA PAK name table overlaps index"
        );
        let mut end = size;
        // In image banks attribute 1 is the base image for a differential
        // picture (Harmonia RVA 0x1E9FF0, lookup via 0xCBF90). Preserve
        // the word without giving it picture semantics in other banks.
        let mut links = None;
        // Win64 0x1539B0 sign-extends the low byte of attribute 2.
        // Keep the raw byte here. Its units depend on the bank.
        let mut attr2 = None;
        let mut variants = None;
        // Attribute 10 is an opaque 64-bit entry tag. The FHD scenario
        // loader compares it with the saved tag through 0xCBF90.
        let mut tags = None;
        for at in (PREFIX..PREFIX + descriptors * 6).step_by(6) {
            let width = data[at + 1] as usize;
            let offset = word(&data, at + 2) as usize;
            ensure!(
                width != 0
                    && offset >= fixed
                    && offset > names
                    && offset <= size
                    && count <= (size - offset) / width,
                "LUCA PAK attribute range"
            );
            if data[at] == 1 && width == 2 {
                ensure!(links.replace(offset).is_none(), "duplicate LUCA link table");
            }
            if data[at] == 2 && width == 1 {
                ensure!(
                    attr2.replace(offset).is_none(),
                    "duplicate LUCA attribute 2"
                );
            }
            if data[at] == 3 && width == 1 {
                ensure!(
                    variants.replace(offset).is_none(),
                    "duplicate LUCA variant table"
                );
            }
            if data[at] == 10 && width == 8 {
                ensure!(tags.replace(offset).is_none(), "duplicate LUCA tag table");
            }
            end = end.min(offset);
        }
        let mut strings = data[names..end].split(|b| *b == 0);
        let mut entries = Vec::with_capacity(count);
        let mut lookup = BTreeMap::new();
        let mut offsets = Vec::with_capacity(count);
        let mut prev = size as u64;
        let total = source.len()?;
        for index in 0..count {
            if index % 256 == 0 {
                cx.check_cancelled()?;
            }
            let id = first + index as u32;
            let raw = if named {
                strings.next().context("missing LUCA name")?
            } else {
                &[]
            };
            let path = if !named {
                std::borrow::Cow::Owned(id.to_string())
            } else if classic {
                encoding_rs::SHIFT_JIS
                    .decode_without_bom_handling_and_without_replacement(raw)
                    .context("invalid LUCA Shift-JIS name")?
            } else {
                std::borrow::Cow::Borrowed(std::str::from_utf8(raw)?)
            };
            let path = path.as_ref();
            ensure!(
                !path.is_empty()
                    && !path.contains(['/', '\\'])
                    && !path.chars().any(char::is_control)
                    && VfsPath::new(Mount::Asset, path)?.relative() == path,
                "invalid LUCA name at {id}"
            );
            ensure!(
                lookup.insert(path.to_ascii_lowercase(), id).is_none(),
                "duplicate LUCA name at {id}"
            );
            let at = table + index * 8;
            let offset = u64::from(word(&data, at)) * unit;
            let len = u64::from(word(&data, at + 4));
            ensure!(
                len > 0
                    && len <= cx.limits.max_entry_size
                    && offset >= prev
                    && offset + len <= total,
                "LUCA PAK entry {id} range"
            );
            prev = offset + len;
            offsets.push(offset);
            let link = links.map(|pos| {
                let at = pos + 2 * index;
                u16::from_le_bytes([data[at], data[at + 1]])
            });
            let mut metadata = serde_json::Value::Null;
            if let Some(id) = link.filter(|v| *v != 0) {
                metadata["luca_link"] = id.into();
            }
            if let Some(n) = attr2.map(|pos| data[pos + index]).filter(|v| *v != 0) {
                metadata["luca_attr2"] = n.into();
            }
            if let Some(n) = variants.map(|pos| data[pos + index]).filter(|v| *v != 0) {
                metadata["luca_variants"] = n.into();
            }
            if let Some(pos) = tags {
                let at = pos + 8 * index;
                metadata["luca_tag"] = u64::from_le_bytes(data[at..at + 8].try_into()?).into();
            }
            entries.push(ArchiveEntry {
                id,
                path: path.to_owned(),
                size: len,
                stored_size: len,
                metadata,
            });
        }
        ensure!(
            if !named {
                true
            } else if classic {
                data.get(names..end).is_some_and(|s| s.last() == Some(&0))
                    && strings.all(|part| part.is_empty())
            } else {
                strings.next() == Some(&[][..]) && strings.next().is_none()
            },
            "LUCA PAK name terminator"
        );
        Ok(Box::new(Pak {
            source,
            client: cx.client,
            first,
            entries,
            lookup,
            offsets,
        }))
    }
}

struct Pak {
    source: Arc<dyn AssetReader>,
    client: ClientId,
    first: u32,
    entries: Vec<ArchiveEntry>,
    lookup: BTreeMap<String, u32>,
    offsets: Vec<u64>,
}

impl Archive for Pak {
    fn entries(&self) -> &[ArchiveEntry] {
        &self.entries
    }
    fn entry_metadata(&self, id: u32) -> serde_json::Value {
        id.checked_sub(self.first)
            .and_then(|slot| self.entries.get(slot as usize))
            .map(|entry| entry.metadata.clone())
            .unwrap_or_default()
    }
    fn resolve(&self, path: &str) -> Option<u32> {
        self.lookup.get(&path.to_ascii_lowercase()).copied()
    }
    fn open(&self, id: u32, cx: &DecodeContext) -> Result<Arc<dyn AssetReader>> {
        cx.check_cancelled()?;
        ensure!(cx.client == self.client, "LUCA PAK client mismatch");
        let slot = id.checked_sub(self.first).context("LUCA PAK id")? as usize;
        let entry = self.entries.get(slot).context("LUCA PAK id")?;
        ensure!(entry.size <= cx.limits.max_entry_size, "LUCA entry budget");
        subrange(self.source.clone(), self.offsets[slot], entry.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::service::MemoryAssetReader;
    fn pak() -> Vec<u8> {
        let mut b = vec![0; 76];
        for (at, v) in [
            (0, 72u32),
            (4, 1),
            (8, 990),
            (12, 4),
            (36, 61),
            (40, 52),
            (44, 18),
            (48, 4),
        ] {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        b[32..36].copy_from_slice(&[1, 6, 10, 8]);
        b[52..61].copy_from_slice(b"test.bin\0");
        b[72..76].copy_from_slice(b"data");
        b
    }
    fn open(data: Vec<u8>, cx: &DecodeContext) -> Result<Box<dyn Archive>> {
        LucaPak.open(Arc::new(MemoryAssetReader(data.into())), cx)
    }
    #[test]
    fn native_ids_and_scoped_subranges() -> Result<()> {
        let mut cx = DecodeContext::new(ClientId(2));
        let archive = open(pak(), &cx)?;
        assert_eq!(archive.resolve("TEST.BIN"), Some(990));
        assert_eq!(archive.entries()[0].id, 990);
        assert_eq!(
            crate::read_all(archive.open(990, &cx)?.as_ref(), 4)?,
            b"data"
        );
        assert!(archive.open(0, &cx).is_err());
        assert!(archive.open(990, &DecodeContext::new(ClientId(3))).is_err());
        cx.limits.max_entry_size = 3;
        assert!(archive.open(990, &cx).is_err());
        cx.limits.max_index_size = 71;
        cx.limits.max_entry_size = 4;
        assert!(open(pak(), &cx).is_err());
        Ok(())
    }
    #[test]
    fn entry_tag_preserves_all_bits_at_an_unaligned_offset() -> Result<()> {
        let mut data = pak();
        let tag = 0xfedcba9876543210u64;
        data[61..69].copy_from_slice(&tag.to_le_bytes());
        let archive = open(data, &DecodeContext::new(ClientId(1)))?;
        assert_eq!(archive.entry_metadata(990)["luca_tag"].as_u64(), Some(tag));
        assert!(archive.entry_metadata(991).is_null());
        Ok(())
    }
    #[test]
    fn link_words_do_not_change_payload_ids() -> Result<()> {
        let mut data = pak();
        data[34..36].copy_from_slice(&[1, 2]);
        data[61..63].copy_from_slice(&1013u16.to_le_bytes());
        let cx = DecodeContext::new(ClientId(1));
        let archive = open(data, &cx)?;
        assert_eq!(archive.entry_metadata(990)["luca_link"], 1013);
        assert!(archive.entry_metadata(1013).is_null());
        let mut data = pak();
        data[34..36].copy_from_slice(&[3, 1]);
        data[61] = 3;
        let archive = open(data, &cx)?;
        assert_eq!(archive.entry_metadata(990)["luca_variants"], 3);
        assert!(archive.entry_metadata(990)["luca_link"].is_null());
        Ok(())
    }
    #[test]
    fn attribute_two_retains_raw_bytes_and_scoped_ids() -> Result<()> {
        let mut data = pak();
        data[34..36].copy_from_slice(&[2, 1]);
        data[61] = 0xe8;
        let archive = open(data, &DecodeContext::new(ClientId(1)))?;
        assert_eq!(archive.entry_metadata(990)["luca_attr2"], 0xe8);
        for id in [989, 991, u32::MAX] {
            assert!(archive.entry_metadata(id).is_null());
        }
        Ok(())
    }
    #[test]
    fn classic_names_require_explicit_profile_and_valid_terminators() -> Result<()> {
        let cx = DecodeContext::new(ClientId(3));
        let mut data = vec![0u8; 56];
        for (pos, value) in [
            (0, 52u32),
            (4, 1),
            (8, 42),
            (12, 4),
            (32, 0x200),
            (36, 48),
            (40, 13),
            (44, 4),
        ] {
            data[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
        }
        data[48..50].copy_from_slice(&[0x82, 0xa0]);
        assert!(open(data.clone(), &cx).is_err());
        let classic =
            |v: Vec<u8>| LucaPak::open_classic(Arc::new(MemoryAssetReader(v.into())), &cx);
        let bank = classic(data.clone())?;
        assert_eq!(bank.resolve("あ"), Some(42));
        assert!(bank.open(42, &DecodeContext::new(ClientId(1))).is_err());
        for (at, value) in [(49, 0), (51, 1), (36, 20), (44, 80), (48, b'/')] {
            let mut invalid = data.clone();
            invalid[at] = value;
            assert!(classic(invalid).is_err(), "{at}");
        }
        Ok(())
    }
    #[test]
    fn numeric_directory_keeps_archive_ids_and_attribute_offsets() -> Result<()> {
        let cx = DecodeContext::new(ClientId(2));
        let mut bytes = vec![0u8; 60];
        for (pos, n) in [
            (0, 56u32),
            (4, 1),
            (8, 65000),
            (12, 4),
            (36, 52),
            (44, 14),
            (48, 4),
        ] {
            bytes[pos..pos + 4].copy_from_slice(&n.to_le_bytes());
        }
        bytes[32..36].copy_from_slice(&[1, 0, 1, 2]);
        bytes[52] = 42;
        let mount = |v: Vec<u8>| LucaPak::open_classic(Arc::new(MemoryAssetReader(v.into())), &cx);
        let bank = mount(bytes.clone())?;
        assert_eq!(bank.resolve("65000"), Some(65000));
        assert_eq!(bank.entry_metadata(65000)["luca_link"], 42);
        assert!(open(bytes.clone(), &cx).is_err());
        bytes[36] = 48;
        assert!(mount(bytes).is_err());
        Ok(())
    }

    #[test]
    fn ogg_variant_checks_every_length_and_rate_before_returning() -> Result<()> {
        fn header(rate: u32) -> Vec<u8> {
            let mut stream = vec![0; 58];
            stream[..6].copy_from_slice(b"OggS\0\x02");
            stream[26..35].copy_from_slice(b"\x01\x1e\x01vorbis");
            stream[40..44].copy_from_slice(&rate.to_le_bytes());
            [
                rate.to_le_bytes().to_vec(),
                58u32.to_le_bytes().to_vec(),
                stream,
            ]
            .concat()
        }
        let first = header(44100);
        let second = header(48000);
        let mut bytes = [b"OGGPAK\0".as_slice(), &first, &second].concat();
        assert_eq!(ogg_variant(&bytes, 48000)?, &second[8..]);
        assert_eq!(ogg_variant(&bytes, 32000)?, &first[8..]);
        assert!(ogg_variant(&bytes[..bytes.len() - 1], 44100).is_err());
        let mut truncated = bytes.clone();
        truncated[7 + 8 + 27] = 31;
        assert!(ogg_variant(&truncated, 48000).is_err());
        bytes.extend(first);
        assert!(ogg_variant(&bytes, 48000).is_err());
        Ok(())
    }

    #[test]
    fn damaged_offsets_names_and_payloads_fail() {
        let cx = DecodeContext::new(ClientId(2));
        for (at, value) in [
            (32, 9),
            (36, 1),
            (40, 55),
            (44, 17),
            (48, 5),
            (52, b'/'),
            (60, b'x'),
        ] {
            let mut data = pak();
            data[at] = value;
            assert!(open(data, &cx).is_err(), "{at}");
        }
        for end in 0..76 {
            assert!(open(pak()[..end].to_vec(), &cx).is_err());
        }
    }
}
