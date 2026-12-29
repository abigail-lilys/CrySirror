// SPDX-License-Identifier: MPL-2.0
//! Standalone Windows player paths in the guest namespace. These names also
//! work when the asset capability behind C:/game is an SMB share.
#[path = "player_files.rs"]
mod files;
pub(crate) use files::{path as file_path, read as read_image};
#[path = "player_host_fs.rs"]
mod host_fs;
#[cfg(feature = "il2cpp-guest")]
#[path = "player_guest_files.rs"]
pub(crate) mod guest_files;
#[path="player_prefetch.rs"]
pub(crate) mod prefetch;
#[cfg(test)]
#[path = "player_xml_tests.rs"]
mod xml_tests;
use crysirror_dotnet::clr::{Error, Runtime, Value, runtime::MethodKey};

use crysirror_core::{
    path::{Mount, VfsPath},
    service::ClientStorage,
};
use std::sync::Arc;

const GAME: &str = "C:/game";

fn exception(class: &str, message: &str) -> Error {
    Error::Managed {
        type_name: class.into(),
        message: message.into(),
        stack_trace: Vec::new(),
    }
}

fn text(vm: &Runtime, value: &Value) -> Result<String, Error> {
    if value.is_null() {
        return Err(exception("System.ArgumentNullException", "path"));
    }
    Ok(String::from_utf16_lossy(&vm.string_value(value)?))
}

/// Purely lexical Win32 resolution. Absolute paths can name other directories;
/// possession of a string gives the guest no file or directory capability.
pub(super) fn absolute(path: &str) -> Result<String, Error> {
    if path.trim().is_empty()
        || path
            .chars()
            .any(|c| c < ' ' || matches!(c, '"' | '<' | '>' | '|'))
    {
        return Err(exception("System.ArgumentException", "invalid path"));
    }
    let p = path.replace('\\', "/");
    if p.starts_with("//") {
        return Err(Error::Unsupported(
            "UNC path outside virtual Unity drive".into(),
        ));
    }
    let rooted = if let Some((drive, rest)) = p.split_once(':') {
        if !drive.eq_ignore_ascii_case("C")
            || (!rest.starts_with('/') && !rest.is_empty())
            || rest.contains(':')
        {
            return Err(Error::Unsupported(
                "Unity drive-relative or foreign-drive path".into(),
            ));
        }
        if rest.is_empty() {
            GAME.to_owned()
        } else {
            format!("C:{rest}")
        }
    } else if p.starts_with('/') {
        format!("C:{p}")
    } else {
        format!("{GAME}/{p}")
    };
    let mut parts = Vec::new();
    for part in rooted[2..].split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    Ok(format!("C:/{}", parts.join("/")))
}

fn string(vm: &mut Runtime, s: &str) -> Result<Option<Value>, Error> {
    Ok(Some(Value::Object(vm.string(s)?)))
}

/// Map lexical Windows names to a client capability, including the mount root.
fn scope(path: &str) -> Result<(Mount, String), Error> {
    let path = absolute(path)?;
    let without_drive = path.strip_prefix("C:/").unwrap_or("");
    let (dir, relative) = without_drive.split_once('/').unwrap_or((without_drive, ""));
    let (first, rest) = relative.split_once('/').unwrap_or((relative, ""));
    if dir.eq_ignore_ascii_case("game") && first.eq_ignore_ascii_case("UserData") {
        // UserData belongs to the guest installation, including relative paths
        // produced from Application.dataPath/../. Keep original player saves isolated.
        let name = if rest.is_empty() {
            "installed/UserData".to_owned()
        } else {
            format!("installed/UserData/{rest}")
        };
        let scoped = VfsPath::new(Mount::Save, &name).map_err(|e| Error::Io(e.to_string()))?;
        return Ok((Mount::Save, scoped.relative().to_owned()));
    }
    let mount = match dir.to_ascii_lowercase().as_str() {
        "game" => Mount::Asset,
        "save" => Mount::Save,
        "cache" => Mount::Cache,
        _ => {
            return Err(Error::Unsupported(
                "path outside Unity player mounts".into(),
            ));
        }
    };
    let name = if relative.is_empty() {
        String::new()
    } else {
        VfsPath::new(mount, relative)
            .map_err(|e| Error::Io(e.to_string()))?
            .relative()
            .to_owned()
    };
    Ok((mount, name))
}

