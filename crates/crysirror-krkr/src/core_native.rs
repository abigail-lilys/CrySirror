// SPDX-License-Identifier: MPL-2.0
//! krkrz fd5c4baa ScriptMgnIntf.cpp, DebugIntf.cpp and SystemIntf.cpp.
use super::*;

fn global(rt: &Rt, name: &str) -> Result<ObjectHandle> {
    object_arg(&rt.global_member(name))
        .ok_or_else(|| TjsError::runtime(format!("{name} is not an object")))
}

pub(super) fn source(rt: &mut Rt, name: &str, mode: &str) -> Result<String> {
    // Preserve host detection for legacy games until they explicitly select a codec.
    let enc = rt.object_member(global(rt, "Scripts")?, "__encoding");
    let Variant::String(label) = enc else {
        return rt.read_storage_text(name, mode);
    };
    let codec = encoding_rs::Encoding::for_label(label.as_bytes())
        .ok_or_else(|| TjsError::runtime(format!("unknown script encoding {label}")))?;
    let bytes = rt.read_storage_binary(name, mode)?;
    if bytes.starts_with(&[0xfe, 0xfe]) {
        return rt.read_storage_text(name, mode);
    }
    let (text, _, errors) = codec.decode(&bytes);
    if errors {
        return Err(TjsError::runtime(format!("invalid {label} script: {name}")));
    }
    Ok(text.into_owned())
}

pub(super) fn scripts(rt: &mut Rt, h: ObjectHandle) {
    rt.register_object_native_property(
        h,
        "textEncoding",
        move |rt, _| {
            Ok(match rt.object_member(h, "__encoding") {
                Variant::Void => Variant::String("UTF-8".into()),
                v => v,
            })
        },
        move |rt, _, v| {
            rt.set_object_member(h, "__encoding", Variant::String(v.to_tjs_string()?));
            Ok(())
        },
    );
    methods(
        rt,
        h,
        &[
            ("compileStorage", |rt, _, a| {
                let name = string(&a, 0, "Scripts.compileStorage")?;
                let output = string(&a, 1, "Scripts.compileStorage")?;
                let mut text = source(rt, &name, "")?;
                if int(&a, 4, 0)? != 0 {
                    text = eval_source(&text, int(&a, 2, 0)? != 0);
                }
                let file = rt.compile_source(&name, &text)?;
                let data = file.encode(int(&a, 3, 0)? != 0)?;
                crate::binary_stream::commit(rt, &output, &data)?;
                Ok(Variant::Void)
            }),
            ("dump", |rt, _, _| {
                let count = rt.live_object_count();
                let hist = rt.heap_histogram();
                log(rt, format!("TJS heap: {count} live objects {hist:?}"))
            }),
            ("dumpStringHeap", |rt, _, _| {
                let (count, bytes) = rt.script_string_stats();
                log(
                    rt,
                    format!("TJS script pools: {count} strings ({bytes} UTF-8 bytes)"),
                )
            }),
        ],
    );
}

