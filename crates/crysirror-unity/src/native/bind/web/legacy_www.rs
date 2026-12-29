// SPDX-License-Identifier: MPL-2.0
//! `UnityEngine.WWW` while it was a native object (1.2–5.6; later releases
//! wrap UnityWebRequest in managed code). A request starts when constructed
//! and shares UnityWebRequest's transport, body limits and decoders. The
//! 5.2–5.6 cache is shared with UnityWebRequest.
use super::*;
use crate::native::bind::{assets, audio, generated_wrappers::release, material, native_entry};
use crysirror_dotnet::clr::Error;

const WWW: &str = "UnityEngine.WWW";
/// The wrapper's pointer field: 1.2 kept its download state in several.
const POINTERS: [&str; 3] = ["m_Ptr", "wwwWrapper", "buffer"];

fn pointer(vm: &mut Runtime, this: &Value) -> R<(&'static str, isize)> {
    let object = this.as_object()?;
    for field in POINTERS {
        if let Ok(Value::NativeInt(p)) = vm.get_field(object, field) {
            return Ok((field, p));
        }
    }
    Err(host("WWW object without a native pointer"))
}

fn id(vm: &mut Runtime, this: &Value) -> R<isize> {
    match pointer(vm, this)?.1 {
        0 => Err(crate::native::world::null_reference()),
        p => Ok(p),
    }
}

/// The exception the managed `text` getter throws for the same state.
fn not_ready() -> Error {
    Error::Managed {
        type_name: "UnityEngine.UnityException".into(),
        message: "WWW is not ready downloading yet".into(),
        stack_trace: Vec::new(),
    }
}

/// The completed body; content is unavailable while downloading.
fn body(e: &Engine, vm: &mut Runtime, this: &Value) -> R<Arc<[u8]>> {
    let id = id(vm, this)?;
    let found = {
        let mut s = state(e)?;
        let r = s.request_mut(id)?;
        let (done, download) = (matches!(r.phase, Phase::Done), r.download);
        done.then(|| download.and_then(|d| s.handlers.get(&d)).map(|h| h.bytes.clone()).unwrap_or_default())
    };
    found.ok_or_else(not_ready)
}

pub(super) fn reason(status: i64) -> &'static str {
    match status {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        410 => "Gone",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        200 => "OK",
        _ => "",
    }
}

fn begin(e: &Engine, vm: &mut Runtime, this: &Value, url: &Value, post: Option<&Value>, headers: Option<&Value>, crc: Option<u32>) -> R<()> {
    let (field, old) = pointer(vm, this)?;
    let url = if url.is_null() { String::new() } else { text(vm, url)? };
    let post = match post {
        Some(v) if !v.is_null() => {
            let bytes = vm.byte_array(v.as_object()?)?;
            if bytes.len() > BODY_LIMIT as usize {
                return Err(host("WWW post data exceeds the upload limit"));
            }
            Some(bytes)
        }
        _ => None,
    };
    let mut pairs = Vec::new();
    if let Some(v) = headers.filter(|v| !v.is_null()) {
        let items = vm.array_values(v)?;
        for pair in items.chunks_exact(2) {
            if !pair[0].is_null() && !pair[1].is_null() {
                pairs.push((text(vm, &pair[0])?, text(vm, &pair[1])?));
            }
        }
    }
    let mut s = state(e)?;
    if old != 0 && s.requests.contains_key(&old) {
        return Err(host("WWW was already started"));
    }
    if s.requests.values().filter(|r| !matches!(r.phase, Phase::Done | Phase::Configuring)).count() >= MAX_ACTIVE {
        return Err(host("too many active WWW requests"));
    }
    let download = s.allocate()?;
    s.handlers.insert(download, Handler { auto_load: true, bundle_crc: crc, ..Default::default() });
    let upload = match post {
        Some(bytes) => {
            let id = s.allocate()?;
            s.handlers.insert(id, Handler { bytes: bytes.into(), upload: true, ..Default::default() });
            Some(id)
        }
        None => None,
    };
    let id = s.allocate()?;
    s.requests.insert(id, Request {
        url,
        method: if upload.is_some() { "POST" } else { "GET" }.into(),
        headers: pairs,
        download: Some(download),
        upload,
        phase: Phase::Queued,
        ..Default::default()
    });
    drop(s);
    vm.set_field(this.as_object()?, field, Value::NativeInt(id))
}