/// The installed UserData seeds the isolated copy: a name absent from the
/// save mount is read from the installation, and writes stay in the save.
fn installed_user_data(relative: &str) -> Option<String> {
    let rest = relative.strip_prefix("installed/UserData")?;
    (rest.is_empty() || rest.starts_with('/')).then(|| format!("UserData{rest}"))
}

/// The metadata and listing queries of the path helpers: plain client
/// storage, or the guest file system with its entry cache.
pub(crate) trait Lookup {
    fn metadata(&self, mount: Mount, relative: &str) -> crysirror_core::Result<Option<crysirror_core::service::StorageMetadata>>;
    fn list(&self, mount: Mount, dir: &str) -> crysirror_core::Result<Vec<String>>;
}

impl Lookup for dyn ClientStorage + '_ {
    fn metadata(&self, mount: Mount, relative: &str) -> crysirror_core::Result<Option<crysirror_core::service::StorageMetadata>> {
        ClientStorage::metadata(self, mount, relative)
    }
    fn list(&self, mount: Mount, dir: &str) -> crysirror_core::Result<Vec<String>> {
        ClientStorage::list(self, mount, dir)
    }
}

/// A guest path's writable mount (the game's own files are read-only).
pub(crate) fn scope_write(path: &str) -> Result<(Mount, String), Error> {
    let (mount, relative) = scope(path)?;
    if mount == Mount::Asset {
        return Err(Error::Unsupported("the player's game files are read-only".into()));
    }
    Ok((mount, relative))
}

pub(crate) fn scope_read(storage: &(impl Lookup + ?Sized), path: &str) -> Result<(Mount, String), Error> {
    let (mount, relative) = scope(path)?;
    if mount == Mount::Save
        && let Some(installed) = installed_user_data(&relative)
        && storage.metadata(mount, &relative).map_err(|e| Error::Io(e.to_string()))?.is_none()
        && storage
            .metadata(Mount::Asset, &installed)
            .map_err(|e| Error::Io(e.to_string()))?
            .is_some()
    {
        return Ok((Mount::Asset, installed));
    }
    Ok((mount, relative))
}

fn list_merged(storage: &(impl Lookup + ?Sized), mount: Mount, dir: &str) -> Result<Vec<String>, Error> {
    let io = |e: crysirror_core::Error| Error::Io(e.to_string());
    let mut names = if storage.metadata(mount, dir).map_err(io)?.is_some() {
        storage.list(mount, dir).map_err(io)?
    } else {
        Vec::new()
    };
    if mount == Mount::Save
        && let Some(installed) = installed_user_data(dir)
        && storage.metadata(Mount::Asset, &installed).map_err(io)?.is_some_and(|m| m.is_directory)
    {
        merge_installed_names(&mut names, storage.list(Mount::Asset, &installed).map_err(io)?);
    }
    Ok(names)
}

// Directory.GetFiles may merge thousands of installed files into an empty
// overlay. Index once, keeping overlay spelling and the first installed
// spelling for a case collision, then preserve the original lexical order.
fn merge_installed_names(names: &mut Vec<String>, installed: Vec<String>) {
    let mut seen = std::collections::HashSet::with_capacity(names.len() + installed.len());
    seen.extend(names.iter().map(|s| s.to_ascii_lowercase()));
    names.extend(installed.into_iter().filter(|s| seen.insert(s.to_ascii_lowercase())));
    names.sort();
}

