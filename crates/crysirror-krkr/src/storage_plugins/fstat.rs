// SPDX-License-Identifier: MPL-2.0
//! krkr2-k2 7149e207, cpp/plugins/fstat/main.cpp and manaul.tjs.
//! The fast timestamp accessor follows k2's stat.st_mtime (Unix seconds).
use super::*;
use crate::natives::{need_int, object_arg, properties};
use crysirror_tjs2::runtime::ObjectHandle;
type V = Variant;

fn info(rt: &mut Rt, name: &str, size: bool) -> Result<ObjectHandle> {
    let m = rt
        .host()
        .storage()?
        .metadata(name)
        .map_err(error)?
        .ok_or_else(|| error(format!("cannot open : {name}")))?;
    let h = rt.alloc_dictionary_object();
    if size && let Some(n) = m.size {
        rt.set_object_member(h, "size", V::Integer(i64::try_from(n).map_err(error)?));
    }
    for (key, stamp) in [
        ("ctime", m.created_ms),
        ("mtime", m.modified_ms),
        ("atime", m.accessed_ms),
    ] {
        if let Some(ms) = stamp {
            let date = rt.call_function(rt.global_member("Date"), Vec::new())?;
            let handle = date.object_handle().ok_or_else(|| error("date object"))?;
            rt.call_object_method(handle, "setTime", vec![V::Integer(ms)])?;
            rt.set_object_member(h, key, date);
        }
    }
    Ok(h)
}
fn directory(rt: &mut Rt, name: &str) -> Result<bool> {
    let path = format!("{}/", name.trim_end_matches(['/', '\\']));
    if !rt
        .host()
        .storage()?
        .metadata(&path)
        .map_err(error)?
        .is_some_and(|m| m.is_directory)
    {
        return Ok(false);
    }
    rt.host_mut()
        .storage_mut()?
        .set_default_path(&path)
        .map_err(error)?;
    Ok(true)
}
fn list(rt: &mut Rt, name: &str) -> Result<V> {
    if !name.ends_with('/') {
        return Err(error("Missing slash at end of directory name."));
    }
    let virtual_names = crate::media::list(rt, name);
    let virtual_entry = virtual_names.is_some();
    let names = if let Some(entries) = virtual_names {
        entries?
    } else {
        rt.host()
            .storage()?
            .directory_entries(name)
            .map_err(error)?
    };
    let mut children = Vec::with_capacity(names.len());
    for child in names {
        let full = format!("{name}{child}");

        let (h, attr) = if virtual_entry {
            (
                rt.alloc_dictionary_object(),
                if child.ends_with('/') { 16 } else { 1 },
            )
        } else {
            (
                info(rt, &full, true)?,
                rt.host().storage()?.attributes(&full).map_err(error)?,
            )
        };
        if !rt.has_object_member(h, "size") {
            rt.set_object_member(h, "size", V::Integer(0));
        }
        rt.set_object_member(h, "attrib", V::Integer(attr));
        rt.set_object_member(h, "name", V::String(child.trim_end_matches('/').to_owned()));
        children.push(V::Object(h));
    }
    Ok(V::Object(rt.alloc_array_object(children)))
}