fn destroy(e: &Engine, vm: &mut Runtime, this: &Value) -> R<()> {
    let (field, p) = pointer(vm, this)?;
    if p == 0 {
        return Ok(());
    }
    let mut s = state(e)?;
    if let Some(r) = s.requests.remove(&p) {
        for id in [r.download, r.upload].into_iter().flatten() {
            s.handlers.remove(&id);
        }
    }
    drop(s);
    vm.set_field(this.as_object()?, field, Value::NativeInt(0))
}

fn message(e: &Engine, vm: &mut Runtime, this: &Value) -> R<Option<String>> {
    let id = id(vm, this)?;
    let mut s = state(e)?;
    let r = s.request_mut(id)?;
    if !matches!(r.phase, Phase::Done) {
        return Ok(None);
    }
    Ok(match r.error {
        OK => None,
        HTTP_ERROR => Some(format!("{} {}", r.status, reason(r.status)).trim_end().to_owned()),
        BAD_PROTOCOL => Some("Unsupported protocol".into()),
        BAD_URL => Some("Malformed URL".into()),
        DENIED => Some("Access denied".into()),
        READ_ERROR => Some("Failed to read data".into()),
        ABORTED => Some("Request aborted".into()),
        _ => Some(format!("Couldn't connect to host {}", r.url)),
    })
}

