// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! PackinOne-bundled systemEx members (wamsoft/systemEx 71182626) and
//! `Layer.fetchImageSize`, which scripts feature-detect.
//!
//! * `System.waitForAppLock(key, timeout)`: the native opens a named mutex
//!   and answers true when none exists or it is released. No other process
//!   shares named mutexes with this host, so the answer is true.
//! * `System.setDpiAwareness(context)`: wraps user32
//!   `SetThreadDpiAwarenessContext`; where that entry is absent the native
//!   logs once and answers void. The host owns DPI handling, so this takes
//!   that branch.
//! * `System.commandExecute(...)`: starts nothing and answers
//!   `%[status:"failed", exitcode:-1, stdout:[]]`.
//! * `Layer.fetchImageSize(storage)`: `[width, height]` from the image
//!   header without loading it into a layer.
use crate::natives::{Rt, string};
use crysirror_tjs2::{Result, TjsError, runtime::{NativeArgCount, Variant}};

pub(crate) fn install(rt: &mut Rt) {
    if let Some(system) = rt.global_member("System").object_handle() {
        rt.register_object_native_with_arg_count(system, "waitForAppLock", NativeArgCount::AtLeast(1), |_: &mut Rt, _, _| {
            Ok(Variant::Integer(1))
        });
        rt.register_object_native(system, "setDpiAwareness", |rt: &mut Rt, _, a: Vec<Variant>| {
            if !a.is_empty() && !matches!(rt.object_member(rt.global_handle(), "__dpi_logged"), Variant::Integer(1)) {
                let global = rt.global_handle();
                rt.set_object_member(global, "__dpi_logged", Variant::Integer(1));
                rt.host_mut().push_log("SetThreadDpiAwarenessContext not found.".into());
            }
            Ok(Variant::Void)
        });
        // No external process is ever started (owner decision): the call
        // answers the native's failure record.
        rt.register_object_native(system, "commandExecute", |rt: &mut Rt, _, _| {
            let d = rt.alloc_dictionary_object();
            rt.set_object_member(d, "status", Variant::String("failed".into()));
            rt.set_object_member(d, "exitcode", Variant::Integer(-1));
            let lines = rt.alloc_array_object(vec![]);
            rt.set_object_member(d, "stdout", Variant::Object(lines));
            Ok(Variant::Object(d))
        });
        for (name, value) in [("dacUnaware", -1), ("dacSystemAware", -2), ("dacPerMonitorAware", -3), ("dacPerMonitorAwareV2", -4), ("dacUnawareGdiScaled", -5)] {
            rt.set_object_member(system, name, Variant::Integer(value));
        }
    }
    if let Some(layer) = rt.global_member("Layer").object_handle() {
        rt.register_object_native_with_arg_count(layer, "fetchImageSize", NativeArgCount::AtLeast(1), |rt: &mut Rt, _, a: Vec<Variant>| {
            let name = string(&a, 0, "Layer.fetchImageSize")?;
            rt.host_mut().before_image_work()?;
            let storage = rt.host().storage()?;
            let path = storage
                .resolve_with(&name, &[".png", ".bmp", ".jpg", ".jpeg", ".tlg", ".webp"])
                .ok_or_else(|| TjsError::runtime(format!("Layer.fetchImageSize: storage {name:?} not found")))?;
            let bytes = storage.read(&path).map_err(|e| TjsError::runtime(e.to_string()))?;
            let [w, h] = crysirror_image::encoded_dimensions_hint(&bytes)
                .ok_or_else(|| TjsError::runtime(format!("Layer.fetchImageSize: {name:?} has no readable image header")))?;
            let arr = rt.alloc_array_object(vec![Variant::Integer(w.into()), Variant::Integer(h.into())]);
            Ok(Variant::Object(arr))
        });
    }
}

