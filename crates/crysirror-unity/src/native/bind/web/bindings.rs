// SPDX-License-Identifier: MPL-2.0
use super::*;

fn integer(n: i32) -> R<Option<Value>> {
    Ok(Some(Value::I32(n)))
}
fn method_code(s: &str) -> i32 {
    match s {
        "GET" => 0,
        "POST" => 1,
        "PUT" => 2,
        "HEAD" => 3,
        _ => 4,
    }
}
fn token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c))
}

fn instance(
    vm: &mut Runtime,
    e: &Shared,
    n: &str,
    arity: usize,
    f: impl Fn(&Engine, &mut Runtime, &mut Request, &[Value]) -> R<Option<Value>>
    + Send
    + Sync
    + Clone
    + 'static,
) {
    on(vm, e, REQUEST, &[n], arity, false, move |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        f(e, vm, state(e)?.request_mut(id)?, &a[1..])
    });
}
fn optional(e: &Engine, vm: &mut Runtime, v: Option<&str>) -> R<Option<Value>> {
    match v {
        Some(s) => e.string(vm, s),
        None => Ok(Some(Value::Null)),
    }
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, REQUEST, &["Create"], 0, true, |e, _, _| {
        let mut s = state(e)?;
        let id = s.allocate()?;
        s.requests.insert(id, Request::default());
        Ok(Some(Value::NativeInt(id)))
    });
    for release in [false, true] {
        on(
            vm,
            e,
            REQUEST,
            &[if release { "Release" } else { "Abort" }],
            0,
            false,
            move |e, vm, a| {
                let id = ptr(vm, &a[0])?;
                let mut s = state(e)?;
                let r = s.request_mut(id)?;
                if let Some(op) = r.operation.take() {
                    r.phase = Phase::Done;
                    r.pending_cache = None;
                    r.error = ABORTED;
                    let download = r.download;
                    if let Some(h) = download.and_then(|n| s.handlers.get_mut(&n)) {
                        h.done = true
                    }
                    s.callbacks.push(op);
                }
                if release {
                    s.requests.remove(&id);
                    s.prune_handlers()
                }
                Ok(None)
            },
        );
    }
    on(
        vm,
        e,
        REQUEST,
        &["BeginWebRequest"],
        0,
        false,
        |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            {
                let mut s = state(e)?;
                if s.requests
                    .values()
                    .filter(|r| r.operation.is_some())
                    .count()
                    >= MAX_ACTIVE
                {
                    return Err(host("too many active UnityWebRequests"));
                }
                if !matches!(s.request_mut(id)?.phase, Phase::Configuring) {
                    return Err(host("UnityWebRequest was already sent"));
                }
            }
            let (wrapper, op) = e.new_operation(
                vm,
                if legacy_request::active(e) {
                    "UnityEngine.AsyncOperation"
                } else {
                    "UnityEngine.Networking.UnityWebRequestAsyncOperation"
                },
                Operation::default(),
            )?;
            let mut s = state(e)?;
            let r = s.request_mut(id)?;
            r.operation = Some(op);
            r.phase = Phase::Queued;
            Ok(Some(Value::Object(wrapper)))
        },
    );
    for (n, get) in [
        ("GetError", 0),
        ("get_isModifiable", 1),
        ("IsExecuting", 2),
        ("get_isDone", 3),
        ("get_isNetworkError", 4),
        ("get_isHttpError", 5),
        ("GetMethod", 6),
        ("GetTimeoutMsec", 7),
    ] {
        instance(vm, e, n, 0, move |_, _, r, _| {
            integer(match get {
                0 => r.error,
                1 => i32::from(matches!(r.phase, Phase::Configuring)),
                2 => i32::from(r.operation.is_some()),
                3 => i32::from(matches!(r.phase, Phase::Done)),
                4 => i32::from(r.error != OK && r.error != HTTP_ERROR),
                5 => i32::from(r.status >= 400),
                6 => method_code(&r.method),
                _ => r.timeout,
            })
        });
    }
    // UnityWebRequest.Result: InProgress, Success, ConnectionError,
    // ProtocolError (DataProcessingError is not told apart).
    instance(vm, e, "get_result", 0, |_, _, r, _| {
        integer(match (&r.phase, r.error) {
            (Phase::Done, OK) => 1,
            (Phase::Done, HTTP_ERROR) => 3,
            (Phase::Done, _) => 2,
            _ => 0,
        })
    });
    for (n, which) in [
        ("get_uploadedBytes", 0),
        ("get_downloadedBytes", 1),
        ("get_responseCode", 2),
    ] {
        instance(vm, e, n, 0, move |_, _, r, _| {
            Ok(Some(Value::I64(match which {
                0 => r.uploaded as i64,
                1 => r.downloaded as i64,
                _ => r.status,
            })))
        });
    }
    for n in ["GetUploadProgress", "GetDownloadProgress"] {
        instance(vm, e, n, 0, |_, _, r, _| {
            Ok(Some(Value::F32(if matches!(r.phase, Phase::Done) {
                1.0
            } else {
                0.0
            })))
        });
    }
    instance(vm, e, "GetCustomMethod", 0, |e, vm, r, _| {
        e.string(vm, &r.method)
    });
    instance(vm, e, "GetUrl", 0, |e, vm, r, _| e.string(vm, &r.url));
    instance(vm, e, "SetUrl", 1, |_, vm, r, a| {
        let url = text(vm, &a[0])?;
        if Url::parse(&url).is_err() {
            return integer(BAD_URL);
        }
        r.url = url;
        integer(OK)
    });
    if let Ok(ty) = e.managed_type(vm, REQUEST) {
        // Linux 6000.7, 0x20a6950 / 0x20a6980. The native setter has its
        // own state check, in addition to the public setter's exception.
        if vm.find_method(ty.assembly, REQUEST, "GetHttpForcedVersion_Injected", 1).is_ok() {
            instance(vm, e, "GetHttpForcedVersion", 0, |_, _, r, _| integer(r.forced_version));
            instance(vm, e, "SetHttpForcedVersion", 1, |_, _, r, a| {
                if !matches!(r.phase, Phase::Configuring) {
                    return integer(31);
                }
                r.forced_version = a[0].as_i32()?;
                integer(OK)
            });
        }
        // 0x20a4f00 / 0x20a4f30: independent byte, writable after send.
        if vm.find_method(ty.assembly, REQUEST, "get_profilerSource_Injected", 1).is_ok() {
            instance(vm, e, "get_profilerSource", 0, |_, _, r, _| integer(r.profiler_source.into()));
            instance(vm, e, "set_profilerSource", 1, |_, _, r, a| {
                r.profiler_source = a[0].as_i32()? as u8;
                Ok(None)
            });
        }
    }
    instance(vm, e, "SetMethod", 1, |_, _, r, a| {
        r.method = match a[0].as_i32()? {
            0 => "GET",
            1 => "POST",
            2 => "PUT",
            3 => "HEAD",
            _ => return integer(BAD_PROTOCOL),
        }
        .into();
        integer(OK)
    });
    instance(vm, e, "SetCustomMethod", 1, |_, vm, r, a| {
        let m = text(vm, &a[0])?;
        if !token(&m) {
            return integer(BAD_PROTOCOL);
        }
        r.method = m;
        integer(OK)
    });
    instance(vm, e, "SetChunked", 1, |_, _, r, a| {
        r.chunked = a[0].as_i32()? != 0;
        integer(OK)
    });
    instance(vm, e, "GetChunked", 0, |_, _, r, _| Ok(Some(Value::I32(i32::from(r.chunked)))));
    instance(vm, e, "SetTimeoutMsec", 1, |_, _, r, a| {
        r.timeout = a[0].as_i32()?.max(0);
        integer(OK)
    });
    instance(vm, e, "InternalSetRequestHeader", 2, |_, vm, r, a| {
        let key = text(vm, &a[0])?;
        let value = text(vm, &a[1])?;
        if !token(&key) || value.bytes().any(|c| c == 127 || (c < 32 && c != 9)) {
            return integer(BAD_URL);
        }
        if let Some((_, v)) = r
            .headers
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&key))
        {
            *v = value
        } else {
            r.headers.push((key, value))
        }
        integer(OK)
    });
    for (n, response) in [("GetRequestHeader", false), ("GetResponseHeader", true)] {
        instance(vm, e, n, 1, move |e, vm, r, a| {
            let name = text(vm, &a[0])?;
            optional(
                e,
                vm,
                header(
                    if response {
                        &r.response_headers
                    } else {
                        &r.headers
                    },
                    &name,
                ),
            )
        });
    }
    instance(vm, e, "GetResponseHeaderKeys", 0, |_, vm, r, _| {
        if r.response_headers.is_empty() {
            return Ok(Some(Value::Null));
        }
        let mut values = Vec::new();
        for (k, _) in &r.response_headers {
            values.push(Value::Object(vm.string(k)?));
        }
        Ok(Some(Value::Object(
            vm.new_array(TypeHandle::builtin(14), values)?,
        )))
    });
    for (n, upload) in [("SetUploadHandler", true), ("SetDownloadHandler", false)] {
        on(vm, e, REQUEST, &[n], 1, false, move |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            let handle = if a[1].is_null() {
                None
            } else {
                Some(ptr(vm, &a[1])?)
            };
            let mut s = state(e)?;
            if let Some(handle) = handle
                && !s
                    .handlers
                    .get(&handle)
                    .is_some_and(|h| h.upload == upload && !h.released)
            {
                return integer(1);
            }
            let r = s.request_mut(id)?;
            if upload {
                r.upload = handle
            } else {
                r.download = handle
            }
            s.prune_handlers();
            integer(OK)
        });
    }
    on(
        vm,
        e,
        REQUEST,
        &["GetHTTPStatusString"],
        1,
        true,
        |e, vm, a| {
            let reason = u16::try_from(a[0].as_i64()?)
                .ok()
                .and_then(|code| http::StatusCode::from_u16(code).ok())
                .and_then(|code| code.canonical_reason())
                .unwrap_or("");
            e.string(vm, reason)
        },
    );
    on(
        vm,
        e,
        REQUEST,
        &["GetWebErrorString"],
        1,
        true,
        |e, vm, a| {
            e.string(
                vm,
                match a[0].as_i32()? {
                    OK => "No error",
                    BAD_PROTOCOL => "Unsupported protocol",
                    BAD_URL => "Malformed URL",
                    DENIED => "Access denied",
                    HTTP_ERROR => "HTTP error",
                    WRITE_ERROR => "Write error",
                    READ_ERROR => "Failed to read data",
                    ABORTED => "Request aborted",
                    CANNOT_CONNECT => "Cannot connect to destination host",
                    _ => "Unknown error",
                },
            )
        },
    );
}
impl Requests {
    pub(super) fn prune_handlers(&mut self) {
        self.handlers.retain(|id, h| {
            !h.released
                || self
                    .requests
                    .values()
                    .any(|r| r.download == Some(*id) || r.upload == Some(*id))
        });
    }
}