// The legacy static call returns the text synchronously. Only the
// scoped file transport can complete inside a guest callback. Waiting
// on a queued HTTP job here would deadlock the host frame pump.
fn synchronous_get(
    storage: &dyn crysirror_core::service::ClientStorage,
    name: &str,
    include_header: bool,
) -> R<String> {
    let url = Url::parse(name).map_err(|_| host("WWW.GetURL: malformed URL"))?;
    if url.scheme() != "file" {
        return Err(host("WWW.GetURL: synchronous network transport unavailable"));
    }
    let path = file_guest(&url).map_err(|_| host("WWW.GetURL: denied file URL"))?;
    let (mount, relative) = crate::player_paths::scope_read(storage, &path)?;
    let path = VfsPath::new(mount, &relative).map_err(|err| host(err.to_string()))?;
    let reader = storage.open_read(&path).map_err(|err| host(err.to_string()))?;
    let bytes = crysirror_resource::io::read_all_checked(reader.as_ref(), u64::from(BODY_LIMIT), &|| Ok(()))
        .map_err(|err| host(err.to_string()))?;
    let mut result = String::new();
    if include_header {
        result.push_str(&format!("Content-Length: {}\r\n\r\n", bytes.len()));
    }
    let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
    result.push_str(&String::from_utf8_lossy(&bytes[..end]));
    Ok(result)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !(1..=5).contains(&release(&e.unity_version)) {
        return;
    }
    if (2..=5).contains(&release(&e.unity_version)) {
        on(vm, e, WWW, &["GetURL"], 1, true, |e, vm, a| {
            let url = text(vm, &a[0])?;
            let result = synchronous_get(&*e.storage, &url, false)?;
            e.string(vm, &result)
        });
    }
    if release(&e.unity_version) <= 4 {
        // Standalone 1.6.1 0xade2a only logs the URL. UnityWeb content
        // would be handed to a browser plug-in in the web player.
        on(vm, e, WWW, &["LoadUnityWeb"], 0, false, |e, vm, a| {
            let ptr = id(vm, &a[0])?;
            let url = state(e)?.request_mut(ptr)?.url.clone();
            let scheme = Url::parse(&url).map(|u| u.scheme().to_owned()).unwrap_or_default();
            e.warn(format!("WWW.LoadUnityWeb ({scheme}): only loaded in the web player"));
            Ok(None)
        });
    }
    if release(&e.unity_version) == 1 {
        on(vm, e, WWW, &["Internal_GetURLCustom"], 2, true, |e, vm, a| {
            let url = text(vm, &a[0])?;
            let include_header = crate::native::math::bool_arg(&a[1])?;
            let result = synchronous_get(&*e.storage, &url, include_header)?;
            e.string(vm, &result)
        });
        for (name, encode) in [("Internal_EscapeURLCustom",true),("Internal_UnEscapeURLCustom",false)] {
            on(vm,e,WWW,&[name],1,true,move |e,vm,a| {
                if a[0].is_null() { return Ok(Some(Value::Null)); }
                let input = text(vm,&a[0])?;
                let result = if encode { escape_url(&input) } else { unescape_url(&input) };
                e.string(vm,&result)
            });
        }
    }
    on(vm, e, WWW, &["InitWWW"], 3, false, |e, vm, a| {
        begin(e, vm, &a[0], &a[1], Some(&a[2]), Some(&a[3]), None)?;
        Ok(None)
    });
    on(vm, e, WWW, &["InitWWW"], 1, false, |e, vm, a| {
        begin(e, vm, &a[0], &a[1], None, None, None)?;
        Ok(None)
    });
    // LoadFromCacheOrDownload(url, version[, crc]).
    fn versioned(e:&Engine,vm:&mut Runtime,a:&[Value],crc:u32)->R<()>{
        let version=if super::legacy_request::active(e) || super::bundle_cache5::middle(e){Some(super::bundle_cache5::stamp(vm,&a[2])?)}else{None};
        begin(e, vm, &a[0], &a[1], None, None, Some(crc))?;
        if let Some(version)=version{
            let key=id(vm,&a[0])?;
            let mut s=state(e)?;
            let download=s.request_mut(key)?.download.ok_or_else(||host("missing WWW download"))?;
            s.handlers.get_mut(&download).ok_or_else(||host("missing WWW handler"))?.version=Some(version);
        }
        Ok(())
    }
    for arity in [2, 3] {
        on(vm, e, WWW, &[".ctor"], arity, false, |e, vm, a| {
            let crc = a.get(3).map(Value::as_i32).transpose()?.unwrap_or(0) as u32;
            versioned(e,vm,a,crc)?;
            Ok(None)
        });
    }
    on(vm, e, WWW, &["INTERNAL_CALL_WWW"], 4, true, |e, vm, a| {
        versioned(e,vm,a,a[3].as_i32()? as u32)?;
        Ok(None)
    });
    for arity in [0, 1] {
        on(vm, e, WWW, &["DestroyWWW"], arity, false, |e, vm, a| {
            destroy(e, vm, &a[0])?;
            Ok(None)
        });
    }
    on(vm, e, WWW, &["get_isDone"], 0, false, |e, vm, a| {
        let id = id(vm, &a[0])?;
        Ok(boolean(matches!(state(e)?.request_mut(id)?.phase, Phase::Done)))
    });
    for (name, upload) in [("get_progress", false), ("get_uploadProgress", true)] {
        on(vm, e, WWW, &[name], 0, false, move |e, vm, a| {
            let id = id(vm, &a[0])?;
            let mut s = state(e)?;
            let r = s.request_mut(id)?;
            let complete = matches!(r.phase, Phase::Done) || upload && !matches!(r.phase, Phase::Queued);
            Ok(Some(Value::F32(if complete { 1.0 } else { 0.0 })))
        });
    }
    on(vm, e, WWW, &["get_error"], 0, false, |e, vm, a| match message(e, vm, &a[0])? {
        Some(m) => e.string(vm, &m),
        None => Ok(Some(Value::Null)),
    });
    on(vm, e, WWW, &["get_url"], 0, false, |e, vm, a| {
        let id = id(vm, &a[0])?;
        let url = state(e)?.request_mut(id)?.url.clone();
        e.string(vm, &url)
    });
    on(vm, e, WWW, &["get_bytes"], 0, false, |e, vm, a| {
        let bytes = body(e, vm, &a[0])?;
        Ok(Some(Value::Object(vm.new_byte_array(bytes.to_vec())?)))
    });
    on(vm, e, WWW, &["get_data"], 0, false, |e, vm, a| {
        let bytes = body(e, vm, &a[0])?;
        e.string(vm, &String::from_utf8_lossy(&bytes))
    });
    on(vm, e, WWW, &["get_size"], 0, false, |e, vm, a| {
        let bytes = body(e, vm, &a[0])?;
        Ok(Some(Value::I32(bytes.len() as i32)))
    });
    on(vm, e, WWW, &["get_bytesDownloaded"], 0, false, |e, vm, a| {
        let id = id(vm, &a[0])?;
        Ok(Some(Value::I32(state(e)?.request_mut(id)?.downloaded as i32)))
    });
    on(vm, e, WWW, &["get_responseHeadersString"], 0, false, |e, vm, a| {
        let id = id(vm, &a[0])?;
        let text = {
            let mut s = state(e)?;
            let r = s.request_mut(id)?;
            let mut out = String::new();
            // The managed parser takes the first HTTP line as the status.
            if r.status != 0 {
                out = format!("HTTP/1.1 {} {}", r.status, reason(r.status)).trim_end().to_owned();
                out.push('\n');
            }
            for (k, v) in &r.response_headers {
                out.push_str(&format!("{k}: {v}\n"));
            }
            out
        };
        e.string(vm, &text)
    });
    // Priorities order Unity's background loader, which this transport
    // does not have. The value reads back.
    on(vm, e, WWW, &["get_threadPriority"], 0, false, |e, vm, a| {
        let id = id(vm, &a[0])?;
        Ok(Some(Value::I32(state(e)?.request_mut(id)?.priority)))
    });
    on(vm, e, WWW, &["set_threadPriority"], 1, false, |e, vm, a| {
        let id = id(vm, &a[0])?;
        state(e)?.request_mut(id)?.priority = a[1].as_i32()?;
        Ok(None)
    });
    // Web player rules never apply to a standalone player.
    on(vm, e, WWW, &["enforceWebSecurityRestrictions"], 0, false, |_, _, _| Ok(boolean(false)));

    let texture = |e: &Engine, vm: &mut Runtime, this: &Value, readable: bool| -> R<Option<Value>> {
        let bytes = body(e, vm, this)?;
        let image = material::texture_from_image(e, vm, &bytes, readable)?;
        if image.is_null() {
            return Err(host("WWW.texture: the download is not a PNG or JPEG image"));
        }
        Ok(Some(image))
    };
    // 1.2 returns a FileTexture, which is a different class.
    let returns_texture = super::super::framework_before(vm, e, 6)
        .and_then(|module| Some((module, native_entry(vm, module, WWW, "get_texture", 0)?)))
        .is_some_and(|(module, sig)| match sig.return_type {
            crysirror_dotnet::clr::metadata::TypeSig::Class(t) => vm.assembly(module).and_then(|a| a.type_name(t)).is_ok_and(|n| n == "UnityEngine.Texture2D"),
            _ => false,
        });
    if returns_texture || e.unity_version.starts_with("1.2.") {
        on(vm, e, WWW, &["get_texture"], 0, false, move |e, vm, a| texture(e, vm, &a[0], true));
    }
    on(vm, e, WWW, &["GetTexture"], 1, false, move |e, vm, a| {
        let unreadable = crate::native::math::bool_arg(&a[1])?;
        texture(e, vm, &a[0], !unreadable)
    });
    let load_image = |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Option<Value>> {
        let bytes = body(e, vm, &a[0])?;
        let id = e.world()?.id(&a[1])?;
        if !material::load_image_into(e, id, &bytes, true)? {
            e.warn("WWW.LoadImageIntoTexture: the download is not a PNG or JPEG image");
        }
        Ok(None)
    };
    if e.unity_version.starts_with("1.") {
        // In 1.6 the FileTexture adapter and Texture2D overload have the
        // same arity. Only the latter is an InternalCall.
        on(vm, e, WWW, &["Internal_CUSTOM_LoadImageIntoTexture"], 2, true, load_image);
    } else {
        on(vm, e, WWW, &["LoadImageIntoTexture"], 1, false, load_image);
    }
    on(vm, e, WWW, &["get_movie", "GetMovieTextureInternal"], 0, false, |e, vm, a| {
        let key = id(vm, &a[0])?;
        let download = {
            let mut s = state(e)?;
            let request = s.request_mut(key)?;
            if !matches!(request.phase, Phase::Done) {return Err(not_ready());}
            if request.error != OK {return Ok(Some(Value::Null));}
            let download = request.download.ok_or_else(||host("WWW has no download"))?;
            if let Some(movie) = s.handlers.get(&download).and_then(|h|h.movie.as_ref()) {
                return Ok(Some(Value::Object(movie.object())));
            }
            download
        };
        let bytes = body(e, vm, &a[0])?;
        let ty = e.managed_type(vm, "UnityEngine.MovieTexture")?;
        let obj = vm.new_object(&ty)?;
        let root = vm.root(obj)?;
        let fields = crate::managed::Fields(vec![("m_MovieData".into(),crate::managed::Value::Bytes(bytes.to_vec()))]);
        material::new_asset(e, vm, obj, 152, "WWW", fields)?;
        state(e)?.handlers.get_mut(&download).ok_or_else(||host("WWW released"))?.movie=Some(root);
        Ok(Some(Value::Object(obj)))
    });
    on(vm, e, WWW, &["get_assetBundle", "get_resourceFile"], 0, false, |e, vm, a| {
        let id = id(vm, &a[0])?;
        let (published, download, failed) = {
            let mut s = state(e)?;
            let r = s.request_mut(id)?;
            let (done, download, error) = (matches!(r.phase, Phase::Done), r.download, r.error);
            if !done {
                return Err(not_ready());
            }
            let h = download.and_then(|d| s.handlers.get(&d));
            (h.and_then(|h| h.bundle.as_ref()).map(|b| b.object()), download, error != OK)
        };
        if let Some(bundle) = published {
            return Ok(Some(Value::Object(bundle)));
        }
        if failed {
            return Ok(Some(Value::Null));
        }
        // A plain download becomes a bundle when first asked for.
        let bytes = body(e, vm, &a[0])?;
        let path = VfsPath::new(crysirror_core::path::Mount::Asset, &format!("downloaded/www-{id}")).map_err(|err| host(err.to_string()))?;
        let source = Arc::new(crysirror_core::service::MemoryAssetReader(bytes));
        let bundle = match crate::bundle::Bundle::open(source) {
            Ok(b) => b,
            Err(err) => {
                e.warn(format!("WWW.assetBundle: {err:#}"));
                return Ok(Some(Value::Null));
            }
        };
        let Some(object) = assets::publish_bundle(e, vm, &path, bundle)? else { return Ok(Some(Value::Null)) };
        let rooted = vm.root(object)?;
        if let Some(d) = download
            && let Some(h) = state(e)?.handlers.get_mut(&d)
        {
            h.bundle = Some(rooted);
        }
        Ok(Some(Value::Object(object)))
    });
    let clip = |e: &Engine, vm: &mut Runtime, a: &[Value]| -> R<Option<Value>> {
        let bytes = body(e, vm, &a[0])?;
        Ok(Some(if bytes.is_empty() { Value::Null } else { audio::clip_from_encoded(e, vm, &bytes, "")? }))
    };
    on(vm, e, WWW, &["get_audioClip", "get_oggVorbis"], 0, false, clip);
    for arity in 1..=3 {
        on(vm, e, WWW, &["GetAudioClip"], arity, false, clip);
    }
    on(vm, e, WWW, &["GetAudioClipInternal"], 4, false, clip);
}

