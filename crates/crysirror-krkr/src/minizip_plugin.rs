// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! `minizip.dll`: the Zip/Unzip classes and the read-only `zip://` media
//! over the shared `crysirror_resource::zip` reader and writer. Reviewed
//! complete wamsoft/minizip main.cpp, storage.cpp, narrow.h and manual.tjs
//! at 9a20539be30f728c3c8c7b70686b85d340b6f862 (minizip-ng based, zlib
//! licence; no minizip code is used here).
//!
//! An archive being written is held in memory and committed through the
//! storage service when it is closed. Zip times are UTC; the native converts through
//! the host's local time zone.
use crate::natives::{Rt, methods, this_of};
use crysirror_resource::zip::{self, Entry, Method};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, StorageAction, StorageRequest, Variant},
};
use std::collections::BTreeMap;
use std::sync::Arc;

const MAX_ARCHIVE: usize = 512 * 1024 * 1024;
const MAX_MEMBER: usize = 256 * 1024 * 1024;
const METHOD_STORE: i64 = 0;
const METHOD_DEFLATE: i64 = 8;
const METHOD_BZIP2: i64 = 12;
const METHOD_LZMA: i64 = 14;

#[derive(Default)]
pub(crate) struct State {
    writers: BTreeMap<usize, Writer>,
    readers: BTreeMap<usize, Reader>,
    mounts: BTreeMap<String, Mount>,
}

struct Writer {
    storage: String,
    zip: zip::Writer,
}

struct Reader {
    data: Arc<[u8]>,
    entries: Vec<Entry>,
    utf8: bool,
}

struct Mount {
    data: Arc<[u8]>,
    entries: Vec<Entry>,
    utf8: bool,
    /// `dirEntryTable` (`storage.cpp:243-255`): "/" plus the directory part
    /// with its trailing slash, to the names below it in archive order.
    directories: BTreeMap<String, Vec<String>>,
}

impl State {
    pub(crate) fn invalidate(&mut self, object: usize) {
        self.writers.remove(&object);
        self.readers.remove(&object);
    }
}

fn err(text: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(text.to_string())
}

pub(crate) fn is_uri(name: &str) -> bool {
    name.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("zip://"))
}

/// The archive's name decoding: the first entry's UTF-8 flag decides for
/// all (`storage.cpp:56-60`); otherwise the bytes are the ANSI code page.
fn decode(entry: &Entry, utf8: bool) -> String {
    if utf8 {
        match std::str::from_utf8(&entry.raw_name) {
            Ok(s) => s.to_owned(),
            Err(_) => encoding_rs::SHIFT_JIS.decode(&entry.raw_name).0.into_owned(),
        }
    } else {
        encoding_rs::SHIFT_JIS.decode(&entry.raw_name).0.into_owned()
    }
}

fn first_utf8(entries: &[Entry]) -> bool {
    entries.first().is_some_and(|e| e.flags & 0x800 != 0)
}

/// `mz_zip_reader_locate_entry(.., ignore_case = 1)` over decoded names.
fn locate<'e>(entries: &'e [Entry], utf8: bool, name: &str) -> Option<&'e Entry> {
    let fold = |c: char| if c == '\\' { '/' } else { c.to_ascii_lowercase() };
    entries.iter().find(|e| decode(e, utf8).chars().map(fold).eq(name.chars().map(fold)))
}

fn parse(bytes: Vec<u8>) -> Result<(Arc<[u8]>, Vec<Entry>)> {
    let data: Arc<[u8]> = bytes.into();
    let entries = zip::Archive::parse(&data).map_err(|e| err(format!("{e:#}")))?.into_entries();
    Ok((data, entries))
}

fn read_member(data: &[u8], entry: &Entry) -> Result<Vec<u8>> {
    zip::read_entry(data, entry, MAX_MEMBER).map_err(|e| err(format!("{e:#}")))
}

/// `zip://domain/path` → (domain, path) (`storage.cpp:403-417`).
fn split(name: &str) -> Result<(&str, &str)> {
    let rest = &name[6..];
    rest.split_once('/').ok_or_else(|| err(format!("invalid path:{rest}")))
}

fn linked(rt: &Rt) -> Result<()> {
    if rt.host().loaded_plugins.contains("minizip.dll") {
        Ok(())
    } else {
        Err(err("zip media is not linked"))
    }
}

