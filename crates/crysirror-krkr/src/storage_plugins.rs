// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! saveStruct/fstat native semantics over CrySirror's client storage services.
//! saveStruct reference: wtnbgo/saveStruct f03a81a46018d89d20d1e4614006fc502fd12d2c.
use crate::natives::{Rt, int, methods, string, this_of, unsupported};
use crysirror_runtime::text_storage::{self, LineEnding, TextEncoding};
use crysirror_tjs2::{Result, TjsError, runtime::Variant};
mod expression;
mod fstat;
pub(crate) mod picker;
fn error(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}

pub fn install_save_struct(rt: &mut Rt) {
    let Some(array) = rt.global_member("Array").object_handle() else {
        return;
    };
    let save =
        rt.register_object_native(array, "save2", |rt: &mut Rt, this, args: Vec<Variant>| {
            if args.is_empty() {
                return Err(TjsError::bad_param_count());
            }
            let target = this_of(rt, this, "Array.save2")?;
            let name = string(&args, 0, "Array.save2")?;
            let elements = rt
                .array_elements(target)
                .ok_or_else(|| error("Array.save2 requires an Array"))?;
            let lines = elements
                .iter()
                .map(|v| match v {
                    Variant::String(s) => Ok(s.as_str()),
                    _ => Err(error("Array.save2 requires string elements")),
                })
                .collect::<Result<Vec<_>>>()?;
            let encoding = if int(&args, 1, 0)? != 0 {
                TextEncoding::Utf8
            } else {
                TextEncoding::Cp932
            };
            let ending = if int(&args, 2, 0)? == 1 {
                LineEnding::Lf
            } else {
                LineEnding::CrLf
            };
            let bytes = text_storage::encode_lines(lines, encoding, ending).map_err(error)?;
            if !rt.host().can_suspend {
                return Err(unsupported(
                    "Array.save2 in this callback",
                    "resumable atomic write",
                ));
            }
            if rt.host().writes.len() >= 64 {
                return Err(error("native text write queue budget"));
            }
            let job = rt
                .host()
                .storage()?
                .begin_write(&name, bytes.into())
                .map_err(error)?;
            rt.host_mut().writes.push_back(job);
            rt.request_suspend();
            Ok(Variant::Void)
        });
    rt.register_array_extension("save2", Variant::Object(save));
    for (key, flag) in [("ssoIndent", 1), ("ssoConst", 2), ("ssoSort", 4), ("ssoHidden", 8)] {
        rt.set_global_member(key, Variant::Integer(flag));
    }
    for class_name in ["Array", "Dictionary", "Scripts"] {
        let Some(class) = rt.global_member(class_name).object_handle() else {
            continue;
        };
        for method in ["saveStruct2", "toStructString"] {
            if class_name == "Scripts" && method == "saveStruct2" {
                continue;
            }
            let h =
                rt.register_object_native(class, method, move |rt: &mut Rt, this, args: Vec<Variant>| {
                    expression::invoke(rt, this, &args, class_name, method)
                });
            if class_name == "Array" {
                rt.register_array_extension(method, Variant::Object(h));
            }
        }
    }
}

