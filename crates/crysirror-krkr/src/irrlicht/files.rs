// SPDX-License-Identifier: MPL-2.0
//! drawdeviceIrrlicht at dec49af9. CFileSystem checks ZIP, PACK, folders,
//! then the KiriKiri storage stream. Mounts and cwd belong to one device.
use super::*;
use V::{Integer as I, Object as O, String as Str};
use crysirror_resource::zip;
use std::collections::BTreeMap;
const LIMIT: usize = 64 << 20;
const MEMBERS: usize = 32768;
enum Entry {
    Zip(zip::Entry),
    Pak(std::ops::Range<usize>),
    File(String),
}
pub(crate) struct Mount {
    priority: u8,
    fold: bool,
    flat: bool,
    bytes: Vec<u8>,
    entries: BTreeMap<String, Entry>,
}
fn key(name: &str, fold: bool, flat: bool) -> String {
    let name = name.replace('\\', "/");
    let s = if flat {
        name.rsplit('/').next().unwrap_or_default()
    } else {
        &name
    };
    if fold { s.to_lowercase() } else { s.to_owned() }
}
fn resolve(rt: &Rt, fs: H, name: &str) -> Result<String> {
    let name = name.replace('\\', "/");
    if name.contains("://") {
        return Ok(name);
    }
    let cwd = rt.object_member(fs, "__cwd").to_tjs_string()?;
    let mut parts: Vec<&str> = if name.starts_with('/') {
        vec![]
    } else {
        cwd.split('/').filter(|v| !v.is_empty()).collect()
    };
    for component in name.split('/') {
        match component {
            "" | "." => (),
            ".." => {
                parts.pop().ok_or_else(|| err("path outside project"))?;
            }
            s => parts.push(s),
        }
    }
    Ok(parts.join("/"))
}

