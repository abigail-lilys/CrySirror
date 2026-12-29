// SPDX-License-Identifier: MPL-2.0
//! Standalone whole-file I/O, limited to the player's virtual storage roots.
use super::*;
use crysirror_dotnet::clr::{TypeHandle, value::ObjectData};

fn io(e: crysirror_core::Error) -> Error {
    Error::Io(e.to_string())
}

pub(super) fn create(storage: &dyn ClientStorage, guest: &str) -> Result<String, Error> {
    let guest = absolute(guest)?;
    let (m, relative) = scope(&guest)?;
    let mut dir = String::new();
    for part in relative.split('/').filter(|part| !part.is_empty()) {
        if !dir.is_empty() {
            dir.push('/');
        }
        dir.push_str(part);
        if let Some(meta) = storage.metadata(m, &dir).map_err(io)? {
            if !meta.is_directory {
                return Err(exception(
                    "System.IO.IOException",
                    "directory path contains a file",
                ));
            }
        } else {
            if m == Mount::Asset {
                return Err(exception(
                    "System.UnauthorizedAccessException",
                    "install assets are read-only",
                ));
            }
            let path = VfsPath::new(m, &dir).map_err(io)?;
            if let Err(e) = storage.create_directory(&path) {
                if !storage
                    .metadata(m, &dir)
                    .map_err(io)?
                    .is_some_and(|v| v.is_directory)
                {
                    return Err(io(e));
                }
            }
        }
    }
    Ok(guest)
}

pub(crate) fn path(storage: &dyn ClientStorage, guest: &str, write: bool) -> Result<VfsPath, Error> {
    let (m, relative) = if write { scope(guest)? } else { scope_read(storage, guest)? };
    if write && m == Mount::Asset {
        return Err(exception(
            "System.UnauthorizedAccessException",
            "install assets are read-only",
        ));
    }
    if relative.is_empty()
        || storage
            .metadata(m, &relative)
            .map_err(io)?
            .is_some_and(|e| e.is_directory)
    {
        return Err(exception(
            "System.UnauthorizedAccessException",
            "path is a directory",
        ));
    }
    let parent = relative.rsplit_once('/').map_or("", |(p, _)| p);
    if write
        && m == Mount::Save
        && storage.metadata(m, parent).map_err(io)?.is_none()
        && installed_user_data(parent).is_some_and(|installed| {
            storage.metadata(Mount::Asset, &installed).ok().flatten().is_some_and(|i| i.is_directory)
        })
    {
        // Writing beside an installed UserData file materializes its directory.
        let dir = guest.replace('\\', "/");
        create(storage, dir.rsplit_once('/').map_or(&dir[..], |(d, _)| d))?;
    }
    if !storage
        .metadata(m, parent)
        .map_err(io)?
        .is_some_and(|p| p.is_directory)
    {
        return Err(exception("System.IO.DirectoryNotFoundException", guest));
    }
    VfsPath::new(m, &relative).map_err(io)
}

pub(crate) fn read(storage: &dyn ClientStorage, vm: &Runtime, p: &VfsPath) -> Result<Vec<u8>, Error> {
    let item = storage
        .metadata(p.mount(), p.relative())
        .map_err(io)?
        .ok_or_else(|| exception("System.IO.FileNotFoundException", p.relative()))?;
    let len = item
        .size
        .ok_or_else(|| exception("System.IO.IOException", "missing file length"))?;
    vm.heap.check_array_allocation_for_type(
        &TypeHandle::builtin(5),
        usize::try_from(len).map_err(|_| Error::ResourceLimit("file size".into()))?,
        1,
        &Value::I32(0),
    )?;
    match storage.open_read(p) {
        Ok(r) => crysirror_resource::io::read_all_checked(r.as_ref(), len, &|| Ok(()))
            .map_err(|e| Error::Io(e.to_string())),
        Err(crysirror_core::Error::Unsupported(_)) => {
            let data = storage.read(p).map_err(io)?;
            if data.len() as u64 != len {
                return Err(Error::Io("file length changed during read".into()));
            }
            Ok(data)
        }
        Err(e) => Err(io(e)),
    }
}