// The 2.1 managed WWWTranscoder provides an observable reference for the
// older native string API. It uses form encoding with lowercase hex and a
// Unity-specific forbidden set, unlike a general URL path encoder.
fn escape_url(text: &str) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut result = String::with_capacity(text.len());
    for b in text.bytes() {
        if b == b' ' {
            result.push('+');
        } else if b.is_ascii_graphic() && !br#"@&;:<>=?"'/\!#%+"#.contains(&b) {
            result.push(b as char);
        } else {
            result.push('%');
            result.push(HEX[(b >> 4) as usize] as char);
            result.push(HEX[(b & 15) as usize] as char);
        }
    }
    result
}

fn unescape_url(input: &str) -> String {
    if !input.contains(['%', '+']) {
        return input.to_owned();
    }
    let mut bytes = input.encode_utf16().map(|v| if v < 128 { v as u8 } else { b'?' });
    let mut out = Vec::with_capacity(input.len());
    while let Some(b) = bytes.next() {
        match b {
            b'+' => out.push(b' '),
            b'%' => {
                let Some(a) = bytes.next() else { out.push(b'%'); break };
                let Some(b) = bytes.next() else { out.extend([b'%',a]); break };
                let n = (a as char).to_digit(16).zip((b as char).to_digit(16));
                out.push(n.map_or(b'?', |(h,l)| (h * 16 + l) as u8));
            }
            c => out.push(c),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
#[test]
fn managed_www_transcoder_vectors() {
    assert_eq!(escape_url("a+b c/%/日"), "a%2bb+c%2f%25%2f%e6%97%a5");
    assert_eq!(escape_url("/?#@= &()~*.,:;!$[]"), "%2f%3f%23%40%3d+%26()~*.,%3a%3b%21$[]");
    assert_eq!(unescape_url("%xx%4z%0"),"??%0");
    assert_eq!(unescape_url("%e6%97%a5"),"日");
    assert_eq!(unescape_url("日+日"),"? ?");
    assert_eq!(unescape_url("日"),"日");
    assert_eq!(unescape_url("a%2b+b"),"a+ b");
}

#[test]
fn standalone_get_is_scoped_and_preserves_utf8_byte_count() {
    use crysirror_core::{
        Result, path::Mount,
        service::{AssetReader, ClientStorage, MemoryAssetReader},
    };
    struct Files;
    impl ClientStorage for Files {
        fn open_read(&self, path: &VfsPath) -> Result<Arc<dyn AssetReader>> {
            assert_eq!(path.mount(), Mount::Asset);
            assert_eq!(path.relative(), "text 1");
            Ok(Arc::new(MemoryAssetReader(Arc::from("水".as_bytes()))))
        }
        fn read(&self, _: &VfsPath) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> Result<()> {
            unreachable!()
        }
        fn remove(&self, _: &VfsPath) -> Result<()> {
            unreachable!()
        }
        fn list(&self, _: Mount, _: &str) -> Result<Vec<String>> {
            unreachable!()
        }
    }
    let url = "file:///C:/game/text%201";
    assert_eq!(synchronous_get(&Files, url, false).unwrap(), "水");
    assert_eq!(synchronous_get(&Files, url, true).unwrap(), "Content-Length: 3\r\n\r\n水");
    for denied in ["file://other/C:/game/text", "file:///etc/passwd", "file:///C:/game/../windows/file"] {
        assert!(synchronous_get(&Files, denied, false).is_err());
    }
}