/// `Plugins.link("PackinOne.dll")`: the script-defined `SliceLayer` class
/// (the DLL carries it as embedded TJS; this is an original source with the
/// same members, see `slice_layer.tjs`).
pub(crate) fn install_slice_layer(rt: &mut Rt) -> Result<()> {
    if rt.global_member("SliceLayer").object_handle().is_some() {
        return Ok(());
    }
    crate::natives::run_source(rt, "PackinOne:SliceLayer.tjs", include_str!("slice_layer.tjs"), None)?;
    Ok(())
}

/// Per-client process-environment and registry writes. The host process
/// environment is shared by every client and changing it is not sound while
/// worker threads run, so `writeEnvValue` writes an overlay that this
/// client's readers consult first. The registry exists only as this overlay:
/// `writeRegValue` keeps its values and `readRegValue` reads them back for
/// the lifetime of the client.
#[derive(Default)]
pub(crate) struct State {
    env: std::collections::BTreeMap<String, String>,
    registry: std::collections::BTreeMap<String, RegValue>,
}

#[derive(Clone)]
enum RegValue {
    Text(String),
    Dword(u32),
}

/// Windows environment names compare case-insensitively.
fn env_key(name: &str) -> String {
    name.to_uppercase()
}

/// The value this client sees for environment variable `name`.
pub(crate) fn env_value(host: &crate::host::KrkrHost, name: &str) -> Option<String> {
    if let Some(value) = host.system_ex.env.get(&env_key(name)) {
        return Some(value.clone());
    }
    std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
}

/// `writeRegValue`'s hive selection (`main.cpp:33-71`): the first path
/// segment is matched by fixed character positions of the full hive names,
/// HKEY_CURRENT_USER when nothing matches; the last segment is the value
/// name and the middle the key. The overlay compares case-insensitively.
fn reg_path(path: &str) -> String {
    let chars: Vec<char> = path.chars().collect();
    let split = chars.iter().position(|&c| c == '\\').unwrap_or(chars.len());
    let hive: Vec<char> = chars[..split].iter().map(|c| c.to_ascii_uppercase()).collect();
    let at = |i: usize| hive.get(i).copied();
    let root = match at(5) {
        Some('C') if at(6) == Some('L') => "HKEY_CLASSES_ROOT",
        Some('C') if at(13) == Some('C') => "HKEY_CURRENT_CONFIG",
        Some('L') => "HKEY_LOCAL_MACHINE",
        Some('U') => "HKEY_USERS",
        Some('P') => "HKEY_PERFORMANCE_DATA",
        Some('D') => "HKEY_DYN_DATA",
        _ => "HKEY_CURRENT_USER",
    };
    let last = chars.iter().rposition(|&c| c == '\\').unwrap_or(0);
    let key: String = if last > split { chars[split + 1..last].iter().collect() } else { String::new() };
    let value: String = if chars.get(last) == Some(&'\\') { chars[last + 1..].iter().collect() } else { chars.iter().collect() };
    format!("{root}\\{key}\\{value}").to_lowercase()
}

/// `System.readRegValue` over the overlay; an absent value is void.
pub(crate) fn read_reg_value(rt: &mut Rt, path: &str) -> Variant {
    match rt.host().system_ex.registry.get(&reg_path(path)) {
        Some(RegValue::Text(s)) => Variant::String(s.clone()),
        Some(RegValue::Dword(n)) => Variant::Integer(i64::from(*n)),
        None => Variant::Void,
    }
}

