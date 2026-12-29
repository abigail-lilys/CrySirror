// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! `binaryStream.dll`: the BinaryStream class over the engine's storage
//! services. Reviewed complete wamsoft/binaryStream Main.cpp and manual.tjs
//! at 5663ff66eaba6c7bd44bbda862abb0037cf203d0.
//!
//! A stream holds its storage's bytes; reads come from the storage service
//! (archives and registered media included) and a writing stream commits
//! the whole file atomically through the same service when it is closed or
//! collected. Filter DLLs are never loaded: `setFilter` with a DLL and an
//! integer `filter` procedure address fail visibly.
use crate::natives::{Rt, methods, read_only, this_of};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use std::collections::BTreeMap;

const BS_READ: i64 = 0;
const BS_WRITE: i64 = 1;
const BS_APPEND: i64 = 2;
const BS_UPDATE: i64 = 3;
const BS_ACCESS_MASK: i64 = 0x0f;
/// The native copies in 1 MiB blocks and reports progress per block.
const COPY_BLOCK: usize = 1024 * 1024;
const MAX_STREAMS: usize = 256;

#[derive(Default)]
pub(crate) struct State {
    streams: BTreeMap<usize, Stream>,
}

#[derive(Default)]
struct Stream {
    open: Option<Open>,
    progress: Option<Variant>,
}

struct Open {
    storage: String,
    mode: i64,
    data: Vec<u8>,
    pos: usize,
    dirty: bool,
}

impl State {
    pub(crate) fn invalidate(&mut self, object: usize) {
        self.streams.remove(&object);
    }
    pub(crate) fn gc_roots(&self, out: &mut Vec<ObjectHandle>) {
        for stream in self.streams.values() {
            match &stream.progress {
                Some(Variant::Object(h)) => out.push(*h),
                Some(Variant::Closure(c)) => out.extend(std::iter::once(c.object).chain(c.this_obj)),
                _ => {}
            }
        }
    }
}

fn error(message: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("BinaryStream: {message}"))
}

fn stream(rt: &mut Rt, h: ObjectHandle) -> Result<&mut Stream> {
    rt.host_mut()
        .binary_stream
        .streams
        .get_mut(&h.0)
        .ok_or_else(|| error("instance not constructed"))
}

fn opened(rt: &mut Rt, h: ObjectHandle) -> Result<&mut Open> {
    stream(rt, h)?.open.as_mut().ok_or_else(|| error("stream not opened."))
}

/// Commit `bytes` as storage `name` through the storage service. Inside a
/// resumable boundary the calling script continues once the write is
/// published; elsewhere the write completes before the call returns.
pub(crate) fn commit(rt: &mut Rt, name: &str, bytes: &[u8]) -> Result<()> {
    let previous = std::mem::replace(&mut rt.host_mut().io_barrier, true);
    let result = rt.write_storage_binary(name, "b", bytes);
    rt.host_mut().io_barrier = previous;
    result?;
    if rt.host().can_suspend && !rt.host().writes.is_empty() {
        rt.request_suspend();
    }
    Ok(())
}

fn open(rt: &mut Rt, h: ObjectHandle, storage: &str, mode: i64) -> Result<()> {
    close(rt, h)?;
    let access = mode & BS_ACCESS_MASK;
    let existing = |rt: &mut Rt| rt.read_storage_binary(storage, "").ok();
    let (data, pos) = match access {
        BS_READ => match existing(rt) {
            Some(data) => (data, 0),
            None => return Err(error(format!("cannot open : {storage}"))),
        },
        BS_WRITE => (Vec::new(), 0),
        BS_APPEND => {
            let data = existing(rt).unwrap_or_default();
            let end = data.len();
            (data, end)
        }
        BS_UPDATE => match existing(rt) {
            Some(data) => (data, 0),
            None => return Err(error(format!("cannot open : {storage}"))),
        },
        _ => return Err(error(format!("cannot open : {storage}"))),
    };
    // A new or truncated file exists from open on, as with CreateFile.
    let dirty = access == BS_WRITE;
    stream(rt, h)?.open = Some(Open { storage: storage.to_owned(), mode, data, pos, dirty });
    Ok(())
}

fn close(rt: &mut Rt, h: ObjectHandle) -> Result<()> {
    let Some(open) = stream(rt, h)?.open.take() else {
        return Ok(());
    };
    if open.dirty {
        commit(rt, &open.storage, &open.data)?;
    }
    Ok(())
}