fn number(data: &[u8]) -> usize {
    u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize
}
fn mount(rt: &mut Rt, fs: H, which: u8, a: &[V]) -> Result<bool> {
    let path = resolve(rt, fs, &string(a, 0, "archive")?)?;
    let fold = int(a, 1, 1)? != 0;
    let flat = int(a, 2, 1)? != 0;
    let previous = rt
        .host()
        .irr_mounts
        .get(&fs.0)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let remaining = LIMIT.saturating_sub(previous.iter().map(|x| x.bytes.len()).sum());
    if previous.len() >= 16 {
        return Err(err("archive count limit"));
    }
    let storage = rt.host().storage()?;
    let mut entries = BTreeMap::new();
    let bytes = if which == 2 {
        let mut dirs = vec![String::new()];
        let mut count = 0;
        while let Some(prefix) = dirs.pop() {
            let folder = if path.is_empty() {
                prefix.clone()
            } else {
                format!("{path}/{prefix}")
            };
            let Ok(list) = storage.directory_entries(folder.trim_end_matches('/')) else {
                return Ok(false);
            };
            for file in list {
                count += 1;
                if count > MEMBERS {
                    return Err(err("folder archive limit"));
                }
                let member = format!("{prefix}{file}");
                if member.ends_with('/') {
                    dirs.push(member);
                    continue;
                }
                let full = if path.is_empty() {
                    member.clone()
                } else {
                    format!("{path}/{member}")
                };
                entries
                    .entry(key(&member, fold, flat))
                    .or_insert(Entry::File(full));
            }
        }
        vec![]
    } else {
        let Ok(data) = storage.read_limited(&path, remaining) else {
            return Ok(false);
        };
        if which == 0 {
            let Ok(archive) = zip::Archive::parse(&data) else {
                return Ok(false);
            };
            if archive.entries().len() > MEMBERS {
                return Err(err("ZIP member limit"));
            }
            for member in archive.into_entries() {
                let name = if member.flags & 0x800 == 0 {
                    encoding_rs::SHIFT_JIS
                        .decode(&member.raw_name)
                        .0
                        .into_owned()
                } else {
                    member.name.clone()
                };
                if !name.ends_with('/') {
                    entries
                        .entry(key(&name, fold, flat))
                        .or_insert(Entry::Zip(member));
                }
            }
        } else {
            // CPakReader::scanLocalHeader uses 56-byte names and two LE offsets.
            if data.len() < 12 || !data.starts_with(b"PACK") {
                return Ok(false);
            }
            let offset = number(&data[4..]);
            let len = number(&data[8..]);
            if len % 64 != 0 || len / 64 > MEMBERS {
                return Ok(false);
            }
            let Some(table) = data.get(offset..offset.saturating_add(len)) else {
                return Ok(false);
            };
            for row in table.chunks_exact(64) {
                let start = number(&row[56..]);
                let end = start.saturating_add(number(&row[60..]));
                if end > data.len() {
                    return Ok(false);
                }
                let name = encoding_rs::SHIFT_JIS
                    .decode(row[..56].split(|v| *v == 0).next().unwrap_or_default())
                    .0;
                entries
                    .entry(key(&name, fold, flat))
                    .or_insert(Entry::Pak(start..end));
            }
        }
        data
    };
    let mounts = rt.host_mut().irr_mounts.entry(fs.0).or_default();
    mounts.push(Mount {
        priority: which,
        flat,
        fold,
        bytes,
        entries,
    });
    mounts.sort_by_key(|v| v.priority);
    Ok(true)
}
fn find<'a>(rt: &'a Rt, fs: H, name: &str) -> Option<(&'a Mount, &'a Entry)> {
    rt.host().irr_mounts.get(&fs.0)?.iter().find_map(|mount| {
        let entry = mount.entries.get(&key(name, mount.fold, mount.flat))?;
        Some((mount, entry))
    })
}
fn load(rt: &mut Rt, fs: H, name: &str) -> Result<Vec<u8>> {
    if let Some((mount, entry)) = find(rt, fs, name) {
        return match entry {
            Entry::Zip(member) => zip::read_entry(&mount.bytes, member, LIMIT).map_err(err),
            Entry::Pak(range) => Ok(mount.bytes[range.clone()].to_vec()),
            Entry::File(file) => rt.host().storage()?.read_limited(file, LIMIT).map_err(err),
        };
    }
    let path = resolve(rt, fs, name)?;
    rt.read_storage_binary(&path, "")
}
pub(super) fn read(rt: &mut Rt, driver: H, name: &str) -> Result<Vec<u8>> {
    load(rt, field(rt, driver, "fileSystem")?, name)
}
pub(super) fn output(rt: &Rt, driver: H, name: &str) -> Result<String> {
    resolve(rt, field(rt, driver, "fileSystem")?, name)
}
fn stream(rt: &mut Rt, fs: H, a: &[V], write: bool) -> Result<V> {
    let name = string(a, 0, "filename")?;
    let append = write && int(a, 1, 0)? != 0;
    let path = resolve(rt, fs, &name)?;
    let len = if write {
        if append && let Ok(data) = rt.read_storage_binary(&path, "") {
            data.len()
        } else {
            crate::binary_stream::commit(rt, &path, &[])?;
            0
        }
    } else {
        let Ok(bytes) = load(rt, fs, &name) else {
            return Ok(V::Null);
        };
        bytes.len()
    } as i64;
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, if write { "IWriteFile" } else { "IReadFile" });
    rt.set_object_member(h, "__filePath", Str(path));
    rt.set_object_member(h, "__fileSystem", O(fs));
    rt.set_object_member(h, "__pos", I(if append { len } else { 0 }));
    rt.register_object_native(h, "getFileName", move |_: &mut Rt, _, _| {
        Ok(Str(name.clone()))
    });
    rt.register_object_native(h, "getPos", move |rt: &mut Rt, _, _| {
        Ok(rt.object_member(h, "__pos"))
    });
    if !write {
        rt.register_object_native(h, "getSize", move |_: &mut Rt, _, _| Ok(I(len)));
    }
    rt.register_object_native(h, "seek", move |rt: &mut Rt, _, a: Vec<V>| {
        let base = if int(&a, 1, 0)? != 0 {
            integer(rt, h, "__pos")?
        } else {
            0
        };
        let pos = base.saturating_add(need_int(&a, 0, "seek")?);
        if !(0..=i32::MAX as i64).contains(&pos) {
            return Ok(I(0));
        }
        rt.set_object_member(h, "__pos", I(pos));
        Ok(I(1))
    });
    Ok(O(h))
}
pub(super) fn install(rt: &mut Rt, device: H, driver: H) {
    let fs = rt.alloc_ordinary_object();
    rt.add_object_class_info(fs, "IFileSystem");
    rt.set_object_member(fs, "__cwd", Str(String::new()));
    rt.set_object_member(driver, "fileSystem", O(fs));
    rt.set_object_member(device, "fileSystem", O(fs));
    for op in [
        "getWorkingDirectory",
        "changeWorkingDirectoryTo",
        "existFile",
        "createAndOpenFile",
        "createAndWriteFile",
        "addZipFileArchive",
        "addPakFileArchive",
        "addFolderFileArchive",
        "createEmptyAttributes",
        "createFileList",
    ] {
        rt.register_object_native(fs, op, move |rt: &mut Rt, _, a: Vec<V>| match op {
            "getWorkingDirectory" => Ok(Str(format!(
                "/{}",
                rt.object_member(fs, "__cwd").to_tjs_string()?
            ))),
            "changeWorkingDirectoryTo" => {
                let Ok(path) = resolve(rt, fs, &string(&a, 0, op)?) else {
                    return Ok(I(0));
                };
                if !path.is_empty() && rt.host().storage()?.directory_entries(&path).is_err() {
                    return Ok(I(0));
                }
                rt.set_object_member(fs, "__cwd", Str(path));
                Ok(I(1))
            }
            "existFile" => {
                let name = string(&a, 0, op)?;
                let Ok(path) = resolve(rt, fs, &name) else {
                    return Ok(I(0));
                };
                let storage = rt.host().storage()?;
                Ok(I((find(rt, fs, &name).is_some()
                    || storage.exists_exact(&path)
                    || storage.save_exists(&path))
                .into()))
            }
            "createAndOpenFile" | "createAndWriteFile" => {
                stream(rt, fs, &a, op == "createAndWriteFile")
            }
            "addZipFileArchive" | "addPakFileArchive" | "addFolderFileArchive" => {
                let priority = match op {
                    "addZipFileArchive" => 0,
                    "addPakFileArchive" => 1,
                    _ => 2,
                };
                Ok(I(mount(rt, fs, priority, &a)?.into()))
            }
            "createEmptyAttributes" | "createFileList" => {
                let h = rt.alloc_ordinary_object();
                if op == "createFileList" {
                    rt.add_object_class_info(h, "IFileList");
                    let cwd = rt.object_member(fs, "__cwd").to_tjs_string()?;
                    let files = rt.host().storage()?.directory_entries(&cwd).map_err(err)?;
                    let list = rt.alloc_array_object(files.into_iter().map(Str).collect());
                    rt.set_object_member(h, "__files", O(list));
                } else {
                    rt.add_object_class_info(h, "IAttributes");
                    rt.set_object_member(h, "__driver", a.first().cloned().unwrap_or(V::Null));
                }
                Ok(O(h))
            }
            _ => Err(TjsError::invalid_param()),
        });
    }
    let logger = rt.alloc_ordinary_object();
    rt.add_object_class_info(logger, "ILogger");
    rt.set_object_member(device, "logger", O(logger));
    rt.set_object_member(logger, "logLevel", I(0));
    accessors::bind(rt, logger, &[("logLevel", "getLogLevel", "setLogLevel")]);
    for op in ["log", "logHint"] {
        rt.register_object_native(logger, op, move |rt: &mut Rt, _, a: Vec<V>| {
            let hint = op == "logHint";
            let level = need_int(&a, 1 + usize::from(hint), op)?;
            if level >= integer(rt, logger, "logLevel")? {
                let mut line = string(&a, 0, op)?;
                if hint {
                    line.push_str(": ");
                    line.push_str(&string(&a, 1, op)?)
                }
                rt.host_mut().push_log(line);
            }
            Ok(V::Void)
        });
    }
}