/// Known folders resolved inside the client's save capability root, the
/// same mapping as `System.personalPath`/`appDataPath`. The native answers a
/// local path; this host's local namespace is the scoped storage, so the
/// answer is that storage name. Folders outside the save root (system,
/// program, shell folders) answer "" as a failed SHGetKnownFolderPath.
const KNOWN_FOLDERS: &[(&str, [u8; 16], &str)] = &[
    ("Documents", guid(0xfdd39ad0, 0x238f, 0x46af, [0xad, 0xb4, 0x6c, 0x85, 0x48, 0x03, 0x69, 0xc7]), "file://./savedata/personal"),
    ("RoamingAppData", guid(0x3eb685db, 0x65f9, 0x4cf6, [0xa0, 0x3a, 0xe3, 0xef, 0x65, 0x72, 0x9f, 0x3d]), "file://./savedata/appdata"),
    ("LocalAppData", guid(0xf1b32785, 0x6fba, 0x4fcf, [0x9d, 0x55, 0x7b, 0x8e, 0x7f, 0x15, 0x70, 0x91]), "file://./savedata/localappdata"),
    ("LocalAppDataLow", guid(0xa520a1a4, 0x1780, 0x4ff6, [0xbd, 0x18, 0x16, 0x73, 0x43, 0xc5, 0xaf, 0x16]), "file://./savedata/localappdatalow"),
    ("SavedGames", guid(0x4c5c32ff, 0xbb9d, 0x43b0, [0xb5, 0xb4, 0x2d, 0x72, 0xe5, 0x4e, 0xaa, 0xa4]), "file://./savedata/savedgames"),
    ("Pictures", guid(0x33e28130, 0x4e1e, 0x4676, [0x83, 0x5a, 0x98, 0x39, 0x5c, 0x3b, 0xc3, 0xbb]), "file://./savedata/pictures"),
    ("Videos", guid(0x18989b1d, 0x99b5, 0x455b, [0x84, 0x1c, 0xab, 0x7c, 0x74, 0xe4, 0xdd, 0xfc]), "file://./savedata/videos"),
    ("Music", guid(0x4bd8d571, 0x6d19, 0x48d3, [0xbe, 0x97, 0x42, 0x22, 0x20, 0x08, 0x0e, 0x43]), "file://./savedata/music"),
    ("Downloads", guid(0x374de290, 0x123f, 0x4565, [0x91, 0x64, 0x39, 0xc4, 0x92, 0x5e, 0x46, 0x7b]), "file://./savedata/downloads"),
    ("Desktop", guid(0xb4bfcc3a, 0xdb2c, 0x424c, [0xb0, 0x29, 0x7f, 0xe9, 0x9a, 0x87, 0xc6, 0x41]), "file://./savedata/desktop"),
    ("Profile", guid(0x5e6c858f, 0x0e22, 0x4760, [0x9a, 0xfe, 0xea, 0x33, 0x17, 0xb6, 0x71, 0x73]), "file://./savedata/profile"),
    // `main.cpp:571`: GameBar's Video\Captures.
    ("Captures", guid(0xedc0fe71, 0x98d8, 0x4f4a, [0xb9, 0x20, 0xc8, 0xdc, 0x13, 0x3c, 0xb1, 0x65]), "file://./savedata/videos/captures"),
];

/// The 16-byte octet layout `getKnownFolderPath` decodes (`main.cpp:590-603`):
/// Data1-3 big-endian, then Data4.
const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
    let a = d1.to_be_bytes();
    let b = d2.to_be_bytes();
    let c = d3.to_be_bytes();
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4], d4[5], d4[6], d4[7]]
}

/// Every FOLDERID name in the native table (`main.cpp:503-570`); a name
/// outside it logs "Unknown FOLDERID" and answers void.
const FOLDER_NAMES: &[&str] = &[
    "Fonts", "Desktop", "Startup", "Programs", "StartMenu", "Recent", "SendTo", "Documents", "Favorites",
    "NetHood", "PrintHood", "Templates", "CommonStartup", "CommonPrograms", "CommonStartMenu",
    "PublicDesktop", "ProgramData", "CommonTemplates", "PublicDocuments", "RoamingAppData",
    "LocalAppData", "LocalAppDataLow", "InternetCache", "Cookies", "History", "System", "SystemX86",
    "Windows", "Profile", "Pictures", "ProgramFilesX86", "ProgramFilesCommonX86", "ProgramFilesX64",
    "ProgramFilesCommonX64", "ProgramFiles", "ProgramFilesCommon", "AdminTools", "CommonAdminTools",
    "Music", "Videos", "PublicPictures", "PublicMusic", "PublicVideos", "ResourceDir",
    "LocalizedResourcesDir", "CommonOEMLinks", "CDBurning", "UserProfiles", "Playlists",
    "SamplePlaylists", "SampleMusic", "SamplePictures", "SampleVideos", "PhotoAlbums", "Public",
    "Downloads", "PublicDownloads", "SavedSearches", "QuickLaunch", "Contacts", "SidebarParts",
    "SidebarDefaultParts", "PublicGameTasks", "GameTasks", "SavedGames", "Links", "OriginalImages",
    "Captures",
];

