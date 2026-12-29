// SPDX-License-Identifier: MPL-2.0
use super::*;

fn has_load_option(e: &Engine, vm: &Runtime) -> bool {
    let Ok(ty) = e.managed_type(vm, "UnityEngine.Networking.DownloadHandlerAssetBundle") else {
        return false;
    };
    let Ok(asm) = vm.assembly(ty.assembly) else { return false };
    asm.type_def(ty.token).is_ok_and(|def| def.methods.iter()
        .filter_map(|t| asm.method(*t).ok())
        .any(|method| method.name == "set_autoLoadAssetBundle" && method.signature.has_this))
}

pub(super) fn make(e: &Engine, h: Handler) -> R<Option<Value>> {
    let mut s = state(e)?;
    let id = s.allocate()?;
    s.handlers.insert(id, h);
    Ok(Some(Value::NativeInt(id)))
}
fn bytes(vm: &mut Runtime, data: &[u8]) -> R<Value> {
    let ty = TypeHandle::builtin(5);
    vm.heap
        .check_array_allocation_for_type(&ty, data.len(), 1, &Value::I32(0))?;
    Ok(Value::Object(vm.new_byte_array(data.to_vec())?))
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        "UnityEngine.Networking.DownloadHandlerBuffer",
        &["Create"],
        1,
        true,
        |e, _, _| make(e, Handler::default()),
    );
    const BUNDLE: &str = "UnityEngine.Networking.DownloadHandlerAssetBundle";
    // Older players lack the option and publish before request completion.
    let eager = !has_load_option(e, vm);
    on(vm, e, BUNDLE, &["Create"], 3, true, move |e, _, a| {
        make(
            e,
            Handler {
                bundle_crc: Some(a[2].as_i32()? as u32),
                auto_load: eager,
                ..Default::default()
            },
        )
    });
    for (name, transfer) in [("get_autoLoadAssetBundle", false), ("get_isDownloadComplete", true)] {
        on(vm, e, BUNDLE, &[name], 0, false, move |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            let s = state(e)?;
            let h = s.handlers.get(&id).ok_or_else(|| host("disposed asset bundle handler"))?;
            Ok(boolean(if transfer { h.downloaded_bundle } else { h.auto_load }))
        });
    }
    on(vm, e, BUNDLE, &["set_autoLoadAssetBundle"], 1, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        let auto = crate::native::math::bool_arg(&a[1])?;
        state(e)?.handlers.get_mut(&id)
            .ok_or_else(|| host("disposed asset bundle handler"))?.auto_load = auto;
        Ok(None)
    });
    on(vm, e, BUNDLE, &["get_assetBundle"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        let deferred = state(e)?.handlers.get_mut(&id)
            .ok_or_else(|| host("disposed asset bundle handler"))?.deferred.take();
        if let Some(prepared) = deferred {
            let wrapper = publish(e, vm, *prepared)?;
            state(e)?.handlers.get_mut(&id)
                .ok_or_else(|| host("disposed asset bundle handler"))?.bundle = wrapper;
        }
        let s = state(e)?;
        let h = s
            .handlers
            .get(&id)
            .ok_or_else(|| host("disposed asset bundle handler"))?;
        Ok(Some(
            h.bundle
                .as_ref()
                .map_or(Value::Null, |o| Value::Object(o.object())),
        ))
    });
    const RAW: &str = "UnityEngine.Networking.UploadHandlerRaw";
    on(vm, e, RAW, &["Create"], 2, true, |e, vm, a| {
        let payload = if a[1].is_null() {
            vec![]
        } else {
            let ObjectData::Array {
                element_type,
                elements,
                ..
            } = vm.heap.get(a[1].as_object()?)?
            else {
                return Err(host("UploadHandlerRaw requires byte[]"));
            };
            if element_type != &TypeHandle::builtin(5) || elements.len() > BODY_LIMIT as usize {
                return Err(host("unsupported upload buffer type or size"));
            }
            elements
                .iter()
                .map(|v| v.as_i32().map(|b| b as u8))
                .collect::<R<Vec<_>>>()?
        };
        make(
            e,
            Handler {
                bytes: payload.into(),
                upload: true,
                ..Default::default()
            },
        )
    });
    on(vm, e, RAW, &["Create"], 3, true, |e, vm, a| {
        let len = usize::try_from(a[2].as_i32()?).map_err(|_| host("negative upload length"))?;
        let payload = buffers::upload(e,vm,a[1].as_native_int()? as usize,len)?;
        make(e, Handler { bytes: payload.into(), upload: true, ..Default::default() })
    });
    // The bytes stay in native storage until the handler is released.
    on(vm, e, DOWNLOAD, &["InternalGetByteArray"], 2, true, |e, vm, a| {
        let id = if a[0].is_null() { 0 } else { ptr(vm, &a[0])? };
        let (data, old) = match state(e)?.handlers.get_mut(&id) {
            Some(h) => (h.bytes.clone(), h.image.take()),
            None => Default::default(),
        };
        crate::native::math::put(vm, &a[1], Value::I32(i32::try_from(data.len()).map_err(|_| host("download size"))?))?;
        if data.is_empty() {
            if let Some((_, buf))=old { buf.release(e,vm)?; }
            return Ok(Some(Value::NativeInt(0)));
        }
        let image = match old {
            Some((bytes,buf)) if Arc::ptr_eq(&bytes,&data) => buf,
            other => {
                if let Some((_,buf))=other {buf.release(e,vm)?;}
                buffers::Buffer::copy(e,vm,&data)?
            }
        };
        let at = image.address();
        if let Some(h) = state(e)?.handlers.get_mut(&id) {
            h.image = Some((data,image));
        } else {
            image.release(e,vm)?;
            return Err(host("disposed download handler"));
        }
        Ok(Some(Value::NativeInt(at as isize)))
    });
    on(vm, e, DOWNLOAD, &["GetErrorMsg"], 0, false, |e, vm, _| e.string(vm, ""));
    for ty in [UPLOAD, DOWNLOAD] {
        on(vm, e, ty, &["Release", "ReleaseFromScripting"], 0, false, |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            let image = {
                let mut s = state(e)?;
                let image = s.handlers.get_mut(&id).and_then(|h| {
                    h.released = true;
                    h.image.take()
                });
                s.prune_handlers();
                image
            };
            if let Some((_,buf)) = image {
                buf.release(e,vm)?;
            }
            Ok(None)
        });
    }
    for (ty, name, static_) in [
        (DOWNLOAD, "InternalGetByteArray", true),
        (RAW, "InternalGetData", false),
    ] {
        on(
            vm,
            e,
            ty,
            &[name],
            usize::from(static_),
            static_,
            |e, vm, a| {
                let id = ptr(vm, &a[0])?;
                let data = state(e)?
                    .handlers
                    .get(&id)
                    .ok_or_else(|| host("disposed handler"))?
                    .bytes
                    .clone();
                Ok(Some(bytes(vm, &data)?))
            },
        );
    }
    on(vm, e, DOWNLOAD, &["IsDone"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        Ok(boolean(
            state(e)?
                .handlers
                .get(&id)
                .ok_or_else(|| host("disposed handler"))?
                .done,
        ))
    });
    for ty in [RAW, UPLOAD, DOWNLOAD] {
        let getter = if ty == DOWNLOAD {
            "GetContentType"
        } else {
            "InternalGetContentType"
        };
        on(vm, e, ty, &[getter], 0, false, |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            let content = state(e)?
                .handlers
                .get(&id)
                .ok_or_else(|| host("disposed handler"))?
                .content_type
                .clone();
            match content {
                Some(s) => e.string(vm, &s),
                None => Ok(Some(Value::Null)),
            }
        });
        if ty != DOWNLOAD {
            on(
                vm,
                e,
                ty,
                &["InternalSetContentType"],
                1,
                false,
                |e, vm, a| {
                    let id = ptr(vm, &a[0])?;
                    let value = text(vm, &a[1])?;
                    state(e)?
                        .handlers
                        .get_mut(&id)
                        .ok_or_else(|| host("disposed upload handler"))?
                        .content_type = Some(value);
                    Ok(None)
                },
            );
        }
    }
}