pub fn install_fstat(rt: &mut Rt) {
    let Some(storages) = rt.global_member("Storages").object_handle() else {
        return;
    };
    rt.register_object_native(storages, "isExistentStorageNoSearchNoNormalize", |rt: &mut Rt, _, args: Vec<Variant>| {
        let name = string(&args, 0, "Storages.isExistentStorageNoSearchNoNormalize")?;
        let found = if let Some(result) = crate::media::exists(rt, &name) {
            result?
        } else {
            let storage = rt.host().storage()?;
            storage.save_exists(&name) || storage.exists_exact(&name)
        };
        Ok(Variant::Integer(found.into()))
    });
    rt.register_object_native(storages, "dirlist", |rt: &mut Rt, _, args: Vec<Variant>| {
        let name = string(&args, 0, "Storages.dirlist")?;
        if !name.ends_with('/') {
            return Err(error("Missing slash at end of directory name."));
        }
        let entries = if let Some(entries) = crate::media::list(rt, &name) {
            entries?
        } else {
            rt.host()
                .storage()?
                .directory_entries(&name)
                .map_err(error)?
        };
        Ok(Variant::Object(rt.alloc_array_object(
            entries.into_iter().map(Variant::String).collect(),
        )))
    });
    rt.register_object_native(
        storages,
        "isExistentDirectory",
        |rt: &mut Rt, _, args: Vec<Variant>| {
            let name = string(&args, 0, "Storages.isExistentDirectory")?;
            if !name.ends_with('/') {
                return Err(error("Missing slash at end of directory name."));
            }
            let info = rt.host().storage()?.metadata(&name).map_err(error)?;
            Ok(Variant::Integer(info.is_some_and(|m| m.is_directory) as i64))
        },
    );
    fstat::install(rt, storages);
    // Save-mount file operations (safeSaveStruct backup rotation).
    methods(
        rt,
        storages,
        &[
            ("deleteFile", |rt, _, a| {
                let name = string(&a, 0, "Storages.deleteFile")?;
                let storage = rt.host_mut().storage_mut()?;
                let ok = storage.delete_save(&name).map_err(error)?;
                if ok { storage.finish_file_change(Some(&name), None).map_err(error)?; }
                Ok(Variant::Integer(ok as i64))
            }),
            ("moveFile", |rt, _, a| {
                let from = string(&a, 0, "Storages.moveFile")?;
                let to = string(&a, 1, "Storages.moveFile")?;
                let storage = rt.host_mut().storage_mut()?;
                let ok = storage.move_save(&from, &to).map_err(error)?;
                if ok { storage.finish_file_change(Some(&from), Some(&to)).map_err(error)?; }
                Ok(Variant::Integer(ok as i64))
            }),
            ("copyFile", |rt, _, a| {
                let from = string(&a, 0, "Storages.copyFile")?;
                let to = string(&a, 1, "Storages.copyFile")?;
                let storage = rt.host_mut().storage_mut()?;
                let ok = storage.copy_to_save(&from, &to).map_err(error)?;
                if ok { storage.finish_file_change(None, Some(&to)).map_err(error)?; }
                Ok(Variant::Integer(ok as i64))
            }),
        ],
    );
    rt.register_object_native(storages, "clearStorageCaches", |rt: &mut Rt, _, _| {
        rt.host_mut().storage_mut()?.clear_archive_names();
        Ok(Variant::Void)
    });
    install_temporaries(rt, storages);

}

/// dirlist.dll's global getDirList. Reference: complete krkrz/krkr2 Main.cpp
/// at dec49af97e174d31059c3ccd7efc700ba3c6b788, native dirlist folder.
/// Native local names are mapped to the client's scoped engine filesystem;
/// listing never grants access outside that capability (including ../).
pub fn install_dirlist(rt: &mut Rt) {
    rt.register_global_native("getDirList", |rt: &mut Rt, _, args: Vec<Variant>| {
        let name = string(&args, 0, "getDirList")?;
        if !name.ends_with('/') {
            return Err(error(
                "'/' must be specified at the end of given directory name.",
            ));
        }
        if crate::varfile_plugin::is_uri(&name) || name.contains('>') {
            return Err(unsupported(
                "getDirList non-file media",
                "a capability-scoped local directory",
            ));
        }
        let mut entries = rt
            .host()
            .storage()?
            .directory_entries(&name)
            .map_err(error)?;
        if entries.len() > 65534 {
            return Err(error("getDirList entry budget"));
        }
        // Win32 FindFirstFile also enumerates these directory names. Returning
        // a name does not grant the capability to follow it outside the root.
        entries.insert(0, "../".into());
        entries.insert(0, "./".into());
        Ok(Variant::Object(rt.alloc_array_object(
            entries.into_iter().map(Variant::String).collect(),
        )))
    });
}

// krkr2 dec49af97e174d31059c3ccd7efc700ba3c6b788, fstat/Main.cpp.
// Hold only the save capability, never the runtime or an OS pathname.
#[derive(Default)]
pub(crate) struct TemporaryFiles(Vec<crate::storage::TemporaryEntry>);
impl Drop for TemporaryFiles {
    fn drop(&mut self) {
        self.0
            .sort_by_key(|e| (e.folder, std::cmp::Reverse(e.depth())));
        for entry in self.0.drain(..) {
            entry.release();
        }
    }
}