fn url_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 3);
    for &c in bytes {
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~') {
            out.push(c as char);
        } else {
            out.push('%');
            out.push(HEX[usize::from(c >> 4)] as char);
            out.push(HEX[usize::from(c & 15)] as char);
        }
    }
    out
}

/// `urldecode` (`main.cpp:231-283`): a character above U+00FF or a `%`
/// without two following characters is an invalid parameter; the two
/// characters go through `strtol(.., 16)`, which stops at the first
/// non-hex digit.
fn url_decode(text: &str) -> Result<Vec<u8>> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i] as u32;
        if ch > 0xff {
            return Err(TjsError::invalid_param());
        }
        if chars[i] == '%' {
            if i + 2 >= chars.len() {
                return Err(TjsError::invalid_param());
            }
            let mut n = 0u32;
            for c in &chars[i + 1..i + 3] {
                match c.to_digit(16) {
                    Some(d) => n = n * 16 + d,
                    None => break,
                }
            }
            out.push(n as u8);
            i += 3;
        } else {
            out.push(ch as u8);
            i += 1;
        }
    }
    Ok(out)
}

/// `Plugins.link("systemEx.dll")`: the members PackinOne bundles plus the
/// rest of wamsoft/systemEx 71182626 `SystemExEntry` (`main.cpp:658-694`).
/// `FunctionIfMissing` members keep an engine or windowEx implementation.
pub(crate) fn install_plugin(rt: &mut Rt) {
    install(rt);
    let Some(system) = rt.global_member("System").object_handle() else {
        return;
    };
    let missing = |rt: &Rt, name: &str| matches!(rt.object_member(system, name), Variant::Void);
    if missing(rt, "readEnvValue") {
        rt.register_object_native(system, "readEnvValue", crate::plugin_ports::window_ex::system_read_env_value);
    }
    if missing(rt, "expandEnvString") {
        rt.register_object_native(system, "expandEnvString", crate::plugin_ports::window_ex::system_expand_env_string);
    }
    if missing(rt, "getAboutString") {
        rt.register_object_native(system, "getAboutString", crate::plugin_ports::window_ex::system_get_about_string);
    }
    if missing(rt, "writeEnvValue") {
        // `main.cpp:134-156`: answers the previous value ("" when unset) and
        // sets the new one.
        rt.register_object_native(system, "writeEnvValue", |rt: &mut Rt, _, a: Vec<Variant>| {
            if a.len() < 2 {
                return Err(TjsError::bad_param_count());
            }
            let Variant::String(name) = &a[0] else { return Err(TjsError::invalid_param()) };
            if name.is_empty() {
                return Err(TjsError::invalid_param());
            }
            let value = a[1].to_tjs_string()?;
            let old = env_value(rt.host(), name).unwrap_or_default();
            rt.host_mut().system_ex.env.insert(env_key(name), value);
            Ok(Variant::String(old))
        });
    }
    if missing(rt, "urlencode") {
        rt.register_object_native(system, "urlencode", |_: &mut Rt, _, a: Vec<Variant>| {
            let Some(v) = a.first() else { return Ok(Variant::Void) };
            let text = v.to_tjs_string()?;
            let utf8 = !matches!(a.get(1), Some(f) if f.to_integer()? == 0);
            let bytes = if utf8 {
                text.into_bytes()
            } else {
                encoding_rs::SHIFT_JIS.encode(&text).0.into_owned()
            };
            Ok(Variant::String(url_encode(&bytes)))
        });
    }
    if missing(rt, "urldecode") {
        rt.register_object_native(system, "urldecode", |_: &mut Rt, _, a: Vec<Variant>| {
            let Some(v) = a.first() else { return Ok(Variant::Void) };
            let text = v.to_tjs_string()?;
            let utf8 = !matches!(a.get(1), Some(f) if f.to_integer()? == 0);
            let bytes = url_decode(&text)?;
            if utf8 {
                // TVPUtf8ToWideCharString fails (length <= 0) on malformed
                // input and the result stays void.
                return Ok(match String::from_utf8(bytes) {
                    Ok(s) if !s.is_empty() => Variant::String(s),
                    _ => Variant::Void,
                });
            }
            // ttstr(const char*) converts through the system narrow code
            // page and ends at the first NUL.
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            Ok(Variant::String(encoding_rs::SHIFT_JIS.decode(&bytes[..end]).0.into_owned()))
        });
    }
    install_reg_write(rt, system);
    // RtlGetVersion is absent on this host: the native's failure branch
    // answers void (`main.cpp:452-480`).
    rt.register_object_native(system, "getOSVersion", |_: &mut Rt, _, _| Ok(Variant::Void));
    rt.register_object_native_with_arg_count(system, "getKnownFolderPath", NativeArgCount::AtLeast(1), |rt: &mut Rt, _, a: Vec<Variant>| {
        let entry = match &a[0] {
            Variant::Octet(bytes) => {
                if bytes.len() != 16 {
                    return Err(TjsError::invalid_param());
                }
                KNOWN_FOLDERS.iter().find(|f| f.1[..] == bytes[..]).map(|f| f.2).or(Some(""))
            }
            Variant::String(name) => {
                if !FOLDER_NAMES.contains(&name.as_str()) {
                    rt.host_mut().push_log(format!("Unknown FOLDERID : {name}"));
                    return Ok(Variant::Void);
                }
                Some(KNOWN_FOLDERS.iter().find(|f| f.0 == name).map_or("", |f| f.2))
            }
            _ => return Ok(Variant::Void),
        };
        Ok(entry.map_or(Variant::Void, |p| Variant::String(p.into())))
    });
    // Message pumping belongs to the host's event loop; the script call
    // returns at once and events run on their normal turn.
    for name in ["processApplicationMessages", "handleApplicationMessage"] {
        rt.register_object_native(system, name, |_: &mut Rt, _, _| Ok(Variant::Void));
    }
    // No DLL is ever loaded, so DLL search paths have nothing to change:
    // the natives answer false/0 as when kernel32 lacks the entry.
    rt.register_object_native(system, "setDefaultDllDirectories", |_: &mut Rt, _, _| Ok(Variant::Integer(0)));
    rt.register_object_native(system, "addDllDirectory", |_: &mut Rt, _, _| Ok(Variant::Integer(0)));
    rt.register_object_native(system, "removeDllDirectory", |_: &mut Rt, _, _| Ok(Variant::Integer(0)));
    for (name, value) in [("llsApplicationDir", 0x200), ("llsDefaultDirs", 0x1000), ("llsSystem32", 0x800), ("llsUserDirs", 0x400)] {
        rt.set_object_member(system, name, Variant::Integer(value));
    }
}

