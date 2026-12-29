// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! `memfile.dll`: the `mem://./` storage media and its `Storages` members.
//! Reviewed complete wamsoft/memfile Main.cpp, manual.tjs and readme at
//! 659f28caa1baa71501834257b7e2abdeb70617af.
//!
//! The tree belongs to the client and lives until the client ends; it is
//! reached through the runtime's portable storage-media hook, so every
//! storage reader and writer (text, binary, BinaryStream, images) sees it.
//! A whole-file write replaces the file. The native stream instead writes
//! over an existing buffer from its start; no engine writer depends on the
//! kept tail.
use crate::natives::Rt;
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{StorageAction, StorageRequest, Variant},
};
use std::collections::BTreeMap;

const MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct State {
    root: Directory,
    bytes: usize,
}

#[derive(Default)]
struct Directory {
    entries: BTreeMap<String, Entry>,
}

enum Entry {
    File(Vec<u8>),
    Directory(Directory),
}

fn err(text: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(text.to_string())
}

pub(crate) fn is_uri(name: &str) -> bool {
    name.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("mem://"))
}

/// The path below the `.` domain (`Main.cpp:474-486`).
fn relative(name: &str) -> Result<&str> {
    let rest = &name[6..];
    match rest.split_once('/') {
        Some((".", path)) => Ok(path),
        Some((domain, _)) => Err(err(format!("no such domain:{domain}"))),
        None => Err(err(format!("invalid path:{rest}"))),
    }
}

impl Directory {
    /// `FileInfo::find`: a leading `/` finds nothing; a trailing `/` names
    /// the directory itself.
    fn find(&self, path: &str) -> Option<&Entry> {
        match path.split_once('/') {
            Some(("", _)) => None,
            Some((head, tail)) => {
                let entry = self.entries.get(head)?;
                if tail.is_empty() {
                    return Some(entry);
                }
                match entry {
                    Entry::Directory(d) => d.find(tail),
                    Entry::File(_) => None,
                }
            }
            None => self.entries.get(path),
        }
    }
    fn file(&self, path: &str) -> Option<&Vec<u8>> {
        if path.ends_with('/') {
            return None;
        }
        match self.find(path)? {
            Entry::File(data) => Some(data),
            Entry::Directory(_) => None,
        }
    }
    fn directory(&self, path: &str) -> Option<&Directory> {
        match self.find(path)? {
            Entry::Directory(d) => Some(d),
            Entry::File(_) => None,
        }
    }
    /// `FileInfo::open`'s walk: missing intermediate directories are
    /// created for any access mode; a file in the way ends the walk.
    fn parent_for_open(&mut self, path: &str) -> Option<(&mut Directory, String)> {
        if path.is_empty() || path.ends_with('/') {
            return None;
        }
        match path.split_once('/') {
            Some(("", _)) => None,
            Some((head, tail)) => {
                let entry = self.entries.entry(head.to_owned()).or_insert_with(|| Entry::Directory(Directory::default()));
                match entry {
                    Entry::Directory(d) => d.parent_for_open(tail),
                    Entry::File(_) => None,
                }
            }
            None => Some((self, path.to_owned())),
        }
    }
    fn info(rt: &mut Rt, name: &str, entry: &EntryInfo) -> Variant {
        let d = rt.alloc_dictionary_object();
        rt.set_object_member(d, "name", Variant::String(name.to_owned()));
        rt.set_object_member(d, "size", Variant::Integer(entry.size as i64));
        rt.set_object_member(d, "isDirectory", Variant::Integer(entry.directory as i64));
        Variant::Object(d)
    }
}

struct EntryInfo {
    size: usize,
    directory: bool,
}

impl Entry {
    fn info(&self) -> EntryInfo {
        match self {
            Entry::File(data) => EntryInfo { size: data.len(), directory: false },
            Entry::Directory(_) => EntryInfo { size: 0, directory: true },
        }
    }
}

fn linked(rt: &Rt) -> Result<()> {
    if rt.host().loaded_plugins.contains("memfile.dll") {
        Ok(())
    } else {
        Err(err("mem media is not linked"))
    }
}

/// `Storages.isExistentStorage` for `mem://` names.
pub(crate) fn exists(rt: &mut Rt, name: &str) -> Result<bool> {
    linked(rt)?;
    let path = relative(name)?;
    Ok(rt.host().memfile.root.file(path).is_some())
}

/// The media lister (`GetListAt`): file names only.
pub(crate) fn list(rt: &mut Rt, name: &str) -> Result<Vec<String>> {
    linked(rt)?;
    let path = relative(name)?;
    Ok(rt.host().memfile.root.directory(path).map_or_else(Vec::new, |d| {
        d.entries.iter().filter(|(_, e)| matches!(e, Entry::File(_))).map(|(k, _)| k.clone()).collect()
    }))
}

fn read(rt: &mut Rt, name: &str) -> Result<Vec<u8>> {
    let path = relative(name)?.to_owned();
    let state = &mut rt.host_mut().memfile;
    if let Some(data) = state.root.file(&path) {
        return Ok(data.clone());
    }
    // Opening walks (and creates) the parents before it fails.
    let _ = state.root.parent_for_open(&path);
    Err(err(format!("cannot open memfile:{name}")))
}

