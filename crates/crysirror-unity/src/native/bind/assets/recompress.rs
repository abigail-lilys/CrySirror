// SPDX-License-Identifier: MPL-2.0
//! 2019.4 AssetBundle recompression (2D61C0). Only uncompressed (0) and
//! runtime LZ4 (2, `BuildCompression.LZ4Runtime`) targets are accepted; others raise the player's ArgumentException.
//! The source (player assets or a writable mount) is validated, its CRC
//! checked when one is expected, and its data stream rewritten as a
//! UnityFS format 7 archive: one stored block, or LZ4 blocks of the
//! player's 128 KiB chunk size. The operation completes on the next frame;
//! its result codes and texts are the player's (2DE8B0).
use super::*;
use std::sync::Arc;

pub(crate) struct Recompress {
    input: String,
    output: String,
    result: i32,
}

const CHUNK: usize = 0x20000;

fn text_for(result: i32, input: &str) -> String {
    let f = match result {
        0 => return String::new(),
        1 => "Cancelled loading AssetBundle '%s'.",
        2 => "AssetBundle '%s' has invalid crc!",
        3 => "Failed to initialize cache for the AssetBundle '%s'.",
        4 => "The '%s' file is not a valid AssetBundle.",
        5 => "The AssetBundle '%s' can't be loaded because it doesn't have serialized data.",
        6 => "The AssetBundle '%s' can't be loaded because it was not built with the right version or build target.",
        7 => "The AssetBundle '%s' can't be loaded because another AssetBundle with the same files is already loaded.",
        8 => "Failed to read data for the AssetBundle '%s'.",
        9 => "Failed to decompress data for the AssetBundle '%s'.",
        11 => "Failed to delete the target of a Recompression operation '%s' ahead of swapping temp file (it may be locked or in use).",
        _ => "The AssetBundle '%s' can't be loaded because of internal error.",
    };
    f.replace("%s", input)
}

fn open_any(e: &Engine, path: &str) -> Option<Arc<dyn crysirror_core::service::AssetReader>> {
    if let Ok(p) = guest_asset(path)
        && let Ok(r) = e.storage.open_asset(&p)
    {
        return Some(r);
    }
    let (mount, rel) = crate::player_paths::scope_write(path).ok()?;
    let p = VfsPath::new(mount, &rel).ok()?;
    e.storage.open_read(&p).ok()
}

/// The UnityFS image of `nodes` over `data`, stored or LZ4 compressed.
fn archive(bundle: &crate::bundle::Bundle, data: &[u8], lz4: bool) -> Vec<u8> {
    let mut blocks = Vec::new();
    let mut payload = Vec::new();
    if lz4 {
        for chunk in data.chunks(CHUNK) {
            let packed = lz4_flex::block::compress(chunk);
            blocks.push((chunk.len() as u32, packed.len() as u32, 2u16));
            payload.extend(packed);
        }
    } else {
        blocks.push((data.len() as u32, data.len() as u32, 0u16));
        payload.extend_from_slice(data);
    }
    let mut info = vec![0u8; 16];
    info.extend((blocks.len() as u32).to_be_bytes());
    for (u, c, f) in &blocks {
        info.extend(u.to_be_bytes());
        info.extend(c.to_be_bytes());
        info.extend(f.to_be_bytes());
    }
    info.extend((bundle.nodes.len() as u32).to_be_bytes());
    for n in &bundle.nodes {
        info.extend((n.offset as i64).to_be_bytes());
        info.extend((n.size as i64).to_be_bytes());
        info.extend(n.flags.to_be_bytes());
        info.extend(n.path.as_bytes());
        info.push(0);
    }
    let packed_info = if lz4 { lz4_flex::block::compress(&info) } else { info.clone() };
    let mut head = b"UnityFS\0".to_vec();
    head.extend(7u32.to_be_bytes());
    for s in [&bundle.player_version, &bundle.engine_version] {
        head.extend(s.as_bytes());
        head.push(0);
    }
    let size_at = head.len();
    head.extend(0i64.to_be_bytes());
    head.extend((packed_info.len() as u32).to_be_bytes());
    head.extend((info.len() as u32).to_be_bytes());
    // Block info and directory combined after the header.
    head.extend((0x40u32 | if lz4 { 2 } else { 0 }).to_be_bytes());
    head.resize(head.len().div_ceil(16) * 16, 0);
    head.extend(&packed_info);
    head.extend(&payload);
    let total = head.len() as i64;
    head[size_at..size_at + 8].copy_from_slice(&total.to_be_bytes());
    head
}