fn decode(input: &[u8]) -> Vec<u16> {
    for (bom, little) in [
        (&[0xff, 0xfe, 0, 0][..], true),
        (&[0, 0, 0xfe, 0xff][..], false),
    ] {
        if let Some(rest) = input.strip_prefix(bom) {
            let mut chars = String::new();
            for u in rest.chunks(4) {
                let c = u.try_into().ok().and_then(|w| {
                    char::from_u32(if little {
                        u32::from_le_bytes(w)
                    } else {
                        u32::from_be_bytes(w)
                    })
                });
                chars.push(c.unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            return chars.encode_utf16().collect();
        }
    }
    for (bom, little) in [(&[0xff, 0xfe][..], true), (&[0xfe, 0xff][..], false)] {
        if let Some(rest) = input.strip_prefix(bom) {
            let units = rest.chunks(2).map(|c| match c {
                &[a, b] if little => u16::from_le_bytes([a, b]),
                &[a, b] => u16::from_be_bytes([a, b]),
                _ => 0xfffd,
            });
            return char::decode_utf16(units)
                .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect::<String>()
                .encode_utf16()
                .collect();
        }
    }
    String::from_utf8_lossy(input.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(input))
        .encode_utf16()
        .collect()
}

fn lines(mut text: &str) -> impl Iterator<Item = &str> + Clone {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let end = text.find(['\r', '\n']).unwrap_or(text.len());
        let (line, tail) = text.split_at(end);
        text = tail
            .strip_prefix("\r\n")
            .or_else(|| tail.get(1..))
            .unwrap_or("");
        Some(line)
    })
}

fn encode_lines(vm: &Runtime, array: &Value) -> Result<Vec<u8>, Error> {
    let ObjectData::Array {
        element_type,
        elements,
        ..
    } = vm.heap.get(array.as_object()?)?
    else {
        return Err(Error::InvalidProgram("expected string array".into()));
    };
    if *element_type != TypeHandle::builtin(14) {
        return Err(Error::InvalidProgram("expected string array".into()));
    }
    let mut bytes = Vec::new();
    for line in elements.iter() {
        let line = if line.is_null() {
            String::new()
        } else {
            let ObjectData::String(units) = vm.heap.get(line.as_object()?)? else {
                return Err(Error::InvalidProgram("expected a string line".into()));
            };
            // The player mscorlib constructs UTF8Encoding(false, true).
            String::from_utf16(units).map_err(|_| {
                exception(
                    "System.Text.EncoderFallbackException",
                    "unpaired UTF-16 surrogate",
                )
            })?
        };
        let len = bytes
            .len()
            .checked_add(line.len())
            .and_then(|n| n.checked_add(2))
            .ok_or_else(|| Error::ResourceLimit("encoded lines length overflow".into()))?;
        vm.heap
            .check_array_allocation_for_type(&TypeHandle::builtin(5), len, 1, &Value::I32(0))?;
        bytes
            .try_reserve(len - bytes.len())
            .map_err(|_| Error::ResourceLimit("encoded lines".into()))?;
        bytes.extend_from_slice(line.as_bytes());
        bytes.extend_from_slice(b"\r\n");
    }
    Ok(bytes)
}

/// `new FileStream(path, mode[, access[, share[, ...]]])` over the scoped
/// storage: the stream holds the file image; a writable stream commits it
/// to the save mount when it closes.
fn install_file_stream(vm: &mut Runtime, s: Arc<dyn ClientStorage>) {
    for arity in 2..=6 {
        let storage = s.clone();
        vm.bind_named("System.IO.FileStream", ".ctor", arity, false, move |vm, a| {
            if !matches!(&a[1], Value::Object(o) if matches!(vm.heap.get(*o), Ok(ObjectData::String(_)))) {
                return Err(Error::Unsupported("FileStream over a native handle".into()));
            }
            let guest = text(vm, &a[1])?;
            let mode = a[2].as_i32()?;
            let access = match a.get(3) {
                Some(v) if arity >= 3 => v.as_i32()?,
                _ => if mode == 6 { 2 } else { 3 },
            };
            let writes = access & 2 != 0 || matches!(mode, 1 | 2 | 5 | 6);
            let existing = path(&*storage, &guest, false)
                .ok()
                .filter(|p| storage.metadata(p.mount(), p.relative()).ok().flatten().is_some());
            let bytes = match (&existing, mode) {
                (Some(_), 1) => return Err(exception("System.IO.IOException", &format!("The file '{guest}' already exists."))),
                (Some(_), 2 | 5) => Vec::new(),
                (Some(p), _) => read(&*storage, vm, p)?,
                (None, 3 | 5) => return Err(exception("System.IO.FileNotFoundException", &format!("Could not find file '{guest}'"))),
                (None, _) => Vec::new(),
            };
            let commit: Option<crysirror_dotnet::clr::runtime::io::file_data::Commit> = if writes {
                let target = path(&*storage, &guest, true)?;
                let storage = storage.clone();
                Some(Box::new(move |data: &[u8]| {
                    storage.write_atomic_existing_parent(&target, data).map_err(std::io::Error::other)
                }))
            } else {
                None
            };
            let absolute = absolute(&guest)?;
            vm.attach_memory_file(a[0].as_object()?, &absolute, bytes, access, mode == 6, commit)?;
            Ok(None)
        });
    }
}