pub(crate) fn exists(rt: &mut Rt, name: &str) -> Result<bool> {
    linked(rt)?;
    let (domain, path) = split(name)?;
    Ok(rt.host().minizip.mounts.get(domain).is_some_and(|m| locate(&m.entries, m.utf8, path).is_some()))
}

pub(crate) fn list(rt: &mut Rt, name: &str) -> Result<Vec<String>> {
    linked(rt)?;
    let (domain, path) = split(name)?;
    Ok(rt
        .host()
        .minizip
        .mounts
        .get(domain)
        .and_then(|m| m.directories.get(&format!("/{path}")).cloned())
        .unwrap_or_default())
}

fn media(rt: &mut Rt, request: StorageRequest) -> Result<Variant> {
    linked(rt)?;
    let read = |rt: &mut Rt, name: &str| -> Result<Vec<u8>> {
        let (domain, path) = split(name)?;
        let state = &rt.host().minizip;
        let mount = state.mounts.get(domain).ok_or_else(|| err(format!("{name}:cannot open zipfile")))?;
        let entry = locate(&mount.entries, mount.utf8, path).ok_or_else(|| err(format!("{name}:cannot open zipfile")))?;
        read_member(&mount.data, entry)
    };
    match request.action {
        StorageAction::ReadBinary if matches!(request.mode.as_str(), "" | "b") => Ok(Variant::Octet(read(rt, &request.name)?)),
        StorageAction::ReadText if request.mode.is_empty() => {
            let bytes = read(rt, &request.name)?;
            let text = crysirror_resource::text_stream::decode_auto(&bytes, MAX_MEMBER).map_err(err)?;
            Ok(Variant::String(text))
        }
        // The media is read-only: any other open fails like the native.
        _ => Err(err(format!("{}:cannot open zipfile", request.name))),
    }
}

/// `TVPGetPlacedPath(name)` is non-empty.
fn placed(rt: &mut Rt, name: &str) -> Result<bool> {
    if let Some(found) = crate::media::exists(rt, name) {
        return found;
    }
    let storage = rt.host().storage()?;
    Ok(storage.placed_path(name).is_some() || storage.save_exists(name))
}

fn now_unix() -> i64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn zip_open(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "Zip.open")?;
    let filename = a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
    let overwrite = a.get(1).map(Variant::to_integer).transpose()?.unwrap_or(0);
    zip_close(rt, h)?;
    let existing = placed(rt, &filename)?;
    if overwrite == 0 && existing {
        return Err(err(format!("{filename} exists.")));
    }
    let writable = crate::media::exists(rt, &filename).is_some()
        || crate::storage::overlay_path(&filename).ok().flatten().is_some();
    if !writable {
        return Err(err(format!("{filename} can't open.")));
    }
    let zip = if overwrite == 2 && existing {
        let bytes = rt.read_storage_binary(&filename, "").map_err(|_| err(format!("{filename} can't open.")))?;
        zip::Writer::append(&bytes).map_err(|_| err(format!("{filename} can't open.")))?
    } else {
        zip::Writer::new()
    };
    rt.host_mut().minizip.writers.insert(h.0, Writer { storage: filename, zip });
    Ok(Variant::Void)
}

fn zip_close(rt: &mut Rt, h: ObjectHandle) -> Result<()> {
    let Some(writer) = rt.host_mut().minizip.writers.remove(&h.0) else {
        return Ok(());
    };
    let bytes = writer.zip.finish().map_err(|e| err(format!("{e:#}")))?;
    crate::binary_stream::commit(rt, &writer.storage, &bytes)
}

/// `Zip.add` (`main.cpp:172-258`).
fn password(value: Option<&Variant>) -> Option<std::borrow::Cow<'_,[u8]>> {
    let Variant::String(text)=value? else {return None};
    let (encoded,_,errors)=encoding_rs::SHIFT_JIS.encode(text);
    Some(if errors {std::borrow::Cow::Borrowed(text.as_bytes())} else {encoded})
}

