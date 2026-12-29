// SPDX-License-Identifier: MIT
//! Synthetic BSA fixtures. The index sits at the tail of the archive just as
//! in the retail files; no game data is stored in the repository.
use crysirror_bishop::archive::{
    BsaArchive, BsaFormat, NAMES_LIMIT, composition_parts, link_target, register_formats,
};
use crysirror_core::{
    service::{AssetReader, MemoryAssetReader},
    state::ClientId,
};
use crysirror_resource::{Archive, DecodeContext, FormatRegistry, read_all};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

enum Item {
    Dir(String),
    Up,
    File {
        name: String,
        data: Vec<u8>,
        /// Reuse the data extent of an earlier file item, as `define.bsa`
        /// does for `ev01_008/009/011_3anim_sc.txt`.
        shared: Option<usize>,
    },
}

fn file(name: &str, data: &[u8]) -> Item {
    Item::File {
        name: name.into(),
        data: data.to_vec(),
        shared: None,
    }
}

fn shared(name: &str, source: usize, size: usize) -> Item {
    Item::File {
        name: name.into(),
        data: vec![0u8; size],
        shared: Some(source),
    }
}

fn dir(name: &str) -> Item {
    Item::Dir(name.into())
}

/// Build a complete BSA: 16-byte header, data area, then the index at the
/// tail. Versions 1 and 2 keep fixed 0x20-byte names in 0x28-byte records;
/// version 3 uses 12-byte records and a name area after the entry array.
fn build_bsa(version: u16, items: &[Item]) -> Vec<u8> {
    let mut extents: Vec<(u64, u64)> = Vec::new();
    let mut data = Vec::new();
    let mut file_index = 0usize;
    for item in items {
        if let Item::File {
            data: bytes,
            shared: share,
            ..
        } = item
        {
            match share {
                Some(source) => {
                    let (offset, size) = extents[*source];
                    assert_eq!(size, bytes.len() as u64, "shared extent size");
                    extents.push((offset, size));
                }
                None => {
                    let offset = 16 + data.len() as u64;
                    data.extend_from_slice(bytes);
                    extents.push((offset, bytes.len() as u64));
                }
            }
            file_index += 1;
        }
    }
    assert_eq!(file_index, extents.len());

    let mut out = vec![0u8; 16];
    out.extend_from_slice(&data);
    let index_offset = out.len() as u32;
    let mut files = 0usize;
    if version < 3 {
        for item in items {
            let mut record = [0u8; 0x28];
            let name = item_name(item);
            assert!(name.len() < 0x20, "the name must fit the fixed field");
            record[..name.len()].copy_from_slice(name.as_bytes());
            if let Item::File { .. } = item {
                let (offset, size) = extents[files];
                record[0x20..0x24].copy_from_slice(&(offset as u32).to_le_bytes());
                record[0x24..0x28].copy_from_slice(&(size as u32).to_le_bytes());
                files += 1;
            }
            out.extend_from_slice(&record);
        }
    } else {
        let mut names = Vec::new();
        let mut name_offsets = Vec::with_capacity(items.len());
        for item in items {
            name_offsets.push(names.len() as i32);
            names.extend_from_slice(item_name(item).as_bytes());
            names.push(0);
        }
        for (i, item) in items.iter().enumerate() {
            let (offset, size) = if let Item::File { .. } = item {
                let extent = extents[files];
                files += 1;
                extent
            } else {
                (0, 0)
            };
            out.extend_from_slice(&name_offsets[i].to_le_bytes());
            out.extend_from_slice(&(offset as u32).to_le_bytes());
            out.extend_from_slice(&(size as u32).to_le_bytes());
        }
        out.extend_from_slice(&names);
    }
    out[..5].copy_from_slice(b"BSArc");
    out[8..10].copy_from_slice(&(version as i16).to_le_bytes());
    out[10..12].copy_from_slice(&(items.len() as i16).to_le_bytes());
    out[12..16].copy_from_slice(&index_offset.to_le_bytes());
    out
}

fn item_name(item: &Item) -> String {
    match item {
        Item::Dir(name) => format!(">{name}"),
        Item::Up => "<".into(),
        Item::File { name, .. } => name.clone(),
    }
}