fn run(e: &Engine, input: &str, output: &str, lz4: bool, crc: u32) -> R<i32> {
    let Some(source) = open_any(e, input) else { return Ok(8) };
    let Ok(bundle) = crate::bundle::Bundle::open(source) else { return Ok(4) };
    if crc != 0 && bundle.content_crc().map_err(anyhow_err)? != crc {
        return Ok(2);
    }
    let end = bundle.nodes.iter().map(|n| n.offset + n.size).max().unwrap_or(0) as usize;
    let mut data = vec![0u8; end];
    for n in &bundle.nodes {
        let r = bundle.reader(n);
        let slot = &mut data[n.offset as usize..(n.offset + n.size) as usize];
        let mut done = 0;
        while done < slot.len() {
            match r.read_at(done as u64, &mut slot[done..]) {
                Ok(0) | Err(_) => return Ok(9),
                Ok(k) => done += k,
            }
        }
    }
    let bytes = archive(&bundle, &data, lz4);
    let Ok((mount, rel)) = crate::player_paths::scope_write(output) else { return Ok(10) };
    let Ok(target) = VfsPath::new(mount, &rel) else { return Ok(10) };
    Ok(if e.storage.write_atomic(&target, &bytes).is_ok() { 0 } else { 10 })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2018, 1) {
        return;
    }
    on(vm, e, "UnityEngine.AssetBundle", &["RecompressAssetBundleAsync_Internal_Injected"], 5, true, |e, vm, a| {
        let input = if a[0].is_null() { String::new() } else { text(vm, &a[0])? };
        let output = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        let method = crate::native::math::deref(vm, &a[2])?;
        let compression = super::super::physics::member(vm, &method, "_compression")?.as_i32()?;
        if compression & !2 != 0 {
            return Err(crysirror_dotnet::clr::Error::Managed {
                type_name: "System.ArgumentException".into(),
                message: format!("The selected Compression Method {compression} cannot be used for Recompression"),
                stack_trace: Vec::new(),
            });
        }
        let crc = a[3].as_i32()? as u32;
        let result = run(e, &input, &output, compression == 2, crc)?;
        let (obj, id) = e.new_operation(vm, "UnityEngine.AssetBundleRecompressOperation", Operation::default())?;
        e.bundles()?.recompress.insert(id, Recompress { input, output, result });
        e.defer_op(id)?;
        Ok(Some(Value::Object(obj)))
    });
    const OP: &str = "UnityEngine.AssetBundleRecompressOperation";
    fn op<T>(e: &Engine, vm: &mut Runtime, this: &Value, f: impl FnOnce(&Recompress) -> T) -> R<T> {
        let id = vm.get_field(this.as_object()?, "m_Ptr")?.as_native_int()?;
        let b = e.bundles()?;
        let r = b.recompress.get(&id).ok_or_else(|| host("released AssetBundleRecompressOperation"))?;
        Ok(f(r))
    }
    on(vm, e, OP, &["get_result"], 0, false, |e, vm, a| Ok(Some(Value::I32(op(e, vm, &a[0], |r| r.result)?))));
    on(vm, e, OP, &["get_success"], 0, false, |e, vm, a| Ok(Some(Value::I32(i32::from(op(e, vm, &a[0], |r| r.result == 0)?)))));
    on(vm, e, OP, &["get_inputPath"], 0, false, |e, vm, a| {
        let s = op(e, vm, &a[0], |r| r.input.clone())?;
        e.string(vm, &s)
    });
    on(vm, e, OP, &["get_outputPath"], 0, false, |e, vm, a| {
        let s = op(e, vm, &a[0], |r| r.output.clone())?;
        e.string(vm, &s)
    });
    on(vm, e, OP, &["get_humanReadableResult"], 0, false, |e, vm, a| {
        let s = op(e, vm, &a[0], |r| text_for(r.result, &r.input))?;
        e.string(vm, &s)
    });
}

#[test]
fn recompressed_archive_reads_back() -> anyhow::Result<()> {
    struct Mem(Vec<u8>);
    impl crysirror_core::service::AssetReader for Mem {
        fn len(&self) -> crysirror_core::Result<u64> {
            Ok(self.0.len() as u64)
        }
        fn read_at(&self, at: u64, out: &mut [u8]) -> crysirror_core::Result<usize> {
            let at = at as usize;
            let n = out.len().min(self.0.len().saturating_sub(at));
            out[..n].copy_from_slice(&self.0[at..at + n]);
            Ok(n)
        }
    }
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let seed = crate::bundle::Bundle::open(Arc::new(Mem(archive_seed(&data))))?;
    for lz4 in [false, true] {
        let bytes = archive(&seed, &data, lz4);
        let back = crate::bundle::Bundle::open(Arc::new(Mem(bytes)))?;
        assert_eq!(back.nodes, seed.nodes);
        let r = back.reader(&back.nodes[0]);
        let mut out = vec![0u8; data.len()];
        let mut done = 0;
        while done < out.len() {
            done += r.read_at(done as u64, &mut out[done..])?;
        }
        assert_eq!(out, data);
    }
    Ok(())
}

/// A minimal stored archive to construct a Bundle for the test.
#[cfg(test)]
fn archive_seed(data: &[u8]) -> Vec<u8> {
    let mut info = vec![0u8; 16];
    info.extend(1u32.to_be_bytes());
    info.extend((data.len() as u32).to_be_bytes());
    info.extend((data.len() as u32).to_be_bytes());
    info.extend(0u16.to_be_bytes());
    info.extend(1u32.to_be_bytes());
    info.extend(0i64.to_be_bytes());
    info.extend((data.len() as i64).to_be_bytes());
    info.extend(4u32.to_be_bytes());
    info.extend(b"CAB-x\0");
    let mut head = b"UnityFS\0".to_vec();
    head.extend(6u32.to_be_bytes());
    head.extend(b"5.x.x\0" );
    head.extend(b"2019.4.9f1\0");
    let size_at = head.len();
    head.extend(0i64.to_be_bytes());
    head.extend((info.len() as u32).to_be_bytes());
    head.extend((info.len() as u32).to_be_bytes());
    head.extend(0x40u32.to_be_bytes());
    head.extend(&info);
    head.extend(data);
    let total = head.len() as i64;
    head[size_at..size_at + 8].copy_from_slice(&total.to_be_bytes());
    head
}