fn write(rt: &mut Rt, name: &str, bytes: Vec<u8>) -> Result<()> {
    let path = relative(name)?.to_owned();
    let state = &mut rt.host_mut().memfile;
    let old = state.root.file(&path).map_or(0, Vec::len);
    let total = state.bytes - old + bytes.len();
    if total > MAX_BYTES {
        return Err(err("memfile: byte limit"));
    }
    let Some((parent, leaf)) = state.root.parent_for_open(&path) else {
        return Err(err(format!("cannot open memfile:{name}")));
    };
    match parent.entries.get_mut(&leaf) {
        Some(Entry::Directory(_)) => return Err(err(format!("cannot open memfile:{name}"))),
        Some(Entry::File(data)) => *data = bytes,
        None => {
            parent.entries.insert(leaf, Entry::File(bytes));
        }
    }
    state.bytes = total;
    Ok(())
}

fn request(rt: &mut Rt, request: StorageRequest) -> Result<Variant> {
    linked(rt)?;
    match request.action {
        StorageAction::ReadBinary => {
            if !matches!(request.mode.as_str(), "" | "b") {
                return Err(err("memfile: offset read stream modes are not mapped"));
            }
            Ok(Variant::Octet(read(rt, &request.name)?))
        }
        StorageAction::ReadText => {
            if !request.mode.is_empty() {
                return Err(err("memfile: text stream read mode is not mapped"));
            }
            let bytes = read(rt, &request.name)?;
            let text = crysirror_resource::text_stream::decode_auto(&bytes, MAX_BYTES).map_err(err)?;
            Ok(Variant::String(text))
        }
        StorageAction::WriteBinary(bytes) => {
            if !matches!(request.mode.as_str(), "" | "b") {
                return Err(err("memfile: offset/append stream modes are not mapped"));
            }
            write(rt, &request.name, bytes)?;
            Ok(Variant::Void)
        }
        StorageAction::WriteText(text) => {
            let bytes = crate::host::encode_native_text(&text, &request.mode)?;
            write(rt, &request.name, bytes)?;
            Ok(Variant::Void)
        }
    }
}

fn name_arg(a: &[Variant]) -> Result<String> {
    a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()
}

pub(crate) fn install(rt: &mut Rt) -> Result<()> {
    rt.register_storage_media("mem", request)?;
    let Some(storages) = rt.global_member("Storages").object_handle() else {
        return Ok(());
    };
    crate::natives::methods(
        rt,
        storages,
        &[
            ("isExistMemoryFile", |rt, _, a| {
                let name = name_arg(&a)?;
                Ok(Variant::Integer(rt.host().memfile.root.file(&name).is_some() as i64))
            }),
            ("isExistMemoryDirectory", |rt, _, a| {
                let name = name_arg(&a)?;
                Ok(Variant::Integer(rt.host().memfile.root.directory(&name).is_some() as i64))
            }),
            // `FileInfo::remove` looks the full relative name up in the file's
            // own directory, so only a top-level file is ever removed.
            ("deleteMemoryFile", |rt, _, a| {
                let name = name_arg(&a)?;
                let state = &mut rt.host_mut().memfile;
                if name.contains('/') || state.root.file(&name).is_none() {
                    return Ok(Variant::Integer(0));
                }
                if let Some(Entry::File(data)) = state.root.entries.remove(&name) {
                    state.bytes -= data.len();
                }
                Ok(Variant::Integer(1))
            }),
            // Likewise for directories, which must also be empty.
            ("deleteMemoryDirectory", |rt, _, a| {
                let name = name_arg(&a)?;
                let state = &mut rt.host_mut().memfile;
                let empty = state.root.directory(&name).is_some_and(|d| d.entries.is_empty());
                if !empty || !state.root.entries.contains_key(&name) {
                    return Ok(Variant::Integer(0));
                }
                state.root.entries.remove(&name);
                Ok(Variant::Integer(1))
            }),
            ("getMemoryFileInfo", |rt, _, a| {
                let name = name_arg(&a)?;
                let Some(data) = rt.host().memfile.root.file(&name) else {
                    return Ok(Variant::Void);
                };
                let info = EntryInfo { size: data.len(), directory: false };
                let leaf = name.rsplit('/').next().unwrap_or_default().to_owned();
                Ok(Directory::info(rt, &leaf, &info))
            }),
            ("getMemoryFileData", |rt, _, a| {
                let name = name_arg(&a)?;
                Ok(match rt.host().memfile.root.file(&name) {
                    Some(data) if !data.is_empty() => Variant::Octet(data.clone()),
                    _ => Variant::Void,
                })
            }),
            ("getMemoryDirectory", |rt, _, a| {
                let name = name_arg(&a)?;
                let Some(dir) = rt.host().memfile.root.directory(&name) else {
                    return Ok(Variant::Void);
                };
                let entries: Vec<(String, EntryInfo)> = dir.entries.iter().map(|(k, e)| (k.clone(), e.info())).collect();
                let items = entries.iter().map(|(k, info)| Directory::info(rt, k, info)).collect();
                Ok(Variant::Object(rt.alloc_array_object(items)))
            }),
        ],
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_walk_creates_parents_and_trailing_slash_names_the_directory() {
        let mut root = Directory::default();
        assert!(root.parent_for_open("a/b/c.txt").is_some());
        assert!(root.directory("a/b").is_some());
        assert!(root.directory("a/b/").is_some());
        assert!(root.find("/a").is_none());
        assert!(root.parent_for_open("a/b/").is_none());
    }
}