fn source(bytes: Vec<u8>) -> Arc<dyn AssetReader> {
    Arc::new(MemoryAssetReader(Arc::from(bytes)))
}

fn context() -> DecodeContext {
    DecodeContext::new(ClientId(1))
}

fn registry() -> FormatRegistry {
    let mut registry = FormatRegistry::default();
    register_formats(&mut registry).unwrap();
    registry
}

#[test]
fn bishop_bsa_v3_index_reads_tail_entry() {
    let bytes = build_bsa(
        3,
        &[
            dir("bg"),
            file("a.bsg", b"\x01\x02\x03"),
            Item::Up,
            file("b.bin", b"\x09"),
            file("c.txt", b"\x07\x08"),
        ],
    );
    let source = source(bytes.clone());
    let context = context();
    let registry = registry();
    let matches = registry.probe(source.clone(), &context).unwrap();
    assert!(
        matches
            .iter()
            .any(|(id, probe)| *id == "bishop/bsa" && probe.confidence == 100),
        "probe must recognise the BSA header: {matches:?}"
    );
    let (id, mounted) = registry
        .open(source.clone(), Some("bishop/bsa"), &context)
        .unwrap();
    assert_eq!(id, "bishop/bsa");
    let paths: Vec<_> = mounted
        .entries()
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(paths, ["bg/a.bsg", "b.bin", "c.txt"]);
    let entry = mounted.resolve("c.txt").unwrap();
    let reader = mounted.open(entry, &context).unwrap();
    assert_eq!(read_all(reader.as_ref(), 1 << 20).unwrap(), b"\x07\x08");

    let index = BsaFormat::read_index(source.as_ref(), NAMES_LIMIT).unwrap();
    assert_eq!(index.version, 3);
    assert_eq!(index.entries.last().unwrap().path, "c.txt");
    assert_eq!(index.entries.last().unwrap().size, 2);

    let archive = BsaArchive::open(source.clone(), &context).unwrap();
    assert_eq!(archive.entry("bg/a.bsg").unwrap().size, 3);
    assert_eq!(archive.read("b.bin").unwrap(), b"\x09");
}

#[test]
fn bishop_bsa_index_read_is_bounded() {
    let payload = vec![0x5Au8; 1 << 20];
    let bytes = build_bsa(
        3,
        &[
            Item::File {
                name: "big.bin".into(),
                data: payload,
                shared: None,
            },
            file("tail.txt", b"hello"),
        ],
    );
    let reads = Arc::new(AtomicU64::new(0));
    let source = CountingReader {
        inner: MemoryAssetReader(Arc::from(bytes.clone())),
        reads: reads.clone(),
    };
    let index = BsaFormat::read_index(&source, NAMES_LIMIT).unwrap();
    assert_eq!(index.entries.len(), 2);
    // header + two 12-byte records + "big.bin\0tail.txt\0"
    let bound = 16 + 2 * 12 + 18;
    let total = reads.load(Ordering::Relaxed);
    assert!(
        total <= bound,
        "index read {total} bytes, more than the {bound}-byte bounded plan"
    );
    assert!(
        total < bytes.len() as u64,
        "index read must not consume the whole archive"
    );
}

struct CountingReader {
    inner: MemoryAssetReader,
    reads: Arc<AtomicU64>,
}

