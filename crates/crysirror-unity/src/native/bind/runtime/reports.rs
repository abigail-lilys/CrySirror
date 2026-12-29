// SPDX-License-Identifier: MPL-2.0
//! Local player reports, under the same scoped cache as guest files.
//! Guest-provided strings are never interpreted as paths.
use crate::native::{
    Engine, R, Shared,
    bind::on,
    host,
    math::{bool_arg, boolean, put},
    text,
};
use crysirror_core::path::{Mount, VfsPath};
use crysirror_dotnet::clr::{Runtime, Value};
const FOLDER: &str = "CrashReports";
const REPORT: &str = "UnityEngine.CrashReport";
const HANDLER: &str = "UnityEngine.CrashReportHandler.CrashReportHandler";
fn path(id: &str) -> R<VfsPath> {
    let stem = id
        .strip_suffix(".report")
        .ok_or_else(|| host("invalid crash report name"))?;
    if stem.is_empty() || stem.len() > 30 || !stem.bytes().all(|c| c.is_ascii_digit()) {
        return Err(host("invalid crash report identifier"));
    }
    VfsPath::new(Mount::Cache, &format!("{FOLDER}/{id}")).map_err(|err| host(err.to_string()))
}
fn reports(e: &Engine) -> R<Vec<String>> {
    let entries = match e.storage.list(Mount::Cache, FOLDER) {
        Ok(list) => list,
        Err(crysirror_core::Error::NotFound) => vec![],
        Err(err) => return Err(host(err.to_string())),
    };
    let mut ids = entries
        .into_iter()
        .map(|name| {
            name.strip_prefix("CrashReports/")
                .unwrap_or(&name)
                .to_owned()
        })
        .filter(|name| path(name).is_ok())
        .collect::<Vec<_>>();
    ids.sort_unstable();
    Ok(ids)
}
pub(super) fn capture(e: &Engine, detail: &str) -> R<()> {
    let epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|err| host(err.to_string()))?;
    let id = format!("{}.report", epoch.as_nanos());
    let s = format!(
        "{}\n{}",
        epoch.as_secs_f64(),
        detail.chars().take(65536).collect::<String>()
    );
    e.storage
        .write_atomic(&path(&id)?, s.as_bytes())
        .map_err(|err| host(err.to_string()))?;
    let ids = reports(e)?;
    for key in ids.iter().take(ids.len().saturating_sub(64)) {
        e.storage
            .remove(&path(key)?)
            .map_err(|err| host(err.to_string()))?;
    }
    Ok(())
}
fn decode(bytes: Vec<u8>) -> R<(f64, String)> {
    let data = String::from_utf8(bytes).map_err(|_| host("crash report encoding"))?;
    let (head, detail) = data
        .split_once('\n')
        .ok_or_else(|| host("crash report header"))?;
    let epoch = head
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.)
        .ok_or_else(|| host("invalid report time"))?;
    Ok((epoch, detail.to_owned()))
}
fn strings(vm: &mut Runtime, names: Vec<String>) -> R<Option<Value>> {
    let ty = vm.builtin("System.String");
    let items = names
        .into_iter()
        .map(|s| vm.string(&s).map(Value::Object))
        .collect::<R<Vec<_>>>()?;
    Ok(Some(Value::Object(vm.new_array(ty, items)?)))
}
// Shipped 2019.4 wrappers use the Mono string conversion at 8c3030.
// Short ASCII keys carry the original length. Other keys use the UTF-8 C
// string, and value storage always takes the C string at native 341610.
fn metadata_string(vm: &Runtime, value: &Value, carry_ascii_nul: bool) -> R<String> {
    if value.is_null() {
        return Ok(String::new());
    }
    let units = vm.string_value(value)?;
    let fast_ascii = units.len() <= 256 && units.iter().all(|&u| u < 128);
    let mut result = String::from_utf16(&units).unwrap_or_default();
    if !(carry_ascii_nul && fast_ascii) && let Some(end) = result.find('\0') {
        result.truncate(end);
    }
    Ok(result)
}

fn metadata_argument(message: &str) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed {
        type_name: "System.ArgumentException".into(),
        message: message.into(),
        stack_trace: Vec::new(),
    }
}

