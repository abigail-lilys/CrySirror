// SPDX-License-Identifier: MPL-2.0
//! FileSystemObject members resolve through the adapter storage at access time.
//! Child collections snapshot membership. Each item keeps its scoped name.
use super::*;
use V::{Integer as I, String as S};
fn io(e: anyhow::Error) -> TjsError {
    error(&e.to_string())
}
fn name(rt: &Rt, h: H) -> Result<String> {
    rt.object_member(h, "__filePath").to_tjs_string()
}
fn meta(rt: &Rt, path: &str) -> Result<crysirror_core::service::StorageMetadata> {
    rt.host()
        .storage()?
        .metadata(path)
        .map_err(io)?
        .ok_or_else(|| error("path not found"))
}
fn property(rt: &mut Rt, h: H, key: &str) -> Result<V> {
    let path = name(rt, h)?;
    let (parent, leaf) = path.rsplit_once('\\').unwrap_or(("", path.as_str()));
    match key {
        "Path" => Ok(S(path)),
        "Name" => Ok(S(leaf.into())),
        "ParentFolder" if parent.is_empty() => Ok(V::Null),
        "ParentFolder" => entry(rt, parent.to_owned(), true),
        "Size" => Ok(I(meta(rt, &path)?
            .size
            .ok_or_else(|| error("size unavailable"))?
            .try_into()
            .map_err(|_| error("file too large"))?)),
        "Attributes" => Ok(I(rt.host().storage()?.attributes(&path).map_err(io)?)),
        "DateCreated" | "DateLastAccessed" | "DateLastModified" => {
            let m = meta(rt, &path)?;
            let ms = match key {
                "DateCreated" => m.created_ms,
                "DateLastAccessed" => m.accessed_ms,
                _ => m.modified_ms,
            };
            let Some(t) = ms.and_then(chrono::DateTime::from_timestamp_millis) else {
                return Ok(V::Null);
            };
            let local = t.with_timezone(&chrono::Local).naive_local();
            let epoch = chrono::NaiveDate::from_ymd_opt(1899, 12, 30)
                .unwrap()
                .and_time(chrono::NaiveTime::MIN);
            Ok(V::Real(
                (local - epoch).num_milliseconds() as f64 / 86_400_000.,
            ))
        }
        "Files" | "SubFolders" => {
            let mut entries = rt.host().storage()?.directory_entries(&path).map_err(io)?;
            entries.sort();
            let dirs = key == "SubFolders";
            let mut values = Vec::new();
            for item in entries.into_iter().filter(|s| s.ends_with('/') == dirs) {
                if values.len() >= 4096 {
                    return Err(error("folder item limit"));
                }
                let leaf = item.trim_end_matches('/');
                if leaf.is_empty() || leaf.contains(['/', '\\']) || matches!(leaf, "." | "..") {
                    return Err(error("invalid folder entry"));
                }
                let child = format!("{path}\\{leaf}");
                values.push(entry(rt, child, dirs)?);
            }
            Ok(collection(rt, values))
        }
        _ => Err(error("unknown path property")),
    }
}
pub(super) fn entry(rt: &mut Rt, path: String, folder: bool) -> Result<V> {
    let path = path.trim_end_matches('\\').to_owned();
    if meta(rt, &path)?.is_directory != folder {
        return Err(error("wrong path type"));
    }
    let h = rt.alloc_ordinary_object();
    rt.add_object_class_info(h, if folder { "Folder" } else { "File" });
    rt.set_object_member(h, "__filePath", S(path));
    for key in [
        "Path",
        "Name",
        "ParentFolder",
        "DateCreated",
        "DateLastAccessed",
        "DateLastModified",
        "Attributes",
        "Size",
        "Files",
        "SubFolders",
    ] {
        if (key == "Size" && folder) || (matches!(key, "Files" | "SubFolders") && !folder) {
            continue;
        }
        instance_property(
            rt,
            h,
            key,
            move |rt, owner| property(rt, this_of(rt, owner, key)?, key),
            move |rt, owner, v| {
                let h = this_of(rt, owner, key)?;
                let path = name(rt, h)?;
                match key {
                    "Name" if !folder => {
                        let leaf = v.to_tjs_string()?;
                        if leaf.is_empty()
                            || leaf.contains(['/', '\\', ':'])
                            || matches!(leaf.as_str(), "." | "..")
                        {
                            return Err(error("invalid file name"));
                        }
                        let dst = path.rsplit_once('\\').map_or_else(
                            || leaf.clone(),
                            |(parent, _)| format!("{parent}\\{leaf}"),
                        );
                        filesystem(rt, "movefile", &[S(path), S(dst.clone())])?;
                        rt.set_object_member(h, "__filePath", S(dst));
                        Ok(())
                    }
                    "Attributes" => {
                        if !rt
                            .host_mut()
                            .storage_mut()?
                            .update_info(&path, [None; 3], Some(v.to_integer()?))
                            .map_err(io)?
                        {
                            return Err(error("attributes unavailable"));
                        }
                        Ok(())
                    }
                    _ => crate::natives::read_only(rt, owner, v),
                }
            },
        );
    }
    if !folder {
        for key in ["OpenAsTextStream", "Delete", "Copy", "Move"] {
            rt.register_object_native(h, key, move |rt: &mut Rt, owner, a: Vec<V>| {
                let h = this_of(rt, owner, key)?;
                let path = name(rt, h)?;
                if key == "OpenAsTextStream" {
                    let params = [
                        S(path.clone()),
                        a.first().cloned().unwrap_or(I(1)),
                        I(0),
                        a.get(1).cloned().unwrap_or(I(0)),
                    ];
                    return text::open(rt, path, false, &params);
                }
                let op = match key {
                    "Delete" => "deletefile",
                    "Copy" => "copyfile",
                    _ => "movefile",
                };
                let mut args = vec![S(path.clone())];
                args.extend(a);
                let v = filesystem(rt, op, &args)?;
                if op == "movefile" {
                    let mut dst = arg(&args, 1)?.to_tjs_string()?.replace('/', "\\");
                    if dst.ends_with('\\') {
                        dst.push_str(path.rsplit('\\').next().unwrap_or_default())
                    }
                    rt.set_object_member(h, "__filePath", S(dst));
                }
                Ok(v)
            });
        }
    }
    Ok(V::Object(h))
}