impl AssetReader for CountingReader {
    fn len(&self) -> crysirror_core::Result<u64> {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, output: &mut [u8]) -> crysirror_core::Result<usize> {
        let count = self.inner.read_at(offset, output)?;
        self.reads.fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

#[test]
fn bishop_bsa_entry_identity_is_path_scoped() {
    let bytes = build_bsa(
        3,
        &[
            dir("dup"),
            file("one.txt", b"\xAA\xBB"),
            shared("two.txt", 0, 2),
            file("three.txt", b"\xCC"),
        ],
    );
    let source = source(bytes);
    let context = context();
    let archive = BsaArchive::open(source, &context).unwrap();
    assert_eq!(archive.entries().len(), 3, "no de-duplication by offset");
    let one = archive.entry("dup/one.txt").unwrap();
    let two = archive.entry("dup/two.txt").unwrap();
    let three = archive.entry("dup/three.txt").unwrap();
    assert_eq!(one.offset, two.offset);
    assert_ne!(one.offset, three.offset);
    assert_ne!(one.path, two.path);
    let a = archive.resolve("dup/one.txt").unwrap();
    let b = archive.resolve("dup/two.txt").unwrap();
    assert_ne!(a, b);
    assert_eq!(archive.read("dup/one.txt").unwrap(), b"\xAA\xBB");
    assert_eq!(
        archive.read("dup/one.txt").unwrap(),
        archive.read("dup/two.txt").unwrap()
    );
    let reader = archive.open(b, &context).unwrap();
    assert_eq!(read_all(reader.as_ref(), 1 << 20).unwrap(), b"\xAA\xBB");
}

#[test]
fn bishop_bsa_rejects_truncated_index() {
    let bytes = build_bsa(3, &[file("a.txt", b"abc"), file("b.txt", b"de")]);
    // Cutting the trailing NUL of the name area must fail by name.
    let mut cut = bytes.clone();
    cut.pop();
    let error = BsaFormat::read_index(source(cut).as_ref(), NAMES_LIMIT).unwrap_err();
    assert!(
        format!("{error:#}").contains("BSA"),
        "expected a named BSA failure, got {error:#}"
    );
    // Cutting into the entry array must fail before any name is decoded.
    let index_offset = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let mut cut = bytes.clone();
    cut.truncate(index_offset + 6);
    let error = BsaFormat::read_index(source(cut).as_ref(), NAMES_LIMIT).unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains("BSA") && message.contains("truncated"),
        "expected a truncation failure, got {message}"
    );
    // A name offset outside the area is rejected explicitly.
    let mut offset = bytes.clone();
    offset[index_offset..index_offset + 4].copy_from_slice(&9999i32.to_le_bytes());
    let error = BsaFormat::read_index(source(offset).as_ref(), NAMES_LIMIT).unwrap_err();
    assert!(
        format!("{error:#}").contains("outside"),
        "expected an out-of-area name offset, got {error:#}"
    );
}

#[test]
fn bishop_bsa_reopen_is_consistent() {
    let bytes = build_bsa(
        3,
        &[
            dir("map"),
            file("a.txt", b"one"),
            file("b.txt", b"two"),
            Item::Up,
            file("c.bin", b"three"),
        ],
    );
    let context = context();
    let first = BsaArchive::open(source(bytes.clone()), &context).unwrap();
    let second = BsaArchive::open(source(bytes.clone()), &context).unwrap();
    assert_eq!(first.index(), second.index());
    let summary = |archive: &BsaArchive| -> Vec<(u32, String, u64)> {
        archive
            .entries()
            .iter()
            .map(|entry| (entry.id, entry.path.clone(), entry.size))
            .collect()
    };
    assert_eq!(summary(&first), summary(&second));
    assert_eq!(first.read("map/a.txt").unwrap(), b"one");
    assert_eq!(second.read("map/a.txt").unwrap(), b"one");
    let registry = registry();
    let first = registry
        .open(source(bytes.clone()), None, &context)
        .unwrap()
        .1;
    let second = registry
        .open(source(bytes), None, &context)
        .unwrap()
        .1;
    assert_eq!(summary_entries(first.entries()), summary_entries(second.entries()));
}

fn summary_entries(entries: &[crysirror_resource::ArchiveEntry]) -> Vec<(u32, String, u64)> {
    entries
        .iter()
        .map(|entry| (entry.id, entry.path.clone(), entry.size))
        .collect()
}

#[test]
fn bishop_unknown_archive_profile_rejected() {
    for version in [0u16, 4, 0x7FFF] {
        let mut bytes = build_bsa(3, &[file("a.txt", b"x")]);
        bytes[8..10].copy_from_slice(&(version as i16).to_le_bytes());
        let error = BsaFormat::read_index(source(bytes.clone()).as_ref(), NAMES_LIMIT)
            .expect_err("unknown version must fail");
        assert!(
            format!("{error:#}").contains(&format!("unsupported BSA index version {version}")),
            "unexpected error for version {version}: {error:#}"
        );
        let matches = registry().probe(source(bytes), &context()).unwrap();
        assert!(
            !matches.iter().any(|(id, _)| *id == "bishop/bsa"),
            "probe must not claim version {version}"
        );
    }
    let mut bytes = build_bsa(3, &[file("a.txt", b"x")]);
    bytes[4] = b'x';
    let error = BsaFormat::read_index(source(bytes).as_ref(), NAMES_LIMIT)
        .expect_err("bad marker byte must fail");
    assert!(format!("{error:#}").contains("signature"), "{error:#}");
    // The reference compares the marker as a 16-bit word, so the padding byte
    // after it must be zero.
    let mut bytes = build_bsa(3, &[file("a.txt", b"x")]);
    bytes[5] = 1;
    let error = BsaFormat::read_index(source(bytes.clone()).as_ref(), NAMES_LIMIT)
        .expect_err("non-zero padding after the marker must fail");
    assert!(format!("{error:#}").contains("signature"), "{error:#}");
    assert!(
        !registry()
            .probe(source(bytes), &context())
            .unwrap()
            .iter()
            .any(|(id, _)| *id == "bishop/bsa"),
        "probe must not claim a header whose padding byte is set"
    );
}

#[test]
fn bishop_bsa_v1_and_v2_indexes_read_fixed_names() {
    for version in [1u16, 2] {
        let bytes = build_bsa(
            version,
            &[
                dir("map"),
                file("date.txt", b"date"),
                Item::Up,
                file("root.bin", b"root"),
            ],
        );
        let index = BsaFormat::read_index(source(bytes).as_ref(), NAMES_LIMIT).unwrap();
        assert_eq!(index.version, version);
        let paths: Vec<_> = index.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["map/date.txt", "root.bin"]);
        assert_eq!(index.entries[0].size, 4);
    }
}