fn metadata_key(vm: &Runtime, value: &Value) -> R<String> {
    let key = metadata_string(vm, value, true)?;
    if key.len() > 255 {
        return Err(metadata_argument("Length of 'key' must be less than or equal to 255"));
    }
    Ok(key)
}

fn install_metadata_2019(vm: &mut Runtime, e: &Shared) {
    // Retail 33fbe0 / 341560: per-player state; never publish metadata
    // to the host's crash reporting service or persist it in guest files.
    on(vm, e, HANDLER, &["GetUserMetadata"], 1, true, |e, vm, a| {
        let key = metadata_key(vm, &a[0])?;
        let value = e.settings()?.report_metadata_2019.get(&key).cloned();
        match value {
            Some(value) => e.string(vm, &value),
            None => Ok(Some(Value::Null)),
        }
    });
    on(vm, e, HANDLER, &["SetUserMetadata"], 2, true, |e, vm, a| {
        let key = metadata_key(vm, &a[0])?;
        let mut settings = e.settings()?;
        let entries = &mut settings.report_metadata_2019;
        if entries.len() >= 64 {
            // Native checks size before finding the key, including remove.
            return Err(metadata_argument("Number of metadata entries may not exceed 64"));
        }
        if a[1].is_null() {
            entries.remove(&key);
        } else {
            let value = metadata_string(vm, &a[1], false)?;
            if value.len() > 1024 {
                return Err(metadata_argument("Length of 'value' must be less than or equal to 1024"));
            }
            entries.insert(key, value);
        }
        Ok(None)
    });
    // 1803BF400 / 1803414F0: the captured-log ring capacity. Resizing
    // clears the ring; no log lines leave the player.
    on(vm, e, HANDLER, &["get_logBufferSize"], 0, true, |e, _, _| {
        Ok(Some(Value::I32(e.settings()?.report_log_lines_2019 as i32)))
    });
    on(vm, e, HANDLER, &["set_logBufferSize"], 1, true, |e, _, a| {
        let lines = a[0].as_i32()? as u32;
        if lines > 50 {
            return Err(metadata_argument("logBufferSize must be less than or equal to 50"));
        }
        e.settings()?.report_log_lines_2019 = lines;
        Ok(None)
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.since(2019, 1) {
        install_metadata_2019(vm, e);
    }
    on(
        vm,
        e,
        HANDLER,
        &["get_enableCaptureExceptions"],
        0,
        true,
        |e, _, _| Ok(boolean(e.settings()?.capture_exceptions)),
    );
    on(
        vm,
        e,
        HANDLER,
        &["set_enableCaptureExceptions"],
        1,
        true,
        |e, _, a| {
            e.settings()?.capture_exceptions = bool_arg(&a[0])?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        "UnityEngine.Windows.CrashReporting",
        &["get_crashReportFolder"],
        0,
        true,
        |e, vm, _| e.string(vm, &format!("C:/cache/{FOLDER}")),
    );
    on(vm, e, REPORT, &["GetReports"], 0, true, |e, vm, _| {
        strings(vm, reports(e)?)
    });
    on(vm, e, REPORT, &["GetReportData"], 3, true, |e, vm, a| {
        let p = path(&text(vm, &a[0])?)?;
        let (epoch, detail) = decode(e.storage.read(&p).map_err(|err| host(err.to_string()))?)?;
        let message = Value::Object(vm.string(&detail)?);
        put(vm, &a[1], Value::F64(epoch))?;
        put(vm, &a[2], message)?;
        Ok(None)
    });
    on(vm, e, REPORT, &["GetReportData"], 2, true, |e, vm, a| {
        let p = path(&text(vm, &a[0])?)?;
        let (epoch, detail) = decode(e.storage.read(&p).map_err(|err| host(err.to_string()))?)?;
        put(vm, &a[1], Value::F64(epoch))?;
        e.string(vm, &detail)
    });
    on(vm, e, REPORT, &["RemoveReport"], 1, true, |e, vm, a| {
        let p = path(&text(vm, &a[0])?)?;
        Ok(boolean(
            e.storage.exists(&p) && e.storage.remove(&p).is_ok(),
        ))
    });
    on(
        vm,
        e,
        "UnityEngine.ScriptingRuntime",
        &["GetAllUserAssemblies"],
        0,
        true,
        |_, vm, _| {
            let names = vm
                .assemblies()
                .map(|(_, a)| a.name.as_str())
                .filter(|name| {
                    ![
                        "UnityEngine",
                        "UnityEditor",
                        "mscorlib",
                        "System",
                        "netstandard",
                        "Mono",
                        "Microsoft.CSharp",
                    ]
                    .iter()
                    .any(|base| {
                        *name == *base
                            || name
                                .strip_prefix(base)
                                .is_some_and(|tail| tail.starts_with('.'))
                    })
                })
                .map(|n| format!("{n}.dll"))
                .collect();
            strings(vm, names)
        },
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_names_and_timestamps() {
        assert!(path("../1.report").is_err());
        assert!(path("1.report").is_ok());
        assert_eq!(
            decode(b"171.25\nerr\nline".to_vec()).unwrap(),
            (171.25, "err\nline".to_string())
        );
        assert!(decode(b"NaN\nerr".to_vec()).is_err());
    }
}

#[test]
#[ignore = "requires the installed KKS 2019 CrashReportingModule"]
fn installed_kks_2019_crash_metadata() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let a = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CrashReportingModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let get = |vm: &mut Runtime, key: Option<&str>| -> anyhow::Result<Option<String>> {
        let v = key.map(|s| vm.string(s).map(Value::Object)).transpose()?.unwrap_or(Value::Null);
        let result = vm.invoke_static(a, HANDLER, "GetUserMetadata", &[v])?.unwrap();
        if result.is_null() { Ok(None) } else { Ok(Some(text(vm, &result)?)) }
    };
    let mut set = |key: Option<&str>, value: Option<&str>| -> anyhow::Result<()> {
        let mut string = |s: Option<&str>| -> R<Value> {
            Ok(s.map(|s| vm.string(s).map(Value::Object)).transpose()?.unwrap_or(Value::Null))
        };
        let args = [string(key)?, string(value)?];
        vm.invoke_static(a, HANDLER, "SetUserMetadata", &args)?;
        Ok(())
    };
    set(None, Some("default"))?;
    set(Some("foo"), Some("value"))?;
    set(Some("foo"), Some("last"))?;
    set(Some("nul\0key"), Some("prefix\0suffix"))?;
    set(Some("empty"), Some(""))?;
    set(Some("gone"), Some("present"))?;
    set(Some("gone"), None)?;
    let key = "a".repeat(255);
    let value = "Z".repeat(1024);
    set(Some(&key), Some(&value))?;
    assert!(format!("{:?}", set(Some(&"a".repeat(256)), Some("bad")).unwrap_err()).contains("255"));
    assert!(format!("{:?}", set(Some(&"米".repeat(86)), Some("bad")).unwrap_err()).contains("255"));
    assert!(format!("{:?}", set(Some(&key), Some(&"Z".repeat(1025))).unwrap_err()).contains("1024"));
    for i in 5..64 {
        set(Some(&format!("key{i}")), Some("fill"))?;
    }
    assert!(format!("{:?}", set(Some("foo"), None).unwrap_err()).contains("64"));
    assert!(format!("{:?}", set(Some("foo"), Some("bad")).unwrap_err()).contains("64"));
    assert_eq!(get(&mut vm, None)?.as_deref(), Some("default"));
    assert_eq!(get(&mut vm, Some(""))?.as_deref(), Some("default"));
    assert_eq!(get(&mut vm, Some("foo"))?.as_deref(), Some("last"));
    assert_eq!(get(&mut vm, Some("nul\0key"))?.as_deref(), Some("prefix"));
    assert_eq!(get(&mut vm, Some("nul"))?, None);
    assert_eq!(get(&mut vm, Some("empty"))?.as_deref(), Some(""));
    assert_eq!(get(&mut vm, Some("gone"))?, None);
    assert_eq!(get(&mut vm, Some(&key))?.as_deref(), Some(value.as_str()));
    let error = get(&mut vm, Some(&"a".repeat(256))).unwrap_err();
    assert!(format!("{error:?}").contains("System.ArgumentException"));
    assert!(format!("{error:?}").contains("255"));
    Ok(())
}