fn recent(rt: &Rt, n: usize) -> String {
    let lines = &rt.host().log;
    let mut s = String::new();
    for line in &lines[lines.len().saturating_sub(n)..] {
        s.push_str(line);
        s.push_str("\r\n");
    }
    s
}
fn start_file(rt: &mut Rt, clear: bool) -> Result<Variant> {
    let h = global(rt, "Debug")?;
    let loc = rt.object_member(h, "logLocation").to_tjs_string()?;
    let path = format!("{}/krkr.console.log", loc.trim_end_matches(['/', '\\']));
    let mut bytes = if !clear && storage_exists(rt, &path)? {
        rt.host()
            .storage()?
            .read_limited(&path, 4 << 20)
            .map_err(|e| TjsError::runtime(e.to_string()))?
    } else {
        vec![]
    };
    bytes.extend(recent(rt, 100).as_bytes());
    write_log(rt, h, path, bytes)?;
    Ok(Variant::Void)
}
fn write_log(rt: &mut Rt, h: ObjectHandle, path: String, mut bytes: Vec<u8>) -> Result<()> {
    if bytes.len() > 4 << 20 {
        let start = bytes.len() - (4 << 20);
        let cut = bytes[start..]
            .iter()
            .position(|b| *b == b'\n')
            .map(|i| start + i + 1)
            .unwrap_or(start);
        bytes.drain(..cut);
    }
    crate::binary_stream::commit(rt, &path, &bytes)?;
    rt.set_object_member(h, "__logPath", Variant::String(path));
    rt.set_object_member(h, "__logData", Variant::Octet(bytes));
    Ok(())
}
fn log(rt: &mut Rt, line: String) -> Result<Variant> {
    let h = global(rt, "Debug")?;
    rt.host_mut().push_log(line.clone());
    if let (Variant::String(path), Variant::Octet(mut data)) = (
        rt.object_member(h, "__logPath"),
        rt.object_member(h, "__logData"),
    ) {
        data.extend(line.as_bytes());
        data.extend(b"\r\n");
        write_log(rt, h, path, data)?;
    }
    if rt.object_member(h, "__delivering").is_truthy() {
        return Ok(Variant::Void);
    }
    let handlers = handlers(rt, h)?;
    let pending = rt.array_elements(handlers).unwrap_or_default().to_vec();
    if !pending.is_empty() {
        rt.set_object_member(h, "__delivering", Variant::Integer(1));
        for cb in pending {
            if !rt.array_elements(handlers).is_some_and(|v| v.contains(&cb)) {
                continue;
            }
            if let Err(e) = rt.call_function(cb.clone(), vec![Variant::String(line.clone())]) {
                rt.array_remove_value(handlers, &cb);
                rt.set_object_member(h, "__delivering", Variant::Integer(0));
                return Err(e);
            }
        }
        rt.set_object_member(h, "__delivering", Variant::Integer(0));
    }
    Ok(Variant::Void)
}
fn handlers(rt: &Rt, h: ObjectHandle) -> Result<ObjectHandle> {
    object_arg(&rt.object_member(h, "__handlers"))
        .ok_or_else(|| TjsError::runtime("missing Debug handler list"))
}
fn message(rt: &mut Rt, _: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    if a.is_empty() {
        return Err(TjsError::runtime("Debug.message needs a value"));
    }
    log(
        rt,
        a.iter()
            .map(Variant::to_tjs_string)
            .collect::<Result<Vec<_>>>()?
            .join(", "),
    )
}
pub(super) fn debug(rt: &mut Rt, h: ObjectHandle) {
    let array = rt.alloc_array_object(vec![]);
    rt.set_object_member(h, "__handlers", Variant::Object(array));
    rt.set_object_member(
        h,
        "logLocation",
        Variant::String("file://./savedata/".to_owned()),
    );
    rt.set_object_member(h, "logToFileOnError", Variant::Integer(1));
    rt.set_object_member(h, "clearLogFileOnError", Variant::Integer(0));
    methods(
        rt,
        h,
        &[
            ("message", message),
            ("notice", message),
            ("addLoggingHandler", |rt, _, a| {
                let cb = a
                    .first()
                    .filter(|v| object_arg(v).is_some())
                    .ok_or_else(|| TjsError::runtime("Debug.addLoggingHandler needs a closure"))?;
                let array = handlers(rt, global(rt, "Debug")?)?;
                if !rt.array_elements(array).is_some_and(|v| v.contains(cb)) {
                    rt.array_push(array, cb.clone());
                }
                Ok(Variant::Void)
            }),
            ("removeLoggingHandler", |rt, _, a| {
                let cb = a
                    .first()
                    .filter(|v| object_arg(v).is_some())
                    .ok_or_else(|| {
                        TjsError::runtime("Debug.removeLoggingHandler needs a closure")
                    })?;
                rt.array_remove_value(handlers(rt, global(rt, "Debug")?)?, cb);
                Ok(Variant::Void)
            }),
            ("getLastLog", |rt, _, a| {
                Ok(Variant::String(recent(rt, int(&a, 0, -1)? as usize)))
            }),
            ("startLogToFile", |rt, _, a| {
                start_file(rt, a.first().is_some_and(boolean))
            }),
            ("logAsError", |rt, _, _| {
                let h = global(rt, "Debug")?;
                if rt.object_member(h, "logToFileOnError").is_truthy() {
                    return start_file(rt, rt.object_member(h, "clearLogFileOnError").is_truthy());
                }
                Ok(Variant::Void)
            }),
        ],
    );
}