/// Completion work of a download handler's sink: guest file output and
/// script callbacks (run outside the transport lock).
pub(super) fn finish(e: &Engine, vm: &mut Runtime, id: isize, ok: bool) -> R<()> {
    enum Work {
        File(String, bool, bool),
        Script(crysirror_dotnet::clr::ObjectRef, Option<crysirror_dotnet::clr::ObjectRef>),
    }
    let (work, body) = {
        let s = state(e)?;
        let Some(h) = s.handlers.get(&id) else { return Ok(()) };
        let w = match &h.sink {
            Sink::File { path, append, remove_on_abort } => Work::File(path.clone(), *append, *remove_on_abort),
            Sink::StreamDownload { .. } => {
                drop(s);
                return streams::finish(e, vm, id);
            }
            Sink::Script { object, buffer } => Work::Script(object.object(), buffer.as_ref().map(|b| b.object())),
            _ => return Ok(()),
        };
        (w, h.bytes.clone())
    };
    match work {
        Work::File(path, append, remove_on_abort) => {
            let (mount, rel) = crate::player_paths::scope_write(&path)?;
            let p = VfsPath::new(mount, &rel).map_err(|err| host(err.to_string()))?;
            if !ok {
                if remove_on_abort && e.storage.exists(&p) {
                    e.storage.remove(&p).map_err(|err| host(err.to_string()))?;
                }
                return Ok(());
            }
            let mut data = Vec::new();
            if append && e.storage.exists(&p) {
                let reader = e.storage.open_read(&p).map_err(|err| host(err.to_string()))?;
                data = crysirror_resource::io::read_all(reader.as_ref(), u64::from(BODY_LIMIT) * 4).map_err(crate::native::anyhow_err)?;
            }
            data.extend_from_slice(&body);
            e.storage.write_atomic(&p, &data).map_err(|err| host(err.to_string()))?;
        }
        Work::Script(obj, buffer) => {
            let _receiver = vm.root(obj)?;
            let _buffer = buffer.map(|array| vm.root(array)).transpose()?;
            // ReceiveContentLengthHeader (2019.4) / ReceiveContentLength
            // (2017.4), ReceiveData(byte[], int), CompleteContent.
            let ty = vm.runtime_type(&Value::Object(obj))?;
            if let Some(m) = e.message(vm, &ty, "ReceiveContentLengthHeader")? {
                vm.invoke(m, &[Value::Object(obj), Value::I64(body.len() as i64)])?;
            } else if let Some(m) = e.message(vm, &ty, "ReceiveContentLength")? {
                vm.invoke(m, &[Value::Object(obj), Value::I32(body.len() as i32)])?;
            }
            if ok && !body.is_empty()
                && let Some(m) = e.message(vm, &ty, "ReceiveData")?
            {
                // A preallocated array retains its identity for every callback.
                // Only the prefix described by dataLength is valid on the last chunk.
                let width = if let Some(array) = buffer {
                    let ObjectData::Array { elements, .. } = vm.heap.get(array)? else {
                        return Err(host("expected download buffer"));
                    };
                    if elements.is_empty() { return Err(host("empty download buffer")); }
                    elements.len()
                } else {
                    body.len()
                };
                for chunk in body.chunks(width) {
                    let data = if let Some(array) = buffer {
                        let ObjectData::Array { elements, .. } = vm.heap.get_mut(array)? else {
                            return Err(host("expected download buffer"));
                        };
                        if let Some(dest) = elements.bytes_mut() {
                            dest[..chunk.len()].copy_from_slice(chunk);
                        } else {
                            for (i, byte) in chunk.iter().enumerate() {
                                elements.set(i, Value::I32(i32::from(*byte)))?;
                            }
                        }
                        Value::Object(array)
                    } else {
                        bytes(vm, chunk)?
                    };
                    let accepted = vm.invoke(m.clone(), &[Value::Object(obj), data, Value::I32(chunk.len() as i32)])?;
                    if accepted == Some(Value::I32(0)) {
                        let mut store = state(e)?;
                        for r in store.requests.values_mut().filter(|r| r.download == Some(id)) {
                            r.error = WRITE_ERROR;
                        }
                        return Ok(());
                    }
                }
            }
            if let Some(m) = e.message(vm, &ty, "CompleteContent")? {
                vm.invoke(m, &[Value::Object(obj)])?;
            }
        }
    }
    Ok(())
}