#[test]
fn bishop_link_target_strips_line_endings() {
    assert_eq!(link_target(b"co010011\r\n").unwrap(), "co010011");
    assert_eq!(link_target(b"co010011\n").unwrap(), "co010011");
    assert_eq!(link_target(b"co010011").unwrap(), "co010011");
    for bad in [&b""[..], b"\r\n", b"dir/name", b"dir\\name"] {
        assert!(link_target(bad).is_err(), "{bad:?} must fail");
    }
}

#[test]
fn bishop_composition_rejects_zero_layer_count() {
    let mut composition = vec![0u8; 0x20];
    composition[..16].copy_from_slice(b"BSS-Composition\0");
    composition[0x11] = 0;
    let error = composition_parts(&composition).unwrap_err();
    assert!(
        format!("{error:#}").contains("layer count is zero"),
        "{error:#}"
    );
}

fn composition_header(count: u8) -> Vec<u8> {
    let mut header = vec![0u8; 0x20];
    header[..16].copy_from_slice(b"BSS-Composition\0");
    header[0x11] = count;
    header
}

fn graphics_layer(data: &[u8]) -> Vec<u8> {
    let mut layer = vec![0u8; 0x40];
    layer[..13].copy_from_slice(b"BSS-Graphics\0");
    layer[0x36..0x3A].copy_from_slice(&(data.len() as u32).to_le_bytes());
    layer.extend_from_slice(data);
    layer
}

#[test]
fn bishop_composition_lists_nested_layers_in_place() {
    let mut bytes = composition_header(2);
    bytes.extend(graphics_layer(&[1; 4]));
    bytes.extend(composition_header(2));
    bytes.extend(graphics_layer(&[2; 8]));
    bytes.extend(graphics_layer(&[3; 4]));
    assert_eq!(
        composition_parts(&bytes).unwrap(),
        [0x20..0x64, 0x84..0xCC, 0xCC..0x110]
    );
    bytes.push(0);
    let error = composition_parts(&bytes).unwrap_err();
    assert!(format!("{error:#}").contains("1 trailing bytes"), "{error:#}");
}

#[test]
fn bishop_composition_bounds_nesting_and_rejects_missing_layers() {
    let deep: Vec<u8> = (0..64).flat_map(|_| composition_header(1)).collect();
    let error = composition_parts(&deep).unwrap_err();
    assert!(format!("{error:#}").contains("nests deeper"), "{error:#}");
    // The engine's loader also fails a layer without a graphics signature
    // (snskdl.exe 0x4927EB), so a header without its layer stays an error.
    let error = composition_parts(&composition_header(1)).unwrap_err();
    assert!(format!("{error:#}").contains("header is truncated"), "{error:#}");
}