fn install_reg_write(rt: &mut Rt, system: crysirror_tjs2::runtime::ObjectHandle) {
    // `main.cpp:27-111`: string values are REG_SZ, integers REG_DWORD; any
    // other type writes nothing.
    rt.register_object_native(system, "writeRegValue", |rt: &mut Rt, _, a: Vec<Variant>| {
        if a.len() < 2 {
            return Err(TjsError::bad_param_count());
        }
        let path = reg_path(&a[0].to_tjs_string()?);
        let value = match &a[1] {
            Variant::String(s) => Some(RegValue::Text(s.clone())),
            Variant::Integer(n) => Some(RegValue::Dword(*n as u32)),
            _ => None,
        };
        if let Some(value) = value {
            rt.host_mut().system_ex.registry.insert(path, value);
        }
        Ok(Variant::Void)
    });
}

pub(crate) fn install_registry(rt: &mut Rt, system: crysirror_tjs2::runtime::ObjectHandle) {
    install_reg_write(rt, system);
    rt.register_object_native(system, "deleteRegValue", |rt: &mut Rt, _, a: Vec<Variant>| {
        let key = reg_path(&string(&a, 0, "deleteRegValue")?);
        rt.host_mut().system_ex.registry.remove(&key);
        Ok(Variant::Void)
    });
    rt.register_object_native(system, "deleteRegKey", |rt: &mut Rt, _, a: Vec<Variant>| {
        let key = string(&a, 0, "deleteRegKey")?;
        let prefix = reg_path(&format!("{}\\", key.trim_end_matches('\\')));
        let registry = &mut rt.host_mut().system_ex.registry;
        // RegDeleteKey cannot remove a key with subkeys.
        if !registry.keys().any(|k| k.strip_prefix(&prefix).is_some_and(|s| s.contains('\\'))) {
            registry.retain(|k, _| !k.starts_with(&prefix));
        }
        Ok(Variant::Void)
    });
}