fn zip_add(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "Zip.add")?;
    if a.len() < 2 {
        return Err(TjsError::bad_param_count());
    }
    if !rt.host().minizip.writers.contains_key(&h.0) {
        return Err(err("don't open zipfile"));
    }
    let src = a[0].to_tjs_string()?;
    let dest = a[1].to_tjs_string()?;
    // Arguments of another type keep their defaults.
    let level = match a.get(2) {
        Some(Variant::Integer(n)) => Some(*n),
        _ => None,
    };
    let password=password(a.get(3));
    let strength=level.and_then(|n| u32::try_from(n).ok()).unwrap_or(6);
    let method = match a.get(4) {
        Some(Variant::Integer(n)) => *n,
        _ => METHOD_DEFLATE,
    };
    let clear_date = matches!(a.get(5), Some(Variant::Integer(n)) if *n != 0);
    if !placed(rt, &src)? {
        return Err(err(format!("{src} not exists.")));
    }
    let data = rt.read_storage_binary(&src, "").map_err(|_| err(format!("{src} can't open.")))?;
    // A level of 0 stores the member whatever the method.
    let method = if level == Some(0) {
        Method::Store
    } else {
        match method {
            METHOD_STORE => Method::Store,
            METHOD_DEFLATE | 1 => Method::Deflate(Some(strength)),
            METHOD_BZIP2 | 2 => Method::Bzip2(strength),
            METHOD_LZMA | 3 => Method::Lzma(strength),
            // minizip-ng rejects an unknown method and add answers false.
            _ => return Ok(Variant::Integer(0)),
        }
    };
    let dos = if clear_date {
        (0, 0)
    } else {
        let modified = if crate::media::exists(rt, &src).is_some() {
            None
        } else {
            rt.host().storage()?.metadata(&src).ok().flatten().and_then(|m| m.modified_ms)
        };
        zip::dos_time(modified.map_or_else(now_unix, |ms| ms.div_euclid(1000)))
    };
    let writer = rt.host_mut().minizip.writers.get_mut(&h.0).ok_or_else(|| err("don't open zipfile"))?;
    let ok = writer.zip.add_with_password(dest.as_bytes(), &data, method, dos, true,password.as_deref()).is_ok();
    Ok(Variant::Integer(ok as i64))
}

fn reader<'s>(rt: &'s mut Rt, h: ObjectHandle) -> Result<&'s Reader> {
    rt.host().minizip.readers.get(&h.0).ok_or_else(|| err("don't open zipfile"))
}

fn date(rt: &mut Rt, seconds: i64) -> Result<Variant> {
    let date = rt.call_function(rt.global_member("Date"), Vec::new())?;
    let handle = date.object_handle().ok_or_else(|| err("date object"))?;
    rt.call_object_method(handle, "setTime", vec![Variant::Integer(seconds * 1000)])?;
    Ok(date)
}

fn unzip_list(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "Unzip.list")?;
    let rows: Vec<(String, Entry)> = {
        let r = reader(rt, h)?;
        r.entries.iter().map(|e| (decode(e, r.utf8), e.clone())).collect()
    };
    let mut items = Vec::with_capacity(rows.len());
    for (name, e) in rows {
        let d = rt.alloc_dictionary_object();
        rt.set_object_member(d, "filename", Variant::String(name));
        rt.set_object_member(d, "uncompressed_size", Variant::Integer(e.size as i64));
        rt.set_object_member(d, "compressed_size", Variant::Integer(e.compressed_size as i64));
        rt.set_object_member(d, "crypted", Variant::Integer(i64::from(e.flags & 1)));
        rt.set_object_member(d, "deflated", Variant::Integer(i64::from(e.method == 8)));
        rt.set_object_member(d, "deflateLevel", Variant::Integer(i64::from((e.flags & 6) / 2)));
        rt.set_object_member(d, "crc", Variant::Integer(i64::from(e.crc32)));
        // `setDateProp` skips non-positive times.
        if let Some(seconds) = zip::unix_time(e.dos_time, e.dos_date).filter(|s| *s > 0) {
            let value = date(rt, seconds)?;
            rt.set_object_member(d, "date", value);
        }
        items.push(Variant::Object(d));
    }
    Ok(Variant::Object(rt.alloc_array_object(items)))
}

fn unzip_extract(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "Unzip.extract")?;
    if a.len() < 2 {
        return Err(TjsError::bad_param_count());
    }
    let src = a[0].to_tjs_string()?;
    let dest = a[1].to_tjs_string()?;
    let password = password(a.get(2));
    let member = {
        let r = reader(rt, h)?;
        match locate(&r.entries, r.utf8, &src) {
            None => None,
            Some(e) => Some(zip::read_entry_with_password(&r.data,e,MAX_MEMBER,password.as_deref())),
        }
    };
    let Some(member) = member else {
        return Ok(Variant::Integer(0));
    };
    match member {
        Ok(bytes) => {
            crate::binary_stream::commit(rt, &dest, &bytes).map_err(|_| err(format!("{dest} can't open.")))?;
            Ok(Variant::Integer(1))
        }
        // A member the reader cannot decode is a failed save.
        Err(_) => Ok(Variant::Integer(0)),
    }
}