fn read_bytes(open: &mut Open, len: usize) -> Vec<u8> {
    let start = open.pos.min(open.data.len());
    let end = start.saturating_add(len).min(open.data.len());
    open.pos = open.pos.max(end);
    open.data[start..end].to_vec()
}

fn write_bytes(open: &mut Open, bytes: &[u8]) -> Result<usize> {
    if open.mode & BS_ACCESS_MASK == BS_READ {
        return Err(error("write failed."));
    }
    if bytes.is_empty() {
        return Ok(0);
    }
    let end = open.pos.checked_add(bytes.len()).ok_or_else(|| error("write failed."))?;
    if end > open.data.len() {
        open.data.resize(end, 0);
    }
    open.data[open.pos..end].copy_from_slice(bytes);
    open.pos = end;
    open.dirty = true;
    Ok(bytes.len())
}

fn read_int(rt: &mut Rt, t: Option<ObjectHandle>, width: usize, big: bool) -> Result<Variant> {
    let h = this_of(rt, t, "BinaryStream.read")?;
    let bytes = read_bytes(opened(rt, h)?, width);
    if bytes.is_empty() {
        return Ok(Variant::Void);
    }
    // A short read is zero-filled to the full width before the byte order
    // is applied; widths below 8 are unsigned.
    let mut buf = [0u8; 8];
    buf[..bytes.len()].copy_from_slice(&bytes);
    if big {
        buf[..width].reverse();
    }
    Ok(Variant::Integer(i64::from_le_bytes(buf)))
}

fn write_int(rt: &mut Rt, t: Option<ObjectHandle>, a: &[Variant], width: usize, big: bool) -> Result<Variant> {
    let h = this_of(rt, t, "BinaryStream.write")?;
    let value = a.first().ok_or_else(TjsError::bad_param_count)?.to_integer()?;
    let mut bytes = value.to_le_bytes()[..width].to_vec();
    if big {
        bytes.reverse();
    }
    Ok(Variant::Integer(write_bytes(opened(rt, h)?, &bytes)? as i64))
}

#[derive(Clone, Copy, PartialEq)]
enum Command {
    Copy,
    Compress,
    Decompress,
}

impl Command {
    fn name(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Compress => "compress",
            Self::Decompress => "decompress",
        }
    }
}

/// `copy`/`compress`/`decompress` (`Main.cpp:44-277`).
fn transfer(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>, command: Command) -> Result<Variant> {
    use std::io::Write as _;
    let h = this_of(rt, t, "BinaryStream.copy")?;
    let name = command.name();
    let fail = |what: &str, msg: &str| error(format!("{name}{what}{}", if msg.is_empty() { String::new() } else { format!(": {msg}") }));
    let source = a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
    let elm = a.get(1).and_then(Variant::object_handle);
    let get = |rt: &mut Rt, key: &str| elm.map_or(Variant::Void, |e| rt.object_member(e, key));
    let int = |v: Variant| -> Result<i64> { if matches!(v, Variant::Void) { Ok(0) } else { v.to_integer() } };
    let offset = int(get(rt, "offset"))?;
    let length = int(get(rt, "length"))?;
    match get(rt, "filter") {
        Variant::Void => {}
        // Without a filter DLL a named procedure resolves to none.
        Variant::String(_) => {}
        Variant::Integer(_) => return Err(fail("", "a native filter procedure address cannot be called")),
        _ => return Err(fail("", "invalid filter type")),
    }
    let no_copy = int(get(rt, "nocopy"))? != 0;
    let want_md5 = int(get(rt, "md5"))? != 0;
    let level = match get(rt, "comp_lv") {
        Variant::Void => 9,
        v => v.to_integer()?,
    };
    opened(rt, h)?;
    let input = rt
        .read_storage_binary(&source, "")
        .map_err(|_| fail(": storage not found", &source))?;
    let start = usize::try_from(offset.max(0)).unwrap_or(usize::MAX).min(input.len());
    let end = if length > 0 { start.saturating_add(usize::try_from(length).unwrap_or(usize::MAX)).min(input.len()) } else { input.len() };
    let input = &input[start..end];

    let mut read = 0usize;
    let mut out = Vec::new();
    let mut raw_hash = adler2::Adler32::new();
    let mut encoder = (command == Command::Compress).then(|| {
        flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(level.clamp(0, 9) as u32))
    });
    let mut decoder = (command == Command::Decompress).then(|| flate2::write::ZlibDecoder::new(Vec::new()));
    for block in input.chunks(COPY_BLOCK) {
        match command {
            Command::Copy => {
                raw_hash.write_slice(block);
                out.extend_from_slice(block);
            }
            Command::Compress => {
                raw_hash.write_slice(block);
                encoder.as_mut().unwrap().write_all(block).map_err(|e| fail(": procedure", &e.to_string()))?;
            }
            Command::Decompress => {
                decoder.as_mut().unwrap().write_all(block).map_err(|e| fail(": procedure", &e.to_string()))?;
            }
        }
        read += block.len();
        // A cancelled copy still finishes the stream it has written.
        if progress(rt, h, &source, read)? {
            break;
        }
    }
    let mut hash = raw_hash.checksum();
    if let Some(encoder) = encoder {
        out = encoder.finish().map_err(|e| fail(": finish", &e.to_string()))?;
    }
    if let Some(decoder) = decoder {
        out = decoder.finish().map_err(|e| fail(": procedure", &e.to_string()))?;
        // Decompression hashes the inflated bytes.
        let mut sum = adler2::Adler32::new();
        sum.write_slice(&out);
        hash = sum.checksum();
    }
    let written = if no_copy { 0 } else { write_bytes(opened(rt, h)?, &out)? };
    if let Some(elm) = elm {
        rt.set_object_member(elm, "read", Variant::Integer(read as i64));
        rt.set_object_member(elm, "hash", Variant::Integer(i64::from(hash)));
        if want_md5 {
            let digest = crate::plugin_ports::scripts_ex::md5(&out);
            rt.set_object_member(elm, "digest", Variant::Octet(digest.to_vec()));
        }
    }
    Ok(Variant::Integer(written as i64))
}

