// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, math::deref, session};
use Value::{I32 as N, I64 as L, NativeInt as P};
use crysirror_core::state::ClientId;
use crysirror_dotnet::clr::value::ManagedByRef;

struct Reply;
impl HttpRequestJob for Reply {
    fn client(&self) -> ClientId {
        ClientId(1)
    }
    fn poll(&mut self) -> crysirror_core::Result<HttpRequestState> {
        Ok(HttpRequestState::Ready(HttpResponse {
            status: 404,
            headers: vec![("content-length".into(), "65537".into())],
            body: vec![42; 65537],
        }))
    }
}

#[test]
#[ignore = "original Linux Mono UnityCurlModule"]
fn original_curl_transaction() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.UnityCurlModule.dll"))?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [64, 64],
        Some(24),
    );
    bind::install(&mut vm, &e);
    // Select the int32 internal call, not the managed BufferOwnership wrapper.
    let owner = vm.find_type(asm, TY)?;
    let module = vm.assembly(asm)?;
    let send = *module
        .type_def(owner.token)?
        .methods
        .iter()
        .find(|t| {
            module.method(**t).is_ok_and(|m| {
                m.name == "SendMoreBody"
                    && matches!(
                        m.signature.params.last(),
                        Some(crysirror_dotnet::clr::metadata::TypeSig::I4)
                    )
            })
        })
        .ok_or_else(|| host("missing UnityCurl SendMoreBody(int)"))?;
    let call = |vm: &mut Runtime, name: &str, a: &[Value]| -> R<Value> {
        let m = if name == "SendMoreBody" {
            crysirror_dotnet::clr::MethodHandle::new(asm, send)
        } else {
            vm.find_method(asm, TY, name, a.len())?
        };
        Ok(vm.invoke(m, a)?.unwrap_or(Value::Null))
    };
    let pool = TaskPool::new("curl", 1, 1)?;
    let byref = |vm: &mut Runtime, name: &str, init| -> R<Value> {
        let t = vm.builtin(name);
        let array = vm.new_array(t, vec![init])?;
        Ok(Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }))
    };
    let buf = |vm: &mut Runtime, s: &[u8]| -> R<Value> {
        Ok(P(collections::persistent_bytes(&e, vm, s)? as isize))
    };
    let arg = byref(&mut vm, "System.UInt32", N(0))?;
    let downloaded = byref(&mut vm, "System.UInt64", L(0))?;
    let expected = byref(&mut vm, "System.UInt64", L(0))?;
    let method = buf(&mut vm, b"POST\0")?;
    let url = buf(&mut vm, b"https://unit.invalid/test\0")?;
    let header = buf(&mut vm, b"X-Test: value\0")?;
    let multi = call(&mut vm, "CreateMultiHandle", &[])?;
    let mut submitted = 0;
    let mut begin = |q: HttpRequest| -> crysirror_core::Result<Box<dyn HttpRequestJob>> {
        submitted += 1;
        assert!(matches!(q.method, HttpMethod::Post));
        assert_eq!(q.url, "https://unit.invalid/test");
        assert_eq!(header_value(&q.headers, "X-Test"), Some("value"));
        assert_eq!(q.body, b"abcdef");
        Ok(Box::new(Reply))
    };
    fn header_value<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
        super::header(h, name)
    }
    for mode in 0..3 {
        let r = call(
            &mut vm,
            "CreateEasyHandle",
            &[method.clone(), url.clone(), arg.clone()],
        )?;
        assert_eq!(deref(&vm, &arg)?.as_i32()?, 47);
        let h = call(&mut vm, "AppendHeader", &[P(0), header.clone()])?;
        call(
            &mut vm,
            "SetupEasyHandle",
            &[r.clone(), N(47), h.clone(), L(6), N(15)],
        )?;
        call(&mut vm, "QueueRequest", &[multi.clone(), r.clone()])?;
        let get = |vm: &mut Runtime, name: &str| call(vm, name, std::slice::from_ref(&r));
        bind::web::poll(&e, &mut vm, &mut begin, &pool)?;
        assert_eq!(get(&mut vm, "GetRequestStatus")?.as_i32()?, 2);
        if mode == 1 {
            get(&mut vm, "AbortRequest")?;
            assert_eq!(get(&mut vm, "GetRequestStatus")?.as_i32()?, 2);
            bind::web::poll(&e, &mut vm, &mut begin, &pool)?;
            assert_eq!(get(&mut vm, "GetRequestStatus")?.as_i32()?, 6);
            assert_eq!(get(&mut vm, "GetRequestErrorCode")?.as_i32()?, 12);
        } else {
            for (ownership, data) in [b"ab", b"cd", b"YY"].into_iter().enumerate() {
                let part = buf(&mut vm, data)?;
                let addr = part.as_native_int()? as usize;
                call(
                    &mut vm,
                    "SendMoreBody",
                    &[r.clone(), part, N(2), N(ownership as i32)],
                )?;
                match ownership {
                    0 => vm.write_native(addr, b"XX")?,
                    1 => assert!(vm.read_native(addr, 2).is_err()),
                    _ if mode == 2 => collections::release_bytes(&e, &mut vm, addr)?,
                    _ => vm.write_native(addr, b"ef")?,
                }
            }
            for _ in 0..2 {
                bind::web::poll(&e, &mut vm, &mut begin, &pool)?;
            }
            if mode == 2 {
                assert_eq!(get(&mut vm, "GetRequestStatus")?.as_i32()?, 6);
                assert_eq!(get(&mut vm, "GetRequestErrorCode")?.as_i32()?, 10);
            } else {
                assert_eq!(get(&mut vm, "GetRequestStatus")?.as_i32()?, 5);
                assert_eq!(get(&mut vm, "GetRequestStatusCode")?.as_i32()?, 404);
                assert_eq!(get(&mut vm, "GetRequestErrorCode")?.as_i32()?, 0);
                call(
                    &mut vm,
                    "GetDownloadSize",
                    &[r.clone(), downloaded.clone(), expected.clone()],
                )?;
                for v in [&downloaded, &expected] {
                    assert_eq!(deref(&vm, v)?.as_i64()?, 65537);
                }
                let line = call(
                    &mut vm,
                    "GetResponseHeader",
                    &[r.clone(), N(1), arg.clone()],
                )?
                .as_native_int()? as usize;
                let n = deref(&vm, &arg)?.as_i32()? as usize;
                assert_eq!(vm.read_native(line, n + 1)?, b"content-length: 65537\r\n\0");
                assert_eq!(
                    call(
                        &mut vm,
                        "GetResponseHeader",
                        &[r.clone(), N(10), arg.clone()]
                    )?
                    .as_native_int()?,
                    0
                );
                assert_eq!(deref(&vm, &arg)?.as_i32()?, 0);
                for size in [65536, 1, 0] {
                    let chunk = call(&mut vm, "GetMoreBody", &[r.clone(), arg.clone()])?
                        .as_native_int()? as usize;
                    assert_eq!(deref(&vm, &arg)?.as_i32()? as usize, size);
                    if size == 0 {
                        assert_eq!(chunk, 0)
                    } else {
                        assert_eq!(vm.read_native(chunk, size)?, vec![42; size]);
                        collections::release_bytes(&e, &mut vm, chunk)?;
                    }
                }
                get(&mut vm, "DestroyEasyHandle")?;
                assert!(vm.read_native(line, 1).is_err());
            }
        }
        if mode != 0 {
            get(&mut vm, "DestroyEasyHandle")?;
        }
        call(&mut vm, "FreeHeaderList", &[h])?;
        assert!(get(&mut vm, "GetRequestStatus").is_err());
    }
    assert_eq!(submitted, 1);
    call(&mut vm, "DestroyMultiHandle", &[multi])?;
    Ok(())
}