fn sink_mut<T>(e: &Engine, vm: &mut Runtime, this: &Value, f: impl FnOnce(&mut Sink) -> T) -> R<T> {
    let id = ptr(vm, this)?;
    let mut s = state(e)?;
    let h = s.handlers.get_mut(&id).ok_or_else(|| host("disposed handler"))?;
    Ok(f(&mut h.sink))
}

pub(super) fn install_kinds(vm: &mut Runtime, e: &Shared) {
    const TEX: &str = "UnityEngine.Networking.DownloadHandlerTexture";
    on(vm, e, TEX, &["Create"], 2, true, |e, _, a| make(e, Handler { sink: Sink::Texture { readable: crate::native::math::bool_arg(&a[1])? }, ..Default::default() }));
    on(vm, e, TEX, &["InternalGetTextureNative"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        let (bytes, readable) = {
            let s = state(e)?;
            let h = s.handlers.get(&id).ok_or_else(|| host("disposed handler"))?;
            (h.bytes.clone(), matches!(h.sink, Sink::Texture { readable: true }))
        };
        if bytes.is_empty() {
            return Ok(Some(Value::Null));
        }
        Ok(Some(super::super::material::texture_from_image(e, vm, &bytes, readable)?))
    });

    const AUDIO: &str = "UnityEngine.Networking.DownloadHandlerAudioClip";
    on(vm, e, AUDIO, &["Create"], 3, true, |e, _, _| make(e, Handler { sink: Sink::Audio { stream: false, compressed: false }, ..Default::default() }));
    on(vm, e, AUDIO, &["get_audioClip"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        let bytes = state(e)?.handlers.get(&id).ok_or_else(|| host("disposed handler"))?.bytes.clone();
        if bytes.is_empty() {
            return Ok(Some(Value::Null));
        }
        Ok(Some(super::super::audio::clip_from_encoded(e, vm, &bytes, "")?))
    });
    for (prop, stream) in [("streamAudio", true), ("compressed", false)] {
        let get: &'static str = Box::leak(format!("get_{prop}").into_boxed_str());
        let set: &'static str = Box::leak(format!("set_{prop}").into_boxed_str());
        on(vm, e, AUDIO, &[get], 0, false, move |e, vm, a| {
            let v = sink_mut(e, vm, &a[0], |s| match s { Sink::Audio { stream: st, compressed } => if stream { *st } else { *compressed }, _ => false })?;
            Ok(boolean(v))
        });
        on(vm, e, AUDIO, &[set], 1, false, move |e, vm, a| {
            let v = crate::native::math::bool_arg(&a[1])?;
            sink_mut(e, vm, &a[0], |s| if let Sink::Audio { stream: st, compressed } = s { if stream { *st = v } else { *compressed = v } })?;
            Ok(None)
        });
    }
    on(vm, e, "UnityEngine.Networking.WebRequestWWW", &["InternalCreateAudioClipUsingDH"], 5, true, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        let bytes = state(e)?.handlers.get(&id).ok_or_else(|| host("disposed handler"))?.bytes.clone();
        if bytes.is_empty() {
            return Ok(Some(Value::Null));
        }
        let name = if a[1].is_null() { String::new() } else { text(vm, &a[1])? };
        Ok(Some(super::super::audio::clip_from_encoded(e, vm, &bytes, &name)?))
    });

    const FILE: &str = "UnityEngine.Networking.DownloadHandlerFile";
    for arity in [2, 3] {
        on(vm, e, FILE, &["Create"], arity, true, move |e, vm, a| {
            let path = text(vm, &a[1])?;
            crate::player_paths::scope_write(&path)?;
            let append = arity == 3 && crate::native::math::bool_arg(&a[2])?;
            make(e, Handler { sink: Sink::File { path, append, remove_on_abort: false }, ..Default::default() })
        });
    }
    on(vm, e, FILE, &["get_removeFileOnAbort"], 0, false, |e, vm, a| Ok(boolean(sink_mut(e, vm, &a[0], |s| matches!(s, Sink::File { remove_on_abort: true, .. }))?)));
    on(vm, e, FILE, &["set_removeFileOnAbort"], 1, false, |e, vm, a| {
        let v = crate::native::math::bool_arg(&a[1])?;
        sink_mut(e, vm, &a[0], |s| if let Sink::File { remove_on_abort, .. } = s { *remove_on_abort = v })?;
        Ok(None)
    });

    const SCRIPT: &str = "UnityEngine.Networking.DownloadHandlerScript";
    on(vm, e, SCRIPT, &["Create"], 1, true, |e, vm, a| {
        let object = vm.root(a[0].as_object()?)?;
        make(e, Handler { sink: Sink::Script { object, buffer: None }, ..Default::default() })
    });
    on(vm, e, SCRIPT, &["CreatePreallocated"], 2, true, |e, vm, a| {
        let object = vm.root(a[0].as_object()?)?;
        let buffer = match &a[1] { Value::Object(o) => Some(vm.root(*o)?), _ => None };
        make(e, Handler { sink: Sink::Script { object, buffer }, ..Default::default() })
    });
    on(vm, e, SCRIPT, &["SetPreallocatedBuffer"], 1, false, |e, vm, a| {
        let buffer = match &a[1] { Value::Object(o) => Some(vm.root(*o)?), _ => None };
        sink_mut(e, vm, &a[0], |s| if let Sink::Script { buffer: b, .. } = s { *b = buffer })?;
        Ok(None)
    });

    // A cached AssetBundle download behaves as an uncached one (the hash
    // and name key the player's cache; the CRC is still checked).
    let eager = !has_load_option(e, vm);
    on(vm, e, "UnityEngine.Networking.DownloadHandlerAssetBundle", &["CreateCached_Injected"], 5, true, move |e, _, a| make(e, Handler { auto_load: eager, bundle_crc: Some(a[4].as_i32()? as u32), ..Default::default() }));

    // MovieTexture (Ogg Theora) playback is unavailable.
    for (ty, name, arity, st) in [("UnityEngine.Networking.DownloadHandlerMovieTexture", "Create", 1, true), ("UnityEngine.Networking.DownloadHandlerMovieTexture", "get_movieTexture", 0, false), ("UnityEngine.Networking.WebRequestWWW", "InternalCreateMovieTextureUsingDH", 1, true)] {
        on(vm, e, ty, &[name], arity, st, |_, _, _| Err(host("MovieTexture playback is unavailable")));
    }

    const CERT: &str = "UnityEngine.Networking.CertificateHandler";
    on(vm, e, CERT, &["Create"], 1, true, |e, _, _| make(e, Handler { sink: Sink::Certificate, ..Default::default() }));
    on(vm, e, CERT, &["Release", "ReleaseFromScripting"], 0, false, |e, vm, a| {
        let id = ptr(vm, &a[0])?;
        let mut s = state(e)?;
        if let Some(h) = s.handlers.get_mut(&id) {
            h.released = true;
        }
        s.prune_handlers();
        Ok(None)
    });

    const FILE_UP: &str = "UnityEngine.Networking.UploadHandlerFile";
    on(vm, e, FILE_UP, &["Create"], 2, true, |e, vm, a| {
        let path = text(vm, &a[1])?;
        let (m, rel) = crate::player_paths::scope_read(&*e.storage, &path)?;
        let p = VfsPath::new(m, &rel).map_err(|err| host(err.to_string()))?;
        let reader = e.storage.open_read(&p).map_err(|err| host(err.to_string()))?;
        let data = crysirror_resource::io::read_all(reader.as_ref(), u64::from(BODY_LIMIT)).map_err(crate::native::anyhow_err)?;
        make(e, Handler { bytes: data.into(), upload: true, ..Default::default() })
    });
    // Upload progress: the body is sent whole once the request is under way.
    for ty in [UPLOAD, "UnityEngine.Networking.UploadHandlerRaw"] {
        on(vm, e, ty, &["InternalGetProgress"], 0, false, |e, vm, a| {
            let id = ptr(vm, &a[0])?;
            let s = state(e)?;
            let sent = s.requests.values().any(|r| r.upload == Some(id) && !matches!(r.phase, Phase::Configuring | Phase::Queued));
            Ok(Some(Value::F32(if sent { 1.0 } else { 0.0 })))
        });
    }
}

