// SPDX-License-Identifier: MPL-2.0
//! Unity 6000.5+ stream handlers. The game's Span<byte> is borrowed for
//! one call only. Transport remains the scoped, whole-body host HTTP job.
use super::super::{extras::get_field, managed_utf16};
use super::*;
use crysirror_dotnet::clr::metadata::TypeSig;

const UP: &str = "UnityEngine.Networking.UploadHandlerStream";
const DOWN: &str = "UnityEngine.Networking.DownloadHandlerStream";

fn handler(s: &mut Requests, id: isize, upload: bool) -> R<&mut Handler> {
    s.handlers
        .get_mut(&id)
        .filter(|h| h.upload == upload && !h.released)
        .ok_or_else(|| host("invalid stream handler"))
}

pub(super) fn finish(e: &Engine, vm: &mut Runtime, id: isize) -> R<()> {
    let receiver = {
        let mut s = state(e)?;
        let headers = s
            .requests
            .values()
            .any(|r| r.download == Some(id) && r.status != 0);
        let Some(h) = s.handlers.get_mut(&id) else {
            return Ok(());
        };
        let Sink::StreamDownload { receiver, .. } = &mut h.sink else {
            return Ok(());
        };
        let receiver = receiver.take();
        if h.released || !headers {
            return Ok(());
        }
        receiver
    };
    // CompleteHeaders invokes managed listeners. They can synchronously
    // drain the body or dispose the request, so do not hold the web lock.
    if let Some(root) = receiver {
        let ty = e.managed_type(vm, DOWN)?;
        let m = vm.find_method(ty.assembly, DOWN, "CompleteHeaders", 0)?;
        vm.invoke(m, &[Value::Object(root.object())])?;
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    for (owner, upload, name) in [
        (UP, true, "PushData_Injected"),
        (DOWN, false, "PopData_Injected"),
    ] {
        let Ok(ty) = e.managed_type(vm, owner) else {
            continue;
        };
        let Ok(m) = vm.find_method(ty.assembly, owner, name, 2) else {
            continue;
        };
        let Ok(method) = vm.assembly(ty.assembly).and_then(|a| a.method(m.token)) else {
            continue;
        };
        let Some(sig) = method.signature.params.get(1).cloned() else {
            continue;
        };
        let ret = if upload { TypeSig::Void } else { TypeSig::I4 };
        if !super::super::matches_static_icall(method, &[TypeSig::I, sig.clone()], &ret) {
            continue;
        }
        let Some((_, span)) = managed_utf16::parameter(vm, ty.assembly, &sig) else {
            continue;
        };
        on(vm, e, owner, &["Create"], 1, true, move |e, vm, a| {
            let sink = if upload {
                Sink::StreamUpload {
                    pending: Vec::new(),
                    closed: false,
                }
            } else {
                Sink::StreamDownload {
                    receiver: Some(vm.root(a[0].as_object()?)?),
                    offset: 0,
                    closed: false,
                }
            };
            handlers::make(
                e,
                Handler {
                    sink,
                    upload,
                    ..Default::default()
                },
            )
        });
        let weak = Arc::downgrade(e);
        vm.bind_named(owner, "Close_Injected", 1, true, move |_, a| {
            let e = weak.upgrade().ok_or_else(|| host("web domain released"))?;
            let mut s = state(&e)?;
            match &mut handler(&mut s, a[0].as_native_int()?, upload)?.sink {
                // 6000.7 x64 0x20a7820, 0x20a3bf0: signal end of stream.
                // Queued bytes remain available to the consumer.
                Sink::StreamUpload { closed, .. } | Sink::StreamDownload { closed, .. } => {
                    *closed = true
                }
                _ => return Err(host("not a stream handler")),
            }
            Ok(None)
        });
        if upload {
            let weak = Arc::downgrade(e);
            vm.bind_named(UP, "Reset_Injected", 1, true, move |_, a| {
                let e = weak.upgrade().ok_or_else(|| host("web domain released"))?;
                let mut s = state(&e)?;
                let id = a[0].as_native_int()?;
                if !matches!(handler(&mut s, id, true)?.sink, Sink::StreamUpload { .. }) {
                    return Err(host("not an upload stream"));
                }
                // Vtable +40 -> 0x20a19b0 clears the count incremented at
                // 0x20a1c5b. Neither the queue nor its close flag is reset.
                for r in s.requests.values_mut().filter(|r| r.upload == Some(id)) {
                    r.uploaded = 0;
                }
                Ok(None)
            });
        }
        let weak = Arc::downgrade(e);
        vm.bind_named(owner, name, 2, true, move |vm, a| {
            let e = weak.upgrade().ok_or_else(|| host("web domain released"))?;
            let arg = managed_utf16::typed_referenced_value(vm, &a[1], &span)?;
            let address = get_field(vm, &arg, "begin")?.as_native_int()? as usize;
            let length = usize::try_from(get_field(vm, &arg, "length")?.as_i32()?)
                .map_err(|_| host("negative stream span length"))?;
            let mut s = state(&e)?;
            let h = handler(&mut s, a[0].as_native_int()?, upload)?;
            match &mut h.sink {
                Sink::StreamUpload { pending, closed } => {
                    // 0x20a7b24 checks close before copying.
                    if *closed || length == 0 {
                        return Ok(None);
                    }
                    if length > BODY_LIMIT as usize - pending.len() {
                        return Err(host("stream upload exceeds request budget"));
                    }
                    vm.check_owned_guest_range(address, length)?;
                    let bytes = vm.read_native(address, length)?;
                    pending
                        .try_reserve(length)
                        .map_err(|_| host("upload stream allocation"))?;
                    pending.extend_from_slice(&bytes);
                    Ok(None)
                }
                Sink::StreamDownload { offset, .. } => {
                    let count = h.bytes.len().saturating_sub(*offset).min(length);
                    if count > 0 {
                        vm.check_owned_guest_range(address, count)?;
                        vm.write_native(address, &h.bytes[*offset..*offset + count])?;
                        *offset += count;
                        if *offset == h.bytes.len() {
                            h.bytes = Arc::default();
                            *offset = 0;
                        }
                    }
                    Ok(Some(Value::I32(count as i32)))
                }
                _ => Err(host("not a stream handler")),
            }
        });
    }
}

#[test]
#[ignore = "requires original Linux Mono UnityWebRequestModule 6000.5-7"]
fn original_stream_transport() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use Value::{I32 as N, Object as O};
    use crysirror_core::state::ClientId;
    struct Reply;
    impl HttpRequestJob for Reply {
        fn client(&self) -> ClientId {
            ClientId(1)
        }
        fn poll(&mut self) -> crysirror_core::Result<HttpRequestState> {
            Ok(HttpRequestState::Ready(HttpResponse {
                status: 200,
                headers: vec![("content-length".into(), "5".into())],
                body: b"reply".to_vec(),
            }))
        }
    }
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.exists() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let asm = vm.load_assembly(&std::fs::read(
        dir.join("UnityEngine.UnityWebRequestModule.dll"),
    )?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [64, 64],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let call = |vm: &mut Runtime, owner: &str, name: &str, args: &[Value]| -> R<Value> {
        let m = vm.find_method(asm, owner, name, args.len() - 1)?;
        Ok(vm.invoke(m, args)?.unwrap_or(Value::Null))
    };
    let alloc = |vm: &mut Runtime, owner: &str| -> R<_> {
        let ty = vm.find_type(asm, owner)?;
        let obj = vm.new_object(&ty)?;
        let root = vm.root(obj)?;
        call(vm, owner, ".ctor", &[O(obj)])?;
        Ok((O(obj), root))
    };
    let (req, _r) = alloc(&mut vm, REQUEST)?;
    let (up, _u) = alloc(&mut vm, UP)?;
    let (down, _d) = alloc(&mut vm, DOWN)?;
    let url = O(vm.string("https://test.invalid/post")?);
    for (name, arg) in [("SetUrl", url), ("SetMethod", N(1))] {
        assert_eq!(
            call(&mut vm, REQUEST, name, &[req.clone(), arg])?,
            N(0),
            "{name}"
        );
    }
    // Public properties also retain the handlers for DisposeHandlers.
    for (name, value) in [
        ("set_uploadHandler", up.clone()),
        ("set_downloadHandler", down.clone()),
    ] {
        call(&mut vm, REQUEST, name, &[req.clone(), value])?;
    }
    let write = |vm: &mut Runtime, bytes: &[u8]| -> R<()> {
        let array = O(vm.new_byte_array(bytes.to_vec())?);
        let span = vm.array_byte_span(&array, bytes.len() as i32, 1)?;
        call(vm, UP, "WriteData", &[up.clone(), span])?;
        Ok(())
    };
    write(&mut vm, b"ab")?;
    call(&mut vm, UP, "Reset", std::slice::from_ref(&up))?;
    let op = call(
        &mut vm,
        REQUEST,
        "SendWebRequest",
        std::slice::from_ref(&req),
    )?;
    let _op = vm.root(op.as_object()?)?;
    let pool = TaskPool::new("stream", 1, 1)?;
    poll(
        &e,
        &mut vm,
        &mut |_| panic!("submitted before Close"),
        &pool,
    )?;
    write(&mut vm, b"cdef")?;
    call(&mut vm, UP, "Close", std::slice::from_ref(&up))?;
    write(&mut vm, b"ignored")?;
    poll(
        &e,
        &mut vm,
        &mut |q| {
            assert_eq!(q.body, b"abcdef");
            assert_eq!(q.url, "https://test.invalid/post");
            assert!(matches!(q.method, HttpMethod::Post));
            Ok(Box::new(Reply))
        },
        &pool,
    )?;
    assert_eq!(
        call(
            &mut vm,
            REQUEST,
            "get_uploadedBytes",
            std::slice::from_ref(&req)
        )?,
        Value::I64(6)
    );
    poll(&e, &mut vm, &mut |_| panic!("submitted twice"), &pool)?;
    assert_eq!(vm.get_field(down.as_object()?, "m_headersComplete")?, N(1));
    assert_eq!(
        call(&mut vm, REQUEST, "get_isDone", std::slice::from_ref(&req))?,
        N(1)
    );
    assert_eq!(
        call(
            &mut vm,
            REQUEST,
            "get_downloadedBytes",
            std::slice::from_ref(&req)
        )?,
        Value::I64(5)
    );
    call(&mut vm, DOWN, "Close", std::slice::from_ref(&down))?;
    for (count, expected) in [(3, b"rep"), (2, b"ly!"), (0, b"!!!")] {
        let array = O(vm.new_byte_array(b"!!!".to_vec())?);
        let span = vm.array_byte_span(&array, 3, 1)?;
        let n = call(&mut vm, DOWN, "ReadData", &[down.clone(), span.clone()])?;
        assert_eq!(n, N(count));
        assert_eq!(vm.span_image(&span)?, expected);
    }
    call(&mut vm, UP, "Reset", std::slice::from_ref(&up))?;
    assert_eq!(
        call(
            &mut vm,
            REQUEST,
            "get_uploadedBytes",
            std::slice::from_ref(&req)
        )?,
        Value::I64(0)
    );
    call(&mut vm, REQUEST, "Dispose", std::slice::from_ref(&req))?;
    assert!(state(&e)?.handlers.is_empty());
    Ok(())
}

#[test]
#[ignore = "original UnityWebRequestModule, Linux x64 6000.3-7"]
fn original_request_protocol() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use Value::{I32 as N, Object as O};
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "mscorlib",
        "netstandard",
        "Unity.Scripting",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
    ] {
        let file = dir.join(format!("{name}.dll"));
        if file.exists() {
            vm.load_assembly(&std::fs::read(file)?)?;
        }
    }
    let asm = vm.load_assembly(&std::fs::read(
        dir.join("UnityEngine.UnityWebRequestModule.dll"),
    )?)?;
    let e = session::empty_engine_for_target(&version, [64, 64], Some(24));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, REQUEST)?;
    let obj = vm.new_object(&ty)?;
    let _r = vm.root(obj)?;
    let call = |vm: &mut Runtime, name: &str, extra: Option<Value>| -> R<Value> {
        let m = vm.find_method(asm, REQUEST, name, usize::from(extra.is_some()))?;
        let mut args = vec![O(obj)];
        args.extend(extra);
        Ok(vm.invoke(m, &args)?.unwrap_or(Value::Null))
    };
    call(&mut vm, ".ctor", None)?;
    assert_eq!(call(&mut vm, "get_httpForcedVersion", None)?, N(0));
    for n in [1, 2, 3, 0, 2] {
        call(&mut vm, "set_httpForcedVersion", Some(N(n)))?;
        assert_eq!(call(&mut vm, "get_httpForcedVersion", None)?, N(n));
    }
    let url = O(vm.string("https://test.invalid/protocol")?);
    assert_eq!(call(&mut vm, "SetUrl", Some(url))?, N(0));
    let op = call(&mut vm, "SendWebRequest", None)?;
    let _op = vm.root(op.as_object()?)?;
    assert_eq!(call(&mut vm, "SetHttpForcedVersion", Some(N(1)))?, N(31));
    assert!(call(&mut vm, "set_httpForcedVersion", Some(N(0))).is_err());
    assert_eq!(call(&mut vm, "get_httpForcedVersion", None)?, N(2));
    if version.starts_with("6000.7.") {
        assert_eq!(call(&mut vm, "get_profilerSource", None)?, N(0));
        call(&mut vm, "set_profilerSource", Some(N(255)))?;
        assert_eq!(call(&mut vm, "get_profilerSource", None)?, N(255));
    }
    call(&mut vm, "Dispose", None)?;
    Ok(())
}

#[test]
#[cfg(feature = "il2cpp-guest")]
#[ignore = "original 6000.7 Linux x64 player"]
fn linux_player_protocol_reference() -> Result<(), Box<dyn std::error::Error>> {
    let (mut m, base) = crate::native::bind::textcore_guest::player_image()?;
    m.start()?;
    let request = m.alloc(0x190)?;
    m.write(request, &[0; 0x190])?;
    let call = |m: &mut crysirror_guest_x64::Machine, rva: u64, arg: u64| {
        m.set(7, request);
        m.set(6, arg);
        m.call(base + rva, &[])
    };
    m.w32(request + 0xe4, 1)?;
    for n in [1, 2, 3, 0, 2] {
        assert_eq!(call(&mut m, 0x20a6980, n)?, 0);
        assert_eq!(call(&mut m, 0x20a6950, 0)?, n);
    }
    m.w32(request + 0xe4, 2)?;
    assert_eq!(call(&mut m, 0x20a6980, 1)?, 31);
    assert_eq!(call(&mut m, 0x20a6950, 0)?, 2);
    call(&mut m, 0x20a4f30, 255)?;
    assert_eq!(call(&mut m, 0x20a4f00, 0)?, 255);
    Ok(())
}