pub(super) fn install(rt: &mut Rt, storages: ObjectHandle) {
    for (n, v) in [
        ("READONLY", 1),
        ("HIDDEN", 2),
        ("SYSTEM", 4),
        ("DIRECTORY", 16),
        ("ARCHIVE", 32),
        ("NORMAL", 128),
        ("TEMPORARY", 256),
    ] {
        rt.set_global_member(format!("FILE_ATTRIBUTE_{n}"), V::Integer(v));
    }
    properties(
        rt,
        storages,
        &[(
            "currentPath",
            |rt, _| Ok(V::String(rt.host().storage()?.full_uri("").map_err(error)?)),
            |rt, _, v| {
                if !directory(rt, &v.to_tjs_string()?)? {
                    return Err(error("directory not found"));
                }
                Ok(())
            },
        )],
    );
    for op in ["fstat", "getTime"] {
        rt.register_object_native(storages, op, move |rt: &mut Rt, _, a: Vec<V>| {
            Ok(V::Object(info(rt, &string(&a, 0, op)?, op == "fstat")?))
        });
    }
    for op in ["setFileAttributes", "resetFileAttributes"] {
        rt.register_object_native(storages, op, move |rt: &mut Rt, _, a: Vec<V>| {
            let name = string(&a, 0, op)?;
            let mask = need_int(&a, 1, op)?;
            let files = rt.host_mut().storage_mut()?;
            let old = files.attributes(&name).map_err(error)?;
            if old < 0 || mask & !0x1b7 != 0 {
                return Ok(V::Integer(0));
            }
            let next = if op == "resetFileAttributes" {
                old & !mask
            } else if mask == 0x80 {
                0
            } else {
                old | mask
            };
            Ok(V::Integer(
                files
                    .update_info(&name, [None; 3], Some(next & 0x127))
                    .map_err(error)? as i64,
            ))
        });
    }
    methods(
        rt,
        storages,
        &[
            ("getFileAttributes", |rt, _, a| {
                Ok(V::Integer(
                    rt.host()
                        .storage()?
                        .attributes(&string(&a, 0, "getFileAttributes")?)
                        .map_err(error)?,
                ))
            }),
            ("dirlistEx", |rt, _, a| {
                list(rt, &string(&a, 0, "dirlistEx")?)
            }),
            ("selectDirectory", picker::select),
            ("changeDirectory", |rt, _, a| {
                Ok(V::Integer(
                    directory(rt, &string(&a, 0, "changeDirectory")?)? as i64,
                ))
            }),
            ("setTime", |rt, _, a| {
                let name = string(&a, 0, "setTime")?;
                let h = a
                    .get(1)
                    .and_then(object_arg)
                    .ok_or_else(TjsError::invalid_param)?;
                let mut times = [None; 3];
                for (i, key) in ["ctime", "mtime", "atime"].iter().enumerate() {
                    match rt.object_member(h, key) {
                        V::Void | V::Null => {}
                        v => {
                            let date = object_arg(&v).ok_or_else(TjsError::invalid_param)?;
                            times[i] = Some(
                                rt.call_object_method(date, "getTime", vec![])?
                                    .to_integer()?,
                            );
                        }
                    }
                }
                Ok(V::Integer(
                    rt.host_mut()
                        .storage_mut()?
                        .update_info(&name, times, None)
                        .map_err(error)? as i64,
                ))
            }),
            ("getLastModifiedFileTime", |rt, _, a| {
                let m = rt
                    .host()
                    .storage()?
                    .metadata(&string(&a, 0, "getLastModifiedFileTime")?)
                    .map_err(error)?;
                Ok(V::Integer(
                    m.and_then(|m| m.modified_ms).unwrap_or(0).div_euclid(1000),
                ))
            }),
            ("setLastModifiedFileTime", |rt, _, a| {
                let name = string(&a, 0, "setLastModifiedFileTime")?;
                let ms = need_int(&a, 1, "setLastModifiedFileTime")?
                    .checked_mul(1000)
                    .ok_or_else(TjsError::invalid_param)?;
                Ok(V::Integer(
                    rt.host_mut()
                        .storage_mut()?
                        .update_info(&name, [None, Some(ms), None], None)
                        .map_err(error)? as i64,
                ))
            }),
            ("copyFileNoNormalize", |rt, _, a| {
                let from = string(&a, 0, "copyFileNoNormalize")?;
                let to = string(&a, 1, "copyFileNoNormalize")?;
                let storage = rt.host_mut().storage_mut()?;
                if int(&a, 2, 0)? != 0 && storage.save_exists(&to) {
                    return Ok(V::Integer(0));
                }
                let ok = storage.copy_to_save(&from, &to).map_err(error)?;
                if ok {
                    storage.finish_file_change(None, Some(&to)).map_err(error)?;
                }
                Ok(V::Integer(ok as i64))
            }),
            ("getDisplayName", |rt, _, a| {
                let name = string(&a, 0, "getDisplayName")?;
                if rt
                    .host()
                    .storage()?
                    .metadata(&name)
                    .map_err(error)?
                    .is_none()
                {
                    return Ok(V::String(String::new()));
                }
                Ok(V::String(
                    name.trim_end_matches(['/', '\\'])
                        .rsplit(['/', '\\', '>'])
                        .next()
                        .unwrap_or("")
                        .into(),
                ))
            }),
            ("getMD5HashString", |rt, _, a| {
                let name = string(&a, 0, "getMD5HashString")?;
                let data = rt.host().storage()?.read_named(&name).map_err(error)?;
                Ok(V::String(crate::plugin_ports::scripts_ex::md5_hex(&data)))
            }),
            ("searchPath", |rt, _, a| {
                let name = string(&a, 0, "searchPath")?;
                let paths = match a.get(1) {
                    None | Some(V::Void) => String::new(),
                    Some(v) => v.to_tjs_string()?,
                };
                let files = rt.host().storage()?;
                for part in paths.split(';') {
                    let path = if part.is_empty() {
                        name.clone()
                    } else {
                        format!("{}/{}", part.trim_end_matches('/'), name)
                    };
                    if files.save_exists(&path) || files.exists_exact(&path) {
                        return Ok(V::String(files.full_uri(&path).map_err(error)?));
                    }
                    if paths.is_empty()
                        && let Some(uri) = files.placed_path(&path)
                    {
                        return Ok(V::String(uri));
                    }
                }
                Ok(V::Void)
            }),
        ],
    );
}