// WScript.Shell through the same per-client overlay as registory.dll.
// Only registry values are emulated. No command execution or host access.
pub(crate) fn shell_registry(rt: &mut Rt, op: &str, args: &[Variant]) -> Result<Variant> {
    let invalid = || TjsError::runtime("WScript.Shell: invalid registry operation");
    let path = args.first().ok_or_else(invalid)?.to_tjs_string()?;
    let (root, rest) = path.split_once('\\').ok_or_else(invalid)?;
    let hive = match root.to_ascii_uppercase().as_str() {
        "HKCR" | "HKEY_CLASSES_ROOT" => "HKEY_CLASSES_ROOT",
        "HKCU" | "HKEY_CURRENT_USER" => "HKEY_CURRENT_USER",
        "HKLM" | "HKEY_LOCAL_MACHINE" => "HKEY_LOCAL_MACHINE",
        "HKU" | "HKEY_USERS" => "HKEY_USERS",
        "HKCC" | "HKEY_CURRENT_CONFIG" => "HKEY_CURRENT_CONFIG",
        _ => return Err(invalid()),
    };
    if rest.is_empty() || rest.contains('\0') {
        return Err(invalid());
    }
    let full = format!("{hive}\\{rest}");
    let key = reg_path(&full);
    match op {
        "regread" => match read_reg_value(rt, &full) {
            Variant::Void => return Err(invalid()),
            v => return Ok(v),
        },
        "regwrite" => {
            let v = args.get(1).ok_or_else(invalid)?;
            let typ = args.get(2).map(Variant::to_tjs_string).transpose()?;
            let entry = match typ.as_deref().unwrap_or("REG_SZ").to_ascii_uppercase().as_str() {
                "REG_DWORD" => RegValue::Dword(v.to_integer()? as u32),
                "REG_SZ" | "REG_EXPAND_SZ" => RegValue::Text(v.to_tjs_string()?),
                _ => return Err(invalid()),
            };
            rt.host_mut().system_ex.registry.insert(key, entry);
        }
        "regdelete" => {
            let registry = &mut rt.host_mut().system_ex.registry;
            if rest.ends_with('\\') {
                if registry.keys().any(|k| k.strip_prefix(&key).is_some_and(|suffix| suffix.contains('\\'))) {
                    return Err(invalid());
                }
                let n = registry.len();
                registry.retain(|k, _| !k.starts_with(&key));
                if n == registry.len() {
                    return Err(invalid());
                }
            } else if registry.remove(&key).is_none() {
                return Err(invalid());
            }
        }
        _ => return Err(invalid()),
    }
    Ok(Variant::Void)
}
