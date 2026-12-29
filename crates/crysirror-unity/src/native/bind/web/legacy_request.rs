// SPDX-License-Identifier: MPL-2.0
//! Unity 5.2–5.6. The Experimental and promoted namespaces use the same
//! instance-owned handles. Send returns AsyncOperation, and setters are
//! void rather than returning a UnityWebRequestError to the C# wrapper.
use super::*;
const BUFFER: &str = "UnityEngine.Networking.DownloadHandlerBuffer";
const SCRIPT: &str = "UnityEngine.Networking.DownloadHandlerScript";
const TEX: &str = "UnityEngine.Networking.DownloadHandlerTexture";
const RAW: &str = "UnityEngine.Networking.UploadHandlerRaw";
const AUDIO: &str = "UnityEngine.Networking.DownloadHandlerAudioClip";
const BUNDLE: &str = "UnityEngine.Networking.DownloadHandlerAssetBundle";

pub(super) fn active(e: &Engine) -> bool {
    let mut v = e.unity_version.split('.');
    matches!(
        (v.next(), v.next()),
        (Some("5"), Some("2" | "3" | "4" | "5" | "6"))
    )
}

fn writable(e: &Engine, vm: &mut Runtime, v: &Value) -> R<isize> {
    let id = ptr(vm, v)?;
    if !matches!(state(e)?.request_mut(id)?.phase, Phase::Configuring) {
        return Err(host("cannot change an already sent UnityWebRequest"));
    }
    Ok(id)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !active(e) {
        return;
    }
    // Look up the modern callback before registering overrides, notably
    // InternalSetRequestHeader, whose return type changed in place.
    for (name, target, n, check_status) in [
        ("InternalBegin", "BeginWebRequest", 0, false),
        ("InternalAbort", "Abort", 0, false),
        ("InternalGetMethod", "GetMethod", 0, false),
        ("InternalGetCustomMethod", "GetCustomMethod", 0, false),
        ("InternalGetError", "GetError", 0, false),
        ("InternalGetUrl", "GetUrl", 0, false),
        (
            "InternalGetResponseHeaderKeys",
            "GetResponseHeaderKeys",
            0,
            false,
        ),
        ("get_redirectLimit", "GetRedirectLimit", 0, false),
        (
            "set_redirectLimit",
            "SetRedirectLimitFromScripting",
            1,
            false,
        ),
        ("get_chunkedTransfer", "GetChunked", 0, false),
        ("set_chunkedTransfer", "SetChunked", 1, true),
        ("get_useHttpContinue", "get_use100Continue", 0, false),
        ("set_useHttpContinue", "set_use100Continue", 1, false),
        ("InternalSetUrl", "SetUrl", 1, true),
        ("InternalSetMethod", "SetMethod", 1, true),
        ("InternalSetCustomMethod", "SetCustomMethod", 1, true),
        (
            "InternalSetRequestHeader",
            "InternalSetRequestHeader",
            2,
            true,
        ),
    ] {
        let Some(call) = vm.named_callback(REQUEST, target, n, false) else {
            continue;
        };
        on(vm, e, REQUEST, &[name], n, false, move |e, vm, a| {
            if n != 0 {
                writable(e, vm, &a[0])?;
            }
            let result = call(vm, a)?;
            if check_status {
                if result != Some(Value::I32(OK)) {
                    return Err(host(format!("invalid request argument to {name}")));
                }
                Ok(None)
            } else {
                Ok(result)
            }
        });
    }
    for name in ["get_uploadProgress", "get_downloadProgress"] {
        on(vm, e, REQUEST, &[name], 0, false, move |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            let mut s = state(e)?;
            let r = s.request_mut(id)?;
            let value = match r.phase {
                Phase::Configuring => -1.,
                Phase::Done => 1.,
                Phase::Http(_) if name == "get_uploadProgress" && r.uploaded > 0 => 1.,
                _ => 0.,
            };
            Ok(Some(Value::F32(value)))
        });
    }
    on(vm, e, REQUEST, &["get_timeout"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        Ok(Some(Value::I32(state(e)?.request_mut(id)?.timeout / 1000)))
    });
    on(vm, e, REQUEST, &["set_timeout"], 1, false, |e, vm, a| {
        let id = writable(e, vm, &a[0])?;
        state(e)?.request_mut(id)?.timeout = a[1].as_i32()?.max(0).saturating_mul(1000);
        Ok(None)
    });
    on(vm, e, REQUEST, &["get_isError"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        Ok(boolean(state(e)?.request_mut(id)?.error != OK))
    });
    if let Some(message) = vm.named_callback(REQUEST, "GetWebErrorString", 1, true) {
        on(vm, e, REQUEST, &["get_error"], 0, false, move |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            let (code, status) = {
                let mut s = state(e)?;
                let r = s.request_mut(id)?;
                (r.error, r.status)
            };
            match code {
                OK => Ok(Some(Value::Null)),
                HTTP_ERROR => e.string(
                    vm,
                    &format!("HTTP/1.1 {status} {}", legacy_www::reason(status)),
                ),
                _ => message(vm, &[Value::I32(code)]),
            }
        });
    }
    for (slot, get, set, assign) in [
        (
            0,
            "downloadHandler",
            "set_downloadHandler",
            "SetDownloadHandler",
        ),
        (1, "uploadHandler", "set_uploadHandler", "SetUploadHandler"),
    ] {
        let Some(call) = vm.named_callback(REQUEST, assign, 1, false) else {
            continue;
        };
        on(vm, e, REQUEST, &[set], 1, false, move |e, vm, a| {
            let id = writable(e, vm, &a[0])?;
            let object = if a[1].is_null() {
                None
            } else {
                Some(vm.root(a[1].as_object()?)?)
            };
            if call(vm, a)? != Some(Value::I32(OK)) {
                return Err(host("invalid web handler"));
            }
            state(e)?.request_mut(id)?.legacy_handlers[slot] = object;
            Ok(None)
        });
        on(
            vm,
            e,
            REQUEST,
            &[&format!("get_{get}"), &assign.replace("Set", "Get")],
            0,
            false,
            move |e, vm, a| {
                let id = ptr(vm, &a[0])?;
                Ok(Some(
                    state(e)?.request_mut(id)?.legacy_handlers[slot]
                        .as_ref()
                        .map_or(Value::Null, |o| Value::Object(o.object())),
                ))
            },
        );
    }
    handles(vm, e);
    for name in [
        "INTERNAL_CALL_InternalCreateWebStream",
        "INTERNAL_CALL_InternalCreateAssetBundle",
    ] {
        let Some(create) = vm.named_callback(BUNDLE, "Create", 3, true) else {
            continue;
        };
        on(vm, e, DOWNLOAD, &[name], 4, true, move |e, vm, a| {
            let version = super::bundle_cache5::stamp(vm, &a[2])?;
            let obj = a[0].as_object()?;
            if matches!(vm.get_field(obj,"m_Ptr")?, Value::NativeInt(p) if p!=0) {
                return Err(host("web handle already initialized"));
            }
            let handle = create(vm, &[a[0].clone(), a[1].clone(), a[3].clone()])?
                .ok_or_else(|| host("missing web handle"))?;
            let id = handle.as_native_int()?;
            state(e)?
                .handlers
                .get_mut(&id)
                .ok_or_else(|| host("missing AssetBundle handler"))?
                .version = Some(version);
            vm.set_field(obj, "m_Ptr", handle)?;
            Ok(None)
        });
    }
}