pub(super) fn system(rt: &mut Rt, h: ObjectHandle) {
    properties(
        rt,
        h,
        &[
            (
                "graphicCacheLimit",
                |rt, _| Ok(Variant::Integer(rt.host().graphic_cache_limit as i64)),
                |rt, _, v| {
                    let limit = usize::try_from(v.to_integer()?).unwrap_or(64 << 20);
                    rt.host_mut().graphic_cache_limit = limit;
                    if let Some(images) = &rt.host().images {
                        images.trim_image_cache(limit);
                    }
                    Ok(())
                },
            ),
            (
                "exitOnWindowClose",
                |rt, _| Ok(Variant::Integer(rt.host().exit_on_close as i64)),
                |rt, _, v| {
                    rt.host_mut().exit_on_close = boolean(&v);
                    Ok(())
                },
            ),
            (
                "exitOnNoWindowStartup",
                |rt, _| Ok(Variant::Integer(rt.host().exit_on_no_window as i64)),
                |rt, _, v| {
                    rt.host_mut().exit_on_no_window = boolean(&v);
                    Ok(())
                },
            ),
        ],
    );
    methods(
        rt,
        h,
        &[
            ("assignMessage", |rt, _, a| {
                let id = string(&a, 0, "System.assignMessage")?;
                let text = string(&a, 1, "System.assignMessage")?;
                Ok(Variant::Integer(rt.assign_message(&id, text) as i64))
            }),
            ("clearGraphicCache", |rt, _, _| {
                if let Some(images) = &rt.host().images {
                    images.trim_image_cache(0);
                }
                Ok(Variant::Void)
            }),
            ("touchImages", touch),
        ],
    );
}

fn touch(rt: &mut Rt, _: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let array = a
        .first()
        .and_then(object_arg)
        .ok_or_else(TjsError::invalid_param)?;
    let names = rt
        .array_elements(array)
        .ok_or_else(TjsError::invalid_param)?;
    let Some(images) = rt.host().images.clone() else {
        return Ok(Variant::Void);
    };
    let total = rt.host().graphic_cache_limit;
    let limit = int(&a, 1, 0)?;
    let mut left = if limit > 0 {
        total.min(limit as usize)
    } else {
        total.saturating_sub(limit.unsigned_abs() as usize)
    };
    let timeout = int(&a, 2, 0)? as u64;
    let start = web_time::Instant::now();
    for value in names {
        if matches!(value, Variant::Void)
            || left == 0
            || (timeout > 0 && start.elapsed().as_millis() >= u128::from(timeout))
        {
            break;
        }
        let name = value.to_tjs_string()?;
        let Some(path) = rt
            .host()
            .storage()?
            .resolve_with(&name, &[".tlg", ".png", ".jpg", ".jpeg", ".bmp", ".webp"])
        else {
            continue;
        };
        // This is a cache hint: enqueue a miss without blocking the VM on IO.
        if images.prepare_metadata(&path).unwrap_or(false) {
            if let Ok([w, h]) = images.size(&path) {
                left =
                    left.saturating_sub((w as usize).saturating_mul(h as usize).saturating_mul(4));
            }
        }
    }
    images.trim_image_cache(total);
    Ok(Variant::Void)
}