fn directory_entries(
    storage: &(impl Lookup + ?Sized),
    path: &str,
    pattern: &str,
    recursive: bool,
    dirs: bool,
) -> Result<Vec<String>, Error> {
    let (mount, relative) = scope_read(storage, path)?;
    if pattern.contains(['/', '\\', ':']) {
        return Err(Error::Unsupported(
            "directory separators in search pattern".into(),
        ));
    }
    if pattern.is_empty() {
        return Ok(vec![]);
    }
    let io = |e: crysirror_core::Error| Error::Io(e.to_string());
    let Some(root) = storage.metadata(mount, &relative).map_err(io)? else {
        return Err(exception("System.IO.DirectoryNotFoundException", path));
    };
    if !root.is_directory {
        return Err(exception("System.IO.IOException", path));
    }
    let mut pending = vec![path.to_owned()];
    let mut output = Vec::new();
    let mut visited = 0usize;
    while let Some(guest) = pending.pop() {
        let (mount, dir) = scope(&guest)?;
        let mut names = list_merged(storage, mount, &dir)?;
        if mount == Mount::Asset
            && dir.is_empty()
            && !names.iter().any(|s| s.eq_ignore_ascii_case("UserData"))
            && storage
                .metadata(Mount::Save, "installed/UserData")
                .map_err(io)?
                .is_some()
        {
            names.push("UserData".into());
            names.sort();
        }
        for name in names {
            visited += 1;
            if visited > 1_000_000 {
                return Err(Error::ResourceLimit(
                    "Unity directory enumeration limit".into(),
                ));
            }
            if name.contains(['/', '\\', ':']) || matches!(name.as_str(), "" | "." | "..") {
                return Err(Error::Io("invalid storage directory entry".into()));
            }
            let guest = format!("{}/{}", guest.trim_end_matches(['/', '\\']), name);
            let (child_mount, relative) = scope_read(storage, &guest)?;
            let Some(entry) = storage.metadata(child_mount, &relative).map_err(io)? else {
                continue;
            };
            if entry.is_directory == dirs && crysirror_resource::dos_glob::matches(pattern, &name) {
                output.push(guest.clone());
            }
            if recursive && entry.is_directory {
                pending.push(guest);
            }
        }
    }
    Ok(output)
}

fn install_directory(vm: &mut Runtime, storage: Arc<host_fs::StorageFs>) {
    for (owner, dir) in [("System.IO.Directory", true), ("System.IO.File", false)] {
        let s = storage.clone();
        vm.bind(
            MethodKey::new(owner, "Exists", &["System.String"], true),
            move |vm, a| {
                let exists = (!a[0].is_null())
                    .then(|| text(vm, &a[0]).ok())
                    .flatten()
                    .and_then(|p| scope_read(&*s, &p).ok())
                    .and_then(|(m, p)| Lookup::metadata(&*s, m, &p).ok().flatten())
                    .is_some_and(|i| i.is_directory == dir);
                Ok(Some(Value::I32(i32::from(exists))))
            },
        );
    }
    for (name, dirs) in [("GetFiles", false), ("GetDirectories", true)] {
        for count in 1..=3 {
            let s = storage.clone();
            vm.bind(
                MethodKey::new(
                    "System.IO.Directory",
                    name,
                    &["System.String", "System.String", "System.IO.SearchOption"][..count],
                    true,
                ),
                move |vm, a| {
                    let path = text(vm, &a[0])?;
                    let pattern = if count >= 2 {
                        text(vm, &a[1])?
                    } else {
                        "*".into()
                    };
                    let recursive = if count == 3 {
                        match a[2].as_i32()? {
                            0 => false,
                            1 => true,
                            _ => {
                                return Err(exception(
                                    "System.ArgumentOutOfRangeException",
                                    "searchOption",
                                ));
                            }
                        }
                    } else {
                        false
                    };
                    let names = directory_entries(&*s, &path, &pattern, recursive, dirs)?;
                    Ok(Some(crate::player_bindings::string_array(
                        vm,
                        names.into_iter(),
                    )?))
                },
            );
        }
    }
}

// System.IO.Path uses the Windows player's separators even on a Unix host.
fn filename_part<'a>(path: &'a str, method: &str) -> &'a str {
    let name = path.rsplit(['/', '\\', ':']).next().unwrap_or("");
    match (method, name.rfind('.')) {
        ("GetFileNameWithoutExtension", Some(i)) => &name[..i],
        ("GetExtension", Some(i)) if i + 1 < name.len() => &name[i..],
        ("GetExtension", _) => "",
        _ => name,
    }
}