/// Request settings that steer the transport: redirect limit, console error
/// suppression, `Expect: 100-continue`, the certificate handler and the
/// cookie cache (requests share no cookie store, so there is nothing to
/// clear).
pub(super) fn install_request_settings(vm: &mut Runtime, e: &Shared) {
    fn with<T>(e: &Engine, vm: &mut Runtime, this: &Value, f: impl FnOnce(&mut Request) -> T) -> R<T> {
        let id = ptr(vm, this)?;
        let mut s = state(e)?;
        Ok(f(s.request_mut(id)?))
    }
    on(vm, e, REQUEST, &["GetRedirectLimit"], 0, false, |e, vm, a| Ok(Some(Value::I32(with(e, vm, &a[0], |r| r.redirect_limit)?))));
    on(vm, e, REQUEST, &["SetRedirectLimitFromScripting"], 1, false, |e, vm, a| {
        let v = a[1].as_i32()?;
        with(e, vm, &a[0], |r| r.redirect_limit = v.max(-1))?;
        Ok(None)
    });
    on(vm, e, REQUEST, &["GetSuppressErrorsToConsole"], 0, false, |e, vm, a| Ok(boolean(with(e, vm, &a[0], |r| r.suppress_errors)?)));
    on(vm, e, REQUEST, &["SetSuppressErrorsToConsole"], 1, false, |e, vm, a| {
        let v = crate::native::math::bool_arg(&a[1])?;
        with(e, vm, &a[0], |r| r.suppress_errors = v)?;
        Ok(Some(Value::I32(OK)))
    });
    on(vm, e, REQUEST, &["get_use100Continue"], 0, false, |e, vm, a| Ok(boolean(with(e, vm, &a[0], |r| r.use_100_continue)?)));
    on(vm, e, REQUEST, &["set_use100Continue"], 1, false, |e, vm, a| {
        let v = crate::native::math::bool_arg(&a[1])?;
        with(e, vm, &a[0], |r| r.use_100_continue = v)?;
        Ok(None)
    });
    on(vm, e, REQUEST, &["SetCertificateHandler"], 1, false, |e, vm, a| {
        let handle = if a[1].is_null() { None } else { Some(ptr(vm, &a[1])?) };
        with(e, vm, &a[0], |r| r.certificate = handle)?;
        Ok(Some(Value::I32(OK)))
    });
    on(vm, e, REQUEST, &["ClearCookieCache"], 2, true, |_, _, _| Ok(None));
}