fn install_temporaries(rt: &mut Rt, storages: crysirror_tjs2::runtime::ObjectHandle) {
    use crysirror_tjs2::runtime::ObjectHandle;
    rt.register_object_native(storages, "getTemporaryName", |rt: &mut Rt, _, _| {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let storage = rt.host().storage()?;
        for _ in 0..4096 {
            let name = format!(
                "savedata/krkr-{:016x}.tmp",
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            if storage.metadata(&name).map_err(error)?.is_none() && !storage.asset_collision(&name)
            {
                return Ok(Variant::String(name));
            }
        }
        Err(error("temporary name budget"))
    });
    let ctor =
        rt.alloc_native_constructor(|rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>| {
            let h = t
                .map(|h| rt.bound_this(h).unwrap_or(h))
                .filter(|h| *h != rt.global_handle())
                .unwrap_or_else(|| rt.alloc_ordinary_object());
            if rt.host().temporary_files.len() >= 128 {
                return Err(error("TemporaryFiles instance limit"));
            }
            rt.host_mut()
                .temporary_files
                .insert(h.0, TemporaryFiles::default());
            rt.add_object_class_info(h, "TemporaryFiles");
            for (op, folder) in [("entry", false), ("entryFolder", true)] {
                rt.register_object_native(h, op, move |rt: &mut Rt, t, a: Vec<Variant>| {
                    let id = this_of(rt, t, op)?;
                    let name = string(&a, 0, op)?;
                    let Some(entry) = rt
                        .host()
                        .storage()?
                        .temporary_entry(&name, folder)
                        .map_err(error)?
                    else {
                        return Ok(Variant::Integer(0));
                    };
                    let list = rt
                        .host_mut()
                        .temporary_files
                        .get_mut(&id.0)
                        .ok_or_else(|| error("invalid TemporaryFiles receiver"))?;
                    if list.0.len() >= 1024 {
                        return Err(error("TemporaryFiles entry limit"));
                    }
                    list.0.push(entry);
                    Ok(Variant::Integer(1))
                });
            }
            Ok(Variant::Object(h))
        });
    rt.add_object_class_info(ctor, "TemporaryFiles");
    rt.set_global_member("TemporaryFiles", Variant::Object(ctor));
    for op in [
        "createDirectory",
        "createDirectoryNoNormalize",
        "removeDirectory",
    ] {
        rt.register_object_native(storages, op, move |rt: &mut Rt, _, a: Vec<Variant>| {
            let name = string(&a, 0, op)?;
            if !name.ends_with('/') {
                return Err(error("Missing slash at end of directory name."));
            }
            Ok(Variant::Integer(
                rt.host()
                    .storage()?
                    .save_directory(&name, op == "removeDirectory")
                    .map_err(error)? as i64,
            ))
        });
    }
    rt.register_object_native(storages, "exportFile", |rt: &mut Rt, _, a: Vec<Variant>| {
        let from = string(&a, 0, "exportFile")?;
        let to = string(&a, 1, "exportFile")?;
        if !rt
            .host()
            .storage()?
            .copy_to_save(&from, &to)
            .map_err(error)?
        {
            return Err(error("cannot export storage"));
        }
        Ok(Variant::Void)
    });
    rt.register_object_native(
        storages,
        "truncateFile",
        |rt: &mut Rt, _, a: Vec<Variant>| {
            let name = string(&a, 0, "truncateFile")?;
            if a.len() < 2 {
                return Err(TjsError::bad_param_count());
            }
            let n = a[1].to_integer()?;
            let storage = rt.host().storage()?;
            const MAX: usize = 64 << 20;
            if !(0..=MAX as i64).contains(&n) || !storage.save_exists(&name) {
                return Ok(Variant::Integer(0));
            }
            let Some(path) = crate::storage::overlay_path(&name).map_err(error)? else {
                return Ok(Variant::Integer(0));
            };
            let mut data = storage
                .read_limited(&format!("savedata/{}", path.relative()), MAX)
                .map_err(error)?;
            data.resize(n as usize, 0);
            Ok(Variant::Integer(
                storage.write_save_atomic(&name, &data).is_ok() as i64,
            ))
        },
    );
}