const DIR: &str = "System.IO.DirectoryInfo";
pub fn install(vm: &mut Runtime, data_dir: &str, storage: Arc<dyn ClientStorage>) -> Arc<prefetch::Pipeline> {
    let exe = format!("{}.exe", data_dir.trim_end_matches('/').strip_suffix("_Data").unwrap_or(data_dir));
    let fs = Arc::new(host_fs::StorageFs(storage.clone(), exe, Default::default()));
    vm.set_host_file_system(fs.clone());
    files::install(vm, storage.clone());
    let catalog = fs.2.catalog.clone();
    install_directory(vm, fs);
    for method in ["GetExtension", "GetFileName", "GetFileNameWithoutExtension"] {
        vm.bind(
            MethodKey::new("System.IO.Path", method, &["System.String"], true),
            move |vm, args| {
                if args[0].is_null() {
                    return Ok(Some(Value::Null));
                }
                let path = text(vm, &args[0])?;
                if path
                    .chars()
                    .any(|c| c < ' ' || matches!(c, '"' | '<' | '>' | '|'))
                {
                    return Err(exception("System.ArgumentException", "invalid path"));
                }
                string(vm, filename_part(&path, method))
            },
        );
    }
    for (method, path_chars) in [("GetInvalidFileNameChars", true), ("GetInvalidPathChars", false)] {
        vm.bind(MethodKey::new("System.IO.Path", method, &[], true), move |vm, _| {
            // The Windows player's sets.
            let mut chars: Vec<u16> = vec![b'"' as u16, b'<' as u16, b'>' as u16, b'|' as u16];
            chars.extend(0..32u16);
            if path_chars {
                chars.extend([b':' as u16, b'*' as u16, b'?' as u16, b'\\' as u16, b'/' as u16]);
            }
            let ty = vm.builtin("System.Char");
            let values = chars.into_iter().map(|c| Value::I32(i32::from(c))).collect();
            Ok(Some(Value::Object(vm.new_array(ty, values)?)))
        });
    }
    for (getter, path) in [
        ("get_dataPath", format!("{GAME}/{data_dir}")),
        // The 1.x relay target of the same property.
        ("Internal_Get_Custom_PropDataPath", format!("{GAME}/{data_dir}")),
        (
            "get_streamingAssetsPath",
            format!("{GAME}/{data_dir}/StreamingAssets"),
        ),
        ("get_persistentDataPath", "C:/save".into()),
        ("get_temporaryCachePath", "C:/cache".into()),
    ] {
        vm.bind(
            MethodKey::new("UnityEngine.Application", getter, &[], true),
            move |vm, _| string(vm, &path),
        );
    }
    vm.bind(
        MethodKey::new("System.Environment", "get_CurrentDirectory", &[], true),
        |vm, _| string(vm, GAME),
    );
    vm.bind(
        MethodKey::new("System.IO.Directory", "GetCurrentDirectory", &[], true),
        |vm, _| string(vm, GAME),
    );
    vm.bind(
        MethodKey::new("System.IO.Path", "GetFullPath", &["System.String"], true),
        |vm, args| {
            let path = absolute(&text(vm, &args[0])?)?;
            string(vm, &path)
        },
    );
    vm.bind(
        MethodKey::new(DIR, ".ctor", &["System.String"], false),
        |vm, args| {
            let path = absolute(&text(vm, &args[1])?)?;
            vm.set_file_system_info_name(args[0].as_object()?, &path)?;
            Ok(None)
        },
    );
    for owner in [DIR, "System.IO.FileSystemInfo"] {
        for (method, basename) in [("get_FullName", false), ("get_Name", true)] {
            vm.bind(
                MethodKey::new(owner, method, &[], false),
                move |vm, args| {
                    let path = vm.file_system_info_name(args[0].as_object()?)?;
                    let s = if basename && path != "C:/" {
                        path.rsplit('/').next().unwrap_or(&path)
                    } else {
                        &path
                    };
                    string(vm, s)
                },
            );
        }
    }
    vm.bind(MethodKey::new(DIR, "get_Parent", &[], false), |vm, args| {
        let path = vm.file_system_info_name(args[0].as_object()?)?;
        if path == "C:/" {
            return Ok(Some(Value::Null));
        }
        let (prefix, _) = path
            .rsplit_once('/')
            .ok_or_else(|| Error::InvalidProgram("invalid directory object".into()))?;
        let parent = vm.new_directory_info(if prefix == "C:" { "C:/" } else { prefix })?;
        Ok(Some(Value::Object(parent)))
    });
    catalog
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_catalog_merge_keeps_overlay_priority_and_order() {
        let mut local = vec!["A.PNG".to_owned(), "local.png".to_owned()];
        let mut files: Vec<_> = (0..11_060).rev().map(|i| format!("{i:05}.png")).collect();
        files.extend(["a.png", "B.png", "b.png", "日.PNG", "日.png"].map(String::from));
        merge_installed_names(&mut local, files);
        assert_eq!(local.len(), 11_064);
        assert_eq!(local[0], "00000.png");
        assert_eq!(&local[11_059..], ["11059.png", "A.PNG", "B.png", "local.png", "日.PNG"]);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn scoped_file_moves_are_exclusive_and_preserve_targets_on_failure() -> anyhow::Result<()> {
        use crysirror_core::state::ClientId;
        use crysirror_dotnet::clr::runtime::io::host_fs::HostFileSystem;
        let scratch = std::env::temp_dir().join(format!("crys-unity-move-{}-{}",
            std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()));
        let root = scratch.join("game");
        std::fs::create_dir_all(root.join("UserData"))?;
        std::fs::write(root.join("UserData/seed.bin"), [82])?;
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&root, &scratch.join("state"))?;
        let client = ClientId(1);
        vfs.register(client, "unity", "file-move")?;
        let fs = Arc::new(host_fs::StorageFs(vfs.storage(client)?, "fixture.exe".into(), Default::default()));
        let mut vm = Runtime::with_game_config(Default::default());
        vm.set_host_file_system(fs.clone());
        let asm = vm.load_assembly(include_bytes!("../../crysirror-dotnet/tests/fixtures/FileReplace.dll.bytes"))?;
        let dir = Value::Object(vm.string("C:/save/replace")?);
        assert_eq!(vm.invoke_static(asm, "FileReplace", "Run", &[dir])?, Some(Value::I32(0)));

        let target = "C:/save/result.bin";
        let a = "C:/save/first.bin";
        let b = "C:/save/second.bin";
        fs.write(a, &[1])?;
        fs.write(b, &[2])?;
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| fs.rename_no_replace(a, target));
            let second = scope.spawn(|| fs.rename_no_replace(b, target));
            (first.join().unwrap(), second.join().unwrap())
        });
        assert_ne!(first.is_ok(), second.is_ok());
        let (won, kept, payload) = if first.is_ok() { (a, b, 1) } else { (b, a, 2) };
        assert!(HostFileSystem::metadata(&*fs, won).is_none());
        assert_eq!(fs.read(kept)?, [3-payload]);
        assert_eq!(fs.read(target)?, [payload]);
        assert!(fs.rename(won, target).is_err());
        assert!(fs.rename("C:/game/UserData/seed.bin", target).is_err());
        assert_eq!(fs.read(target)?, [payload]);
        assert_eq!(std::fs::read(root.join("UserData/seed.bin"))?, [82]);
        std::fs::remove_dir_all(scratch)?;
        Ok(())
    }

    #[test]
    fn windows_extensions_use_the_last_component() {
        assert_eq!(
            filename_part("C:\\assets.new\\file.BIN", "GetExtension"),
            ".BIN"
        );
        assert_eq!(filename_part(".config", "GetFileNameWithoutExtension"), "");
        assert_eq!(filename_part("dir.old/", "GetExtension"), "");
        assert_eq!(filename_part("dir/foo.", "GetExtension"), "");
    }

    #[test]
    fn resolves_relative_to_guest_installation() {
        assert_eq!(absolute("Game_Data/../abdata/").unwrap(), "C:/game/abdata");
        assert_eq!(absolute("c:\\game\\Game_Data\\..").unwrap(), GAME);
        assert_eq!(absolute("/cache").unwrap(), "C:/cache");
        assert!(absolute("D:userdata").is_err());
        assert!(absolute("//server/share").is_err());
    }
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn scoped_file_list_obeys_directory_kind_wildcard_and_recursion() -> anyhow::Result<()> {
        use crysirror_core::state::ClientId;
        let scratch = std::env::temp_dir().join(format!(
            "crysirror-unity-enum-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        ));
        let root = scratch.join("assets");
        std::fs::create_dir_all(root.join("packages/inner"))?;
        std::fs::write(root.join("packages/A.BIN"), [])?;
        std::fs::write(root.join("packages/file.txt"), [])?;
        std::fs::write(root.join("packages/inner/B.bin"), [])?;
        let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&root, &scratch.join("state"))?;
        let client = ClientId(1);
        vfs.register(client, "unity", "fixture")?;
        let s = vfs.storage(client)?;
        assert_eq!(
            directory_entries(&*s, "packages", "*.bin", false, false)?,
            ["packages/A.BIN"]
        );
        let mut all = directory_entries(&*s, "packages", "*.bin", true, false)?;
        all.sort();
        assert_eq!(all, ["packages/A.BIN", "packages/inner/B.bin"]);
        assert_eq!(
            directory_entries(&*s, "packages", "*", false, true)?,
            ["packages/inner"]
        );
        assert!(directory_entries(&*s, "C:/outside", "*", false, false).is_err());
        std::fs::remove_dir_all(scratch)?;
        Ok(())
    }
}