/// The progress callback answers true to cancel (`Main.cpp:519-524`).
fn progress(rt: &mut Rt, h: ObjectHandle, source: &str, read: usize) -> Result<bool> {
    let Some(callback) = stream(rt, h)?.progress.clone() else {
        return Ok(false);
    };
    let result = rt.call_function(callback, vec![Variant::String(source.to_owned()), Variant::Integer(read as i64)])?;
    Ok(result.is_truthy())
}

pub(crate) fn install(rt: &mut Rt) {
    let c = crate::natives::native_class(rt, "BinaryStream", |rt, t, a| {
        let h = this_of(rt, t, "BinaryStream")?;
        let state = &mut rt.host_mut().binary_stream;
        if state.streams.len() >= MAX_STREAMS && !state.streams.contains_key(&h.0) {
            return Err(error("instance limit"));
        }
        state.streams.insert(h.0, Stream::default());
        if let Some(storage) = a.first() {
            let mode = match a.get(1) {
                Some(v) => v.to_integer()?,
                None => BS_READ,
            };
            let storage = storage.to_tjs_string()?;
            if let Err(e) = open(rt, h, &storage, mode) {
                rt.host_mut().binary_stream.streams.remove(&h.0);
                return Err(e);
            }
        }
        Ok(Variant::Void)
    });
    methods(
        rt,
        c,
        &[
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "BinaryStream.finalize")?;
                let result = close(rt, h);
                rt.host_mut().binary_stream.streams.remove(&h.0);
                result.map(|()| Variant::Void)
            }),
            ("open", |rt, t, a| {
                let h = this_of(rt, t, "BinaryStream.open")?;
                let storage = a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
                let mode = a.get(1).ok_or_else(TjsError::bad_param_count)?.to_integer()?;
                open(rt, h, &storage, mode).map(|()| Variant::Void)
            }),
            ("close", |rt, t, _| {
                let h = this_of(rt, t, "BinaryStream.close")?;
                close(rt, h).map(|()| Variant::Void)
            }),
            ("seek", |rt, t, a| {
                let h = this_of(rt, t, "BinaryStream.seek")?;
                let pos = a.first().ok_or_else(TjsError::bad_param_count)?.to_integer()?;
                let whence = a.get(1).ok_or_else(TjsError::bad_param_count)?.to_integer()?;
                if !(0..=2).contains(&whence) {
                    return Err(error("invalid whence value."));
                }
                let open = opened(rt, h)?;
                let base = match whence {
                    0 => 0,
                    1 => open.pos as i64,
                    _ => open.data.len() as i64,
                };
                let target = base.checked_add(pos).filter(|p| *p >= 0).ok_or_else(|| error("seek error"))?;
                open.pos = usize::try_from(target).map_err(|_| error("seek error"))?;
                Ok(Variant::Integer(target))
            }),
            ("tell", |rt, t, _| {
                let h = this_of(rt, t, "BinaryStream.tell")?;
                Ok(Variant::Integer(opened(rt, h)?.pos as i64))
            }),
            ("read", |rt, t, a| {
                let h = this_of(rt, t, "BinaryStream.read")?;
                let size = a.first().ok_or_else(TjsError::bad_param_count)?.to_integer()?;
                if size <= 0 {
                    return Ok(Variant::Void);
                }
                if size > i64::from(u32::MAX) {
                    return Err(error("too large read size."));
                }
                let bytes = read_bytes(opened(rt, h)?, size as usize);
                Ok(if bytes.is_empty() { Variant::Void } else { Variant::Octet(bytes) })
            }),
            ("write", |rt, t, a| {
                let h = this_of(rt, t, "BinaryStream.write")?;
                let bytes = match a.first().ok_or_else(TjsError::bad_param_count)? {
                    // A string is written as its UTF-16LE characters and the
                    // terminating NUL (`Main.cpp:428-436`).
                    Variant::String(s) => s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect(),
                    Variant::Octet(o) => o.clone(),
                    _ => return Err(error("invalid data type.")),
                };
                Ok(Variant::Integer(write_bytes(opened(rt, h)?, &bytes)? as i64))
            }),
            ("readI8", |rt, t, _| read_int(rt, t, 1, false)),
            ("readI16LE", |rt, t, _| read_int(rt, t, 2, false)),
            ("readI32LE", |rt, t, _| read_int(rt, t, 4, false)),
            ("readI64LE", |rt, t, _| read_int(rt, t, 8, false)),
            ("readI16BE", |rt, t, _| read_int(rt, t, 2, true)),
            ("readI32BE", |rt, t, _| read_int(rt, t, 4, true)),
            ("readI64BE", |rt, t, _| read_int(rt, t, 8, true)),
            ("writeI8", |rt, t, a| write_int(rt, t, &a, 1, false)),
            ("writeI16LE", |rt, t, a| write_int(rt, t, &a, 2, false)),
            ("writeI32LE", |rt, t, a| write_int(rt, t, &a, 4, false)),
            ("writeI64LE", |rt, t, a| write_int(rt, t, &a, 8, false)),
            ("writeI16BE", |rt, t, a| write_int(rt, t, &a, 2, true)),
            ("writeI32BE", |rt, t, a| write_int(rt, t, &a, 4, true)),
            ("writeI64BE", |rt, t, a| write_int(rt, t, &a, 8, true)),
            ("copy", |rt, t, a| transfer(rt, t, a, Command::Copy)),
            ("compress", |rt, t, a| transfer(rt, t, a, Command::Compress)),
            ("decompress", |rt, t, a| transfer(rt, t, a, Command::Decompress)),
            ("setProgressCallback", |rt, t, a| {
                let h = this_of(rt, t, "BinaryStream.setProgressCallback")?;
                let callback = a.into_iter().next().filter(|v| matches!(v, Variant::Object(_) | Variant::Closure(_)));
                stream(rt, h)?.progress = callback;
                Ok(Variant::Void)
            }),
            ("setFilter", |_, _, a| {
                match a.first().map(Variant::to_tjs_string).transpose()? {
                    None => Ok(Variant::Void),
                    Some(dll) if dll.is_empty() => Ok(Variant::Void),
                    Some(dll) => Err(error(format!("filter DLL not found: {dll} (native DLLs are never loaded)"))),
                }
            }),
        ],
    );
    rt.register_object_native_property(
        c,
        "storage",
        |rt, t| {
            let h = this_of(rt, t, "BinaryStream.storage")?;
            Ok(stream(rt, h)?.open.as_ref().map_or(Variant::String(String::new()), |o| Variant::String(o.storage.clone())))
        },
        read_only,
    );
    rt.register_object_native_property(
        c,
        "mode",
        |rt, t| {
            let h = this_of(rt, t, "BinaryStream.mode")?;
            Ok(Variant::Integer(stream(rt, h)?.open.as_ref().map_or(-1, |o| o.mode)))
        },
        read_only,
    );
    for (name, value) in [
        ("bsRead", BS_READ),
        ("bsWrite", BS_WRITE),
        ("bsAppend", BS_APPEND),
        ("bsUpdate", BS_UPDATE),
        ("bsSeekSet", 0),
        ("bsSeekCur", 1),
        ("bsSeekEnd", 2),
    ] {
        rt.set_object_member(c, name, Variant::Integer(value));
    }
}