/// Run the Linux player's read/abort ICalls on a controlled request. This
/// probes the request ABI without opening a socket or loading a game.
#[cfg(feature = "il2cpp-guest")]
#[test]
#[ignore = "UNITY_TEXT_LINUX requires Unity 6000.7.0f1 Linux release"]
fn linux_player_curl_reference() -> Result<(), Box<dyn std::error::Error>> {
    let (mut m, base) = crate::native::bind::textcore_guest::player_image()?;
    // Check the RIP-relative registration target before executing this build.
    for (registration, offset) in [
        (0x1835084u64, 0x1834ed0u64),
        (0x18352be, 0x18349f0),
        (0x183535e, 0x1834940),
        (0x18353ae, 0x1834970),
        (0x183544e, 0x1834a30),
    ] {
        let after = base + registration + 14;
        assert_eq!(
            after.wrapping_add_signed(m.r32(after - 4)? as i32 as i64),
            base + offset
        );
    }
    m.start()?;
    let request = m.alloc(0x600)?;
    m.write(request, &[0; 0x600])?;
    let out = request + 0x300;
    let line = request + 0x400;
    m.w32(request + 4, 2)?;
    m.w32(request + 8, 10)?;
    m.w64(request + 0x20, 0x100000005)?;
    m.w64(request + 0x18, 0x200000009)?;
    m.w64(request + 0x120, line)?;
    m.w64(request + 0x130, 1)?;
    m.write(line, b"x: y\r\n\0")?;
    m.write(line + 31, &[31 - 6])?;
    let call = |m: &mut crysirror_guest_x64::Machine, offset: u64, b, c| {
        m.set(7, request);
        m.set(6, b);
        m.set(2, c);
        m.call(base + offset, &[])
    };
    assert_eq!(call(&mut m, 0x1834970, 0, 0)?, 2);
    assert_eq!(call(&mut m, 0x1834940, 0, 0)?, 10);
    call(&mut m, 0x18349f0, out, out + 8)?;
    assert_eq!(m.r64(out)?, 0x100000005);
    assert_eq!(m.r64(out + 8)?, 0x200000009);
    assert_eq!(call(&mut m, 0x1834a30, 0, out)?, line);
    assert_eq!(m.r32(out)?, 6);
    assert_eq!(call(&mut m, 0x1834a30, 1, out)?, 0);
    assert_eq!(m.r32(out)?, 0);
    call(&mut m, 0x1834ed0, 0, 0)?;
    assert_eq!(m.r32(request + 12)?, 1);
    assert_eq!(call(&mut m, 0x1834970, 0, 0)?, 2);
    Ok(())
}