pub(super) fn install(vm: &mut Runtime, s: Arc<dyn ClientStorage>) {
    let storage = s.clone();
    vm.bind(
        MethodKey::new(
            "System.IO.Directory",
            "CreateDirectory",
            &["System.String"],
            true,
        ),
        move |vm, args| {
            let guest = create(&*storage, &text(vm, &args[0])?)?;
            Ok(Some(Value::Object(vm.new_directory_info(&guest)?)))
        },
    );
    let storage = s.clone();
    vm.bind(
        MethodKey::new(
            "System.IO.File",
            "WriteAllLines",
            &["System.String", "System.String[]"],
            true,
        ),
        move |vm, a| {
            let p = path(&*storage, &text(vm, &a[0])?, true)?;
            // These Mono profiles open the writer before reading contents.Length.
            if a[1].is_null() {
                storage.write_atomic_existing_parent(&p, &[]).map_err(io)?;
                return Err(exception(
                    "System.NullReferenceException",
                    "null string array",
                ));
            }
            storage
                .write_atomic_existing_parent(&p, &encode_lines(vm, &a[1])?)
                .map_err(io)?;
            Ok(None)
        },
    );
    let storage = s.clone();
    vm.bind(
        MethodKey::new("System.IO.File", "ReadAllLines", &["System.String"], true),
        move |vm, a| {
            let p = path(&*storage, &text(vm, &a[0])?, false)?;
            let text = String::from_utf16_lossy(&decode(&read(&*storage, vm, &p)?));
            let lines = lines(&text);
            vm.heap.check_array_allocation_for_type(
                &TypeHandle::builtin(14),
                lines.clone().count(),
                1,
                &Value::Null,
            )?;
            let lines: Vec<_> = lines.collect();
            Ok(Some(crate::player_bindings::string_array(
                vm,
                lines.into_iter().map(str::to_owned),
            )?))
        },
    );
    for (method, is_text) in [("ReadAllText", true), ("ReadAllBytes", false)] {
        let storage = s.clone();
        vm.bind(
            MethodKey::new("System.IO.File", method, &["System.String"], true),
            move |vm, args| {
                let p = path(&*storage, &text(vm, &args[0])?, false)?;
                let data = read(&*storage, vm, &p)?;
                let obj = if is_text {
                    vm.string_utf16(decode(&data))?
                } else {
                    vm.heap.allocate(ObjectData::Array {
                        element_type: TypeHandle::builtin(5),
                        lengths: vec![data.len()],
                        lower_bounds: vec![0],
                        elements: data.into_iter().map(|v| Value::I32(i32::from(v))).collect(),
                    })?
                };
                Ok(Some(Value::Object(obj)))
            },
        );
    }
    for (method, ty) in [
        ("WriteAllText", "System.String"),
        ("WriteAllBytes", "System.Byte[]"),
    ] {
        let storage = s.clone();
        vm.bind(
            MethodKey::new("System.IO.File", method, &["System.String", ty], true),
            move |vm, args| {
                let p = path(&*storage, &text(vm, &args[0])?, true)?;
                let data = if ty == "System.String" {
                    if args[1].is_null() {
                        vec![]
                    } else {
                        String::from_utf16_lossy(&vm.string_value(&args[1])?).into_bytes()
                    }
                } else {
                    if args[1].is_null() {
                        return Err(exception("System.ArgumentNullException", "bytes"));
                    }
                    let ObjectData::Array {
                        element_type,
                        elements,
                        ..
                    } = vm.heap.get(args[1].as_object()?)?
                    else {
                        return Err(Error::InvalidProgram("expected byte array".into()));
                    };
                    if *element_type != TypeHandle::builtin(5) {
                        return Err(Error::InvalidProgram("expected byte array".into()));
                    }
                    elements
                        .iter()
                        .map(|e| e.as_i32().map(|n| n as u8))
                        .collect::<Result<Vec<_>, _>>()?
                };
                storage
                    .write_atomic_existing_parent(&p, &data)
                    .map_err(io)?;
                Ok(None)
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crysirror_core::state::ClientId;
    use crysirror_runtime::vfs::DiskVfs;
    use std::{fs, path::PathBuf};

    #[test]
    #[ignore = "set UNITY_DATA to an AI, StudioNEOV2 or EmotionCreators data directory"]
    fn original_game_manager_round_trips_userinfo_in_isolated_storage() -> anyhow::Result<()> {
        use anyhow::Context;
        let data = PathBuf::from(std::env::var_os("UNITY_DATA").context("UNITY_DATA")?);
        let dir = data
            .file_name()
            .and_then(|s| s.to_str())
            .context("data directory name")?;
        let scratch = std::env::temp_dir().join(format!(
            "unity-userinfo-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let mut vfs = DiskVfs::new(data.parent().context("install root")?, &scratch)?;
        vfs.register(ClientId(1), "unity", "userdata-test")?;
        let store = vfs.storage(ClientId(1))?;
        let managed = VfsPath::new(Mount::Asset, &format!("{dir}/Managed"))?;
        let (mut vm, asm) = crate::managed_runtime::load_player_domain(
            &managed,
            "Assembly-CSharp.dll",
            &[],
            Default::default(),
            Default::default(),
            |p| Ok(store.open_asset(p)?),
        )?;
        let ggm = crate::SerializedFile::open(store.open_asset(&VfsPath::new(
            Mount::Asset,
            &format!("{dir}/globalgamemanagers"),
        )?)?)?;
        crate::player_bindings::install_platform(&mut vm, ggm.platform);
        let id = crate::player_bindings::PlayerIdentity::from_app_info(
            &ggm.unity_version,
            &fs::read(data.join("app.info"))?,
        )?;
        let _clock = crate::player_bindings::install(&mut vm, id);
        crate::player_paths::install(&mut vm, dir, store.clone());
        let class = "Manager.GameSystem";
        let ty = vm.find_type(asm, class)?;
        let system = Value::Object(vm.new_object(&ty)?);
        let saved = VfsPath::new(Mount::Save, "installed/UserData/system/userinfo.dat")?;
        let run =
            |vm: &mut Runtime, method: &str, extra: &[Value]| -> anyhow::Result<Option<Value>> {
                let m = vm.find_method(asm, class, method, extra.len())?;
                let mut args = vec![system.clone()];
                args.extend_from_slice(extra);
                vm.invoke(m, &args).with_context(|| method.to_owned())
            };
        run(&mut vm, ".ctor", &[])?;
        assert_eq!(run(&mut vm, "LoadIdAndPass", &[])?, Some(Value::I32(0)));
        let has_restore = vm.find_method(asm, class, "set_RestoreCode", 1).is_ok();
        let mut fields = vec![("UserUUID", "qa-account"), ("UserPasswd", "qa-token")];
        if has_restore {
            fields.push(("RestoreCode", "qa-restore"));
        }
        for &(name, s) in &fields {
            let arg = Value::Object(vm.string(s)?);
            run(&mut vm, &format!("set_{name}"), &[arg])?;
        }
        run(&mut vm, "SaveIdAndPass", &[])?;
        let expected = if has_restore {
            "1.0.0\r\nqa-account\r\nqa-token\r\nqa-restore\r\n"
        } else {
            "0.0.0\r\nqa-account\r\nqa-token\r\n"
        };
        assert_eq!(store.read(&saved)?, expected.as_bytes());
        for &(name, _) in &fields {
            run(&mut vm, &format!("set_{name}"), &[Value::Null])?;
        }
        assert_eq!(run(&mut vm, "LoadIdAndPass", &[])?, Some(Value::I32(1)));
        for (name, s) in fields {
            let v = run(&mut vm, &format!("get_{name}"), &[])?.context("guest string")?;
            assert_eq!(vm.get_string(v.as_object()?)?, s);
        }
        fs::remove_dir_all(scratch)?;
        Ok(())
    }

    #[test]
    #[ignore = "set UNITY_DATA to an original standalone Mono data directory"]
    fn original_directory_and_file_apis_overlay_installed_userdata_without_mutating_it() -> anyhow::Result<()> {
        let data = PathBuf::from(
            std::env::var_os("UNITY_DATA").ok_or_else(|| anyhow::anyhow!("UNITY_DATA"))?,
        );
        let scratch = std::env::temp_dir().join(format!(
            "crysirror-unity-userdata-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let base = scratch.join("game");
        fs::create_dir_all(base.join("DefaultData/system"))?;
        fs::create_dir_all(base.join("UserData/settings"))?;
        fs::write(
            base.join("DefaultData/system/version.dat"),
            b"\xef\xbb\xbf1.2.3",
        )?;
        fs::write(
            base.join("UserData/settings/player.txt"),
            b"original-user-content",
        )?;
        fs::write(base.join("UserData/settings/private-only.bin"), [0x5a])?;
        let mut vfs = DiskVfs::new(&base, &scratch.join("qa"))?;
        vfs.register(ClientId(1), "unity", "test")?;
        let storage = vfs.storage(ClientId(1))?;
        let mut vm = Runtime::new();
        let cor = vm.load_assembly(&fs::read(data.join("Managed/mscorlib.dll"))?)?;
        crate::player_paths::install(&mut vm, "Game_Data", storage.clone());
        let strarg = |vm: &mut Runtime, s: &str| vm.string(s).map(Value::Object);
        let file = "System.IO.File";
        let dir = "System.IO.Directory";
        let original = strarg(&mut vm, "C:/game/UserData/settings/player.txt")?;
        assert_eq!(
            vm.invoke_static(cor, file, "Exists", std::slice::from_ref(&original))?,
            Some(Value::I32(1))
        );
        let initial = vm
            .invoke_static(cor, file, "ReadAllText", std::slice::from_ref(&original))?
            .unwrap()
            .as_object()?;
        assert_eq!(vm.get_string(initial)?, "original-user-content");
        let d = strarg(&mut vm, "C:/game/Game_Data/../UserData/settings/")?;
        let info = vm
            .invoke_static(cor, dir, "CreateDirectory", &[d])?
            .unwrap()
            .as_object()?;
        assert_eq!(vm.file_system_info_name(info)?, "C:/game/UserData/settings");
        let file_type = vm.find_type(cor, file)?;
        let assembly = vm.assembly(cor)?;
        use crysirror_dotnet::clr::{MethodHandle, metadata::TypeSig};
        let write_lines = assembly
            .type_def(file_type.token)?
            .methods
            .iter()
            .find(|&&token| {
                assembly.method(token).is_ok_and(|m| {
                    m.name == "WriteAllLines"
                        && m.signature.params
                            == [TypeSig::String, TypeSig::SzArray(Box::new(TypeSig::String))]
                })
            })
            .copied()
            .ok_or_else(|| anyhow::anyhow!("File.WriteAllLines(string,string[])"))?;
        let write_lines = MethodHandle::new(cor, write_lines);
        let lines_path = strarg(&mut vm, "UserData/settings/lines.txt")?;
        let guest_lines = VfsPath::new(Mount::Save, "installed/UserData/settings/lines.txt")?;
        let lines_value = |vm: &Runtime, array: &Value| -> anyhow::Result<Vec<String>> {
            let ObjectData::Array {
                element_type,
                elements,
                ..
            } = vm.heap.get(array.as_object()?)?
            else {
                anyhow::bail!("expected String[]");
            };
            assert_eq!(element_type, &TypeHandle::builtin(14));
            elements
                .iter()
                .map(|v| Ok(vm.get_string(v.as_object()?)?))
                .collect()
        };
        let data = crate::player_bindings::string_array(
            &mut vm,
            ["1.0.0", "", "明かり", "", ""]
                .into_iter()
                .map(str::to_owned),
        )?;
        if let ObjectData::Array { elements, .. } = vm.heap.get_mut(data.as_object()?)? {
            elements.set(3, Value::Null)?;
        }
        vm.invoke(write_lines.clone(), &[lines_path.clone(), data])?;
        assert_eq!(
            storage.read(&guest_lines)?,
            "1.0.0\r\n\r\n明かり\r\n\r\n\r\n".as_bytes()
        );
        let read_lines_method =
            vm.find_method_by_signature(&file_type, "ReadAllLines", &[TypeHandle::builtin(14)])?;
        let read_lines = |vm: &mut Runtime| -> anyhow::Result<Vec<String>> {
            let value = vm
                .invoke(read_lines_method.clone(), std::slice::from_ref(&lines_path))?
                .ok_or_else(|| anyhow::anyhow!("ReadAllLines returned void"))?;
            lines_value(vm, &value)
        };
        assert_eq!(read_lines(&mut vm)?, ["1.0.0", "", "明かり", "", ""]);
        let mut mixed = vec![0xff, 0xfe];
        for unit in "a\rb\nc\r\n\r\n\u{2028}終".encode_utf16() {
            mixed.extend(unit.to_le_bytes());
        }
        storage.write_atomic_existing_parent(&guest_lines, &mixed)?;
        assert_eq!(read_lines(&mut vm)?, ["a", "b", "c", "", "\u{2028}終"]);
        let empty = crate::player_bindings::string_array(&mut vm, std::iter::empty())?;
        vm.invoke(write_lines.clone(), &[lines_path.clone(), empty])?;
        assert!(storage.read(&guest_lines)?.is_empty() && read_lines(&mut vm)?.is_empty());
        storage.write_atomic_existing_parent(&guest_lines, b"before")?;
        let err = vm
            .invoke(write_lines, &[lines_path, Value::Null])
            .unwrap_err();
        assert!(format!("{err}").contains("NullReferenceException"), "{err}");
        assert!(storage.read(&guest_lines)?.is_empty());
        let data = strarg(&mut vm, "隔离存档")?;
        vm.invoke_static(cor, file, "WriteAllText", &[original.clone(), data])?;
        let saved = vm
            .invoke_static(cor, file, "ReadAllText", std::slice::from_ref(&original))?
            .unwrap()
            .as_object()?;
        assert_eq!(vm.get_string(saved)?, "隔离存档");
        assert_eq!(
            fs::read(base.join("UserData/settings/player.txt"))?,
            b"original-user-content"
        );
        let raw = vm
            .invoke_static(cor, file, "ReadAllBytes", &[original])?
            .unwrap();
        let copy = strarg(&mut vm, "userdata/settings/copy.dat")?;
        vm.invoke_static(cor, file, "WriteAllBytes", &[copy.clone(), raw])?;
        assert!(storage.exists(&VfsPath::new(
            Mount::Save,
            "installed/UserData/settings/copy.dat"
        )?));
        let shipped = strarg(&mut vm, "DefaultData/system/version.dat")?;
        let ver = vm
            .invoke_static(cor, file, "ReadAllText", std::slice::from_ref(&shipped))?
            .unwrap()
            .as_object()?;
        assert_eq!(vm.get_string(ver)?, "1.2.3");
        assert!(
            vm.invoke_static(cor, file, "WriteAllText", &[shipped, Value::Null])
                .is_err()
        );
        let escape = strarg(&mut vm, "UserData/../../outside")?;
        assert!(
            vm.invoke_static(cor, dir, "CreateDirectory", &[escape])
                .is_err()
        );
        let read = directory_entries(&*storage, "C:/game/UserData", "*", true, false)?;
        assert!(read.iter().any(|p| p.ends_with("settings/copy.dat")));
        let game_files = directory_entries(&*storage, "C:/game", "*", true, false)?;
        for name in ["UserData/settings/private-only.bin", "UserData/settings/player.txt"] {
            assert_eq!(game_files.iter().filter(|p| p.ends_with(name)).count(), 1);
        }
        assert!(
            game_files
                .iter()
                .any(|p| p.ends_with("UserData/settings/copy.dat"))
        );
        fs::remove_dir_all(scratch)?;
        Ok(())
    }
}