fn mount(rt: &mut Rt, domain: &str, zipfile: &str) -> Result<bool> {
    rt.host_mut().minizip.mounts.remove(domain);
    let Ok(bytes) = rt.read_storage_binary(zipfile, "") else {
        return Ok(false);
    };
    if bytes.len() > MAX_ARCHIVE {
        return Err(err("zip archive size limit"));
    }
    let Ok((data, entries)) = parse(bytes) else {
        return Ok(false);
    };
    let utf8 = first_utf8(&entries);
    let mut directories: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in &entries {
        let name = decode(e, utf8);
        let (dir, file) = match name.rfind('/') {
            Some(i) => (format!("/{}", &name[..=i]), name[i + 1..].to_owned()),
            None => ("/".to_owned(), name),
        };
        directories.entry(dir).or_default().push(file);
    }
    rt.host_mut().minizip.mounts.insert(domain.to_owned(), Mount { data, entries, utf8, directories });
    Ok(true)
}

pub(crate) fn install(rt: &mut Rt) -> Result<()> {
    rt.register_storage_media("zip", media)?;
    let zip = crate::natives::native_class(rt, "Zip", |rt, t, _| {
        this_of(rt, t, "Zip")?;
        Ok(Variant::Void)
    });
    methods(
        rt,
        zip,
        &[
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "Zip.finalize")?;
                zip_close(rt, h).map(|()| Variant::Void)
            }),
            ("open", zip_open),
            ("close", |rt, t, _| {
                let h = this_of(rt, t, "Zip.close")?;
                zip_close(rt, h).map(|()| Variant::Void)
            }),
            ("add", zip_add),
        ],
    );
    for (name, value) in [
        ("CompressionMethodStore", METHOD_STORE),
        ("CompressionMethodDeflate", METHOD_DEFLATE),
        ("CompressionMethodBzip2", METHOD_BZIP2),
        ("CompressionMethodLzma", METHOD_LZMA),
    ] {
        rt.set_object_member(zip, name, Variant::Integer(value));
    }
    let unzip = crate::natives::native_class(rt, "Unzip", |rt, t, _| {
        this_of(rt, t, "Unzip")?;
        Ok(Variant::Void)
    });
    methods(
        rt,
        unzip,
        &[
            ("finalize", |rt, t, _| {
                let h = this_of(rt, t, "Unzip.finalize")?;
                rt.host_mut().minizip.readers.remove(&h.0);
                Ok(Variant::Void)
            }),
            ("open", |rt, t, a| {
                let h = this_of(rt, t, "Unzip.open")?;
                let filename = a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
                rt.host_mut().minizip.readers.remove(&h.0);
                let bytes = rt.read_storage_binary(&filename, "").map_err(|_| err(format!("{filename} can't open.")))?;
                if bytes.len() > MAX_ARCHIVE {
                    return Err(err("zip archive size limit"));
                }
                let (data, entries) = parse(bytes).map_err(|_| err(format!("{filename} can't open.")))?;
                let force = a.get(1).map(Variant::is_truthy).unwrap_or(false);
                let utf8 = force || first_utf8(&entries);
                rt.host_mut().minizip.readers.insert(h.0, Reader { data, entries, utf8 });
                Ok(Variant::Void)
            }),
            ("close", |rt, t, _| {
                let h = this_of(rt, t, "Unzip.close")?;
                rt.host_mut().minizip.readers.remove(&h.0);
                Ok(Variant::Void)
            }),
            ("list", unzip_list),
            ("extract", unzip_extract),
        ],
    );
    let Some(storages) = rt.global_member("Storages").object_handle() else {
        return Ok(());
    };
    methods(
        rt,
        storages,
        &[
            ("mountZip", |rt, _, a| {
                let domain = a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
                let file = a.get(1).ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
                Ok(Variant::Integer(mount(rt, &domain, &file)? as i64))
            }),
            ("unmountZip", |rt, _, a| {
                let domain = a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
                Ok(Variant::Integer(rt.host_mut().minizip.mounts.remove(&domain).is_some() as i64))
            }),
        ],
    );
    Ok(())
}