fn handles(vm: &mut Runtime, e: &Shared) {
    for ty in [REQUEST, DOWNLOAD, UPLOAD] {
        let Some(release) = vm.named_callback(ty, "Release", 0, false) else {
            continue;
        };
        on(
            vm,
            e,
            ty,
            &["InternalDestroy"],
            0,
            false,
            move |_, vm, a| {
                let obj = a[0].as_object()?;
                if !matches!(vm.get_field(obj, "m_Ptr")?, Value::NativeInt(0)) {
                    release(vm, a)?;
                    vm.set_field(obj, "m_Ptr", Value::NativeInt(0))?;
                }
                Ok(None)
            },
        );
    }
    for (owner, name, kind, n) in [
        (REQUEST, "InternalCreate", REQUEST, 0),
        (UPLOAD, "InternalCreateRaw", RAW, 1),
        (DOWNLOAD, "InternalCreateString", BUFFER, 0),
        (DOWNLOAD, "InternalCreateBuffer", BUFFER, 0),
        (DOWNLOAD, "InternalCreateScript", SCRIPT, 0),
        (DOWNLOAD, "InternalCreateTexture", TEX, 1),
        (DOWNLOAD, "InternalCreateAudioClip", AUDIO, 2),
        (AUDIO, "InternalCreateAudioClip", AUDIO, 2),
        (DOWNLOAD, "InternalCreateWebStream", BUNDLE, 2),
        (DOWNLOAD, "InternalCreateAssetBundle", BUNDLE, 2),
    ] {
        let Some(create) = vm.named_callback(
            kind,
            "Create",
            if kind == REQUEST { 0 } else { n + 1 },
            true,
        ) else {
            continue;
        };
        on(vm, e, owner, &[name], n, false, move |_, vm, a| {
            let obj = a[0].as_object()?;
            if matches!(vm.get_field(obj,"m_Ptr")?, Value::NativeInt(p) if p!=0) {
                return Err(host("web handle already initialized"));
            }
            let handle = create(vm, if kind == REQUEST { &[] } else { a })?
                .ok_or_else(|| host("missing web handle"))?;
            vm.set_field(obj, "m_Ptr", handle)?;
            Ok(None)
        });
    }
    on(
        vm,
        e,
        SCRIPT,
        &["InternalSetPreallocatedBuffer"],
        1,
        false,
        |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            if !matches!(vm.heap.get(a[1].as_object()?)?,ObjectData::Array{elements,..} if !elements.is_empty())
            {
                return Err(host("empty download buffer"));
            }
            let rooted = vm.root(a[1].as_object()?)?;
            let mut s = state(e)?;
            let Some(Handler {
                sink: Sink::Script { buffer, .. },
                ..
            }) = s.handlers.get_mut(&id)
            else {
                return Err(host("expected a script download handler"));
            };
            *buffer = Some(rooted);
            Ok(None)
        },
    );
    if let Some(done) = vm.named_callback(DOWNLOAD, "IsDone", 0, false) {
        on(
            vm,
            e,
            DOWNLOAD,
            &["get_isDone"],
            0,
            false,
            move |_, vm, a| done(vm, a),
        );
    }
    if let Some(data) = vm.named_callback(DOWNLOAD, "InternalGetByteArray", 1, true) {
        for ty in [BUFFER, TEX, AUDIO] {
            let data = data.clone();
            on(
                vm,
                e,
                ty,
                &["InternalGetData"],
                0,
                false,
                move |_, vm, a| data(vm, a),
            );
        }
    }
    if !e.unity_version.starts_with("5.5.")
        && !e.unity_version.starts_with("5.6.")
        && let Some(texture) = vm.named_callback(TEX, "InternalGetTextureNative", 0, false)
    {
        on(
            vm,
            e,
            TEX,
            &["InternalGetTexture"],
            0,
            false,
            move |_, vm, a| texture(vm, a),
        );
    }
    on(vm, e, BUFFER, &["InternalGetText"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        let body = state(e)?
            .handlers
            .get(&id)
            .ok_or_else(|| host("disposed download buffer"))?
            .bytes
            .clone();
        e.string(vm, &String::from_utf8_lossy(&body))
    });
}
