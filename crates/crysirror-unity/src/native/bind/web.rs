// SPDX-License-Identifier: MPL-2.0
//! Standalone UnityWebRequest. Guest file URLs use player storage; HTTP jobs
//! are admitted and polled by the owning client at the host frame boundary.
mod bindings;
mod curl;
pub(crate) mod buffers;
mod bundle_cache5;
mod cloud5;
mod handlers;
mod streams;
#[cfg(test)]
mod bundle_tests;
mod legacy_www;
mod legacy_request;
use super::{on, scenes::Operation};
use crate::native::{Engine, R, Shared, host, math::boolean, text};
use crysirror_core::{
    path::VfsPath,
    service::{HttpMethod, HttpRequest, HttpRequestJob, HttpRequestState, HttpResponse},
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, value::ObjectData};
use crysirror_tasks::{Task, TaskPool};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, MutexGuard},
};
use url::Url;

const REQUEST: &str = "UnityEngine.Networking.UnityWebRequest";
const DOWNLOAD: &str = "UnityEngine.Networking.DownloadHandler";
const UPLOAD: &str = "UnityEngine.Networking.UploadHandler";
const BODY_LIMIT: u32 = 16 << 20;
const MAX_ACTIVE: usize = 64;
type BeginHttp<'a> = dyn FnMut(HttpRequest) -> crysirror_core::Result<Box<dyn HttpRequestJob>> + 'a;
const OK: i32 = 0;
const BAD_PROTOCOL: i32 = 3;
const BAD_URL: i32 = 4;
const CANNOT_CONNECT: i32 = 7;
const DENIED: i32 = 8;
const HTTP_ERROR: i32 = 9;
const WRITE_ERROR: i32 = 10;
const READ_ERROR: i32 = 11;
const ABORTED: i32 = 16;

#[derive(Default)]
pub(crate) struct Requests {
    next: isize,
    requests: BTreeMap<isize, Request>,
    handlers: HashMap<isize, Handler>,
    callbacks: Vec<isize>,
    cache: bundle_cache5::Cache,
    cloud: cloud5::Cloud,
    curl: curl::Handles,
}
impl Requests {
    fn allocate(&mut self) -> R<isize> {
        if self.requests.len() + self.handlers.len() >= 16384 {
            return Err(host("UnityWebRequest handle limit"));
        }
        self.next = self
            .next
            .checked_add(1)
            .ok_or_else(|| host("UnityWebRequest handle space exhausted"))?;
        Ok(self.next)
    }
    fn request_mut(&mut self, id: isize) -> R<&mut Request> {
        self.requests
            .get_mut(&id)
            .ok_or_else(|| host("released UnityWebRequest"))
    }
}
fn state(e: &Engine) -> R<MutexGuard<'_, Requests>> {
    e.web.try_lock().map_err(|_| host("UnityWebRequest lock"))
}
fn ptr(vm: &mut Runtime, v: &Value) -> R<isize> {
    match vm.get_field(v.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) if p != 0 => Ok(p),
        _ => Err(host("disposed UnityWebRequest object")),
    }
}

/// What a download handler does with the body.
#[derive(Default)]
enum Sink {
    #[default]
    Buffer,
    StreamUpload { pending: Vec<u8>, closed: bool },
    StreamDownload { receiver: Option<crysirror_dotnet::clr::heap::RootedObject>, offset: usize, closed: bool },
    /// DownloadHandlerTexture: decoded on request.
    Texture { readable: bool },
    /// DownloadHandlerAudioClip: decoded on request.
    Audio { stream: bool, compressed: bool },
    /// DownloadHandlerFile: written to the guest file when complete
    /// (removed again on an aborted request when asked).
    File { path: String, append: bool, remove_on_abort: bool },
    /// DownloadHandlerScript: the handler object's callbacks receive the
    /// body when complete.
    Script { object: crysirror_dotnet::clr::heap::RootedObject, buffer: Option<crysirror_dotnet::clr::heap::RootedObject> },
    /// CertificateHandler: TLS is validated by the host's HTTP service, so
    /// the managed validator is not consulted.
    Certificate,
}

#[derive(Default)]
struct Handler {
    sink: Sink,
    bytes: Arc<[u8]>,
    content_type: Option<String>,
    done: bool,
    upload: bool,
    released: bool,
    bundle_crc: Option<u32>,
    // Transfer and Unity object publication have distinct lifetimes.
    downloaded_bundle: bool,
    auto_load: bool,
    deferred: Option<Box<PreparedBundle>>,
    /// Native copy handed out by `InternalGetByteArray`.
    image: Option<(Arc<[u8]>, buffers::Buffer)>,
    version: Option<[u8; 16]>,
    movie: Option<crysirror_dotnet::clr::heap::RootedObject>,
    bundle: Option<crysirror_dotnet::clr::heap::RootedObject>,
}
struct Request {
    url: String,
    method: String,
    forced_version: i32,
    profiler_source: u8,
    headers: Vec<(String, String)>,
    response_headers: Vec<(String, String)>,
    status: i64,
    error: i32,
    timeout: i32,
    /// UnityWebRequest.chunkedTransfer; the body is still sent with its
    /// length, which carries the same content to the server.
    chunked: bool,
    download: Option<isize>,
    upload: Option<isize>,
    // Unity 5 stores handler identity natively. Newer wrappers keep their
    // own managed references, so they do not need these roots.
    legacy_handlers: [Option<crysirror_dotnet::clr::heap::RootedObject>; 2],
    /// Redirect limit, error suppression, `Expect: 100-continue` and the
    /// certificate handler as configured (redirects follow the host's
    /// HTTP policy).
    redirect_limit: i32,
    suppress_errors: bool,
    use_100_continue: bool,
    certificate: Option<isize>,
    uploaded: u64,
    downloaded: u64,
    phase: Phase,
    pending_cache: Option<([u8; 16], Arc<dyn crysirror_core::service::AssetReader>)>,
    operation: Option<isize>,
    /// WWW.threadPriority; ThreadPriority.Normal is 2.
    priority: i32,
}
enum Phase {
    Configuring,
    Queued,
    File(Task<HttpResponse>),
    DownloadedBundle(Arc<dyn crysirror_core::service::AssetReader>, VfsPath, u32),
    Bundle(Task<PreparedBundle>),
    Publishing,
    Http(Box<dyn HttpRequestJob>),
    Done,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            url: String::new(),
            method: "GET".into(),
            forced_version: 0,
            profiler_source: 0,
            headers: vec![],
            response_headers: vec![],
            status: 0,
            error: OK,
            timeout: 0,
            chunked: false,
            download: None,
            upload: None,
            legacy_handlers: [None, None],
            redirect_limit: 32,
            suppress_errors: false,
            use_100_continue: true,
            certificate: None,
            uploaded: 0,
            downloaded: 0,
            phase: Phase::Configuring,
            pending_cache: None,
            operation: None,
            priority: 2,
        }
    }
}
fn file_guest(url: &Url) -> Result<String, i32> {
    if url
        .host_str()
        .is_some_and(|s| !s.eq_ignore_ascii_case("localhost"))
    {
        return Err(DENIED);
    }
    let path = percent_encoding::percent_decode_str(url.path())
        .decode_utf8()
        .map_err(|_| BAD_URL)?;
    let path = path.strip_prefix('/').ok_or(BAD_URL)?;
    if !path.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("C:/")) {
        return Err(DENIED);
    }
    Ok(path.to_owned())
}
fn header<'a>(headers: &'a [(String, String)], key: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.as_str())
}
struct PreparedBundle {
    bundle: crate::bundle::Bundle,
    size: u64,
    path: VfsPath,
}
// Do not hold the request mutex during wrapper construction.
fn publish(e: &Engine, vm: &mut Runtime, prepared: PreparedBundle)
    -> R<Option<crysirror_dotnet::clr::heap::RootedObject>>
{
    match super::assets::publish_bundle(e, vm, &prepared.path, prepared.bundle) {
        Ok(Some(obj)) => Ok(Some(vm.root(obj)?)),
        Ok(None) => Ok(None),
        Err(err) => {
            e.warn(format!("AssetBundle download: {err}"));
            Ok(None)
        }
    }
}

fn prepare_bundle(
    source: Arc<dyn crysirror_core::service::AssetReader>,
    path: VfsPath,
    crc: u32,
    cancel: &crysirror_tasks::Cancellation,
) -> anyhow::Result<PreparedBundle> {
    let size = source.len()?;
    let bundle = crate::bundle::Bundle::open(source)?;
    anyhow::ensure!(
        crc == 0 || bundle.content_crc_checked(|| Ok(cancel.check()?))? == crc,
        "downloaded AssetBundle CRC mismatch"
    );
    Ok(PreparedBundle { bundle, size, path })
}

fn submit(
    e: &Engine,
    r: &mut Request,
    upload: Option<&mut Handler>,
    bundle_crc: Option<u32>,
    begin: &mut BeginHttp<'_>,
    pool: &TaskPool,
) -> Result<Phase, i32> {
    let url = Url::parse(&r.url).map_err(|_| BAD_URL)?;
    match url.scheme() {
        "file" => {
            if r.method != "GET" && r.method != "HEAD" {
                return Err(BAD_PROTOCOL);
            }
            let path = file_guest(&url)?;
            let permit = match pool.reserve() {
                Ok(permit) => permit,
                Err(e) if e.is::<crysirror_tasks::CapacityExceeded>() => return Ok(Phase::Queued),
                Err(_) => return Err(READ_ERROR),
            };
            let storage = e.storage.clone();
            let head = r.method == "HEAD";
            if let Some(crc) = bundle_crc {
                if head {
                    return Err(READ_ERROR);
                }
                return permit
                    .spawn(move |cancel| {
                        cancel.check()?;
                        let (m, rel) = crate::player_paths::scope_read(&*storage, &path)?;
                        let p = VfsPath::new(m, &rel)?;
                        let source = storage.open_read(&p)?;
                        let result = prepare_bundle(source, p, crc, &cancel)?;
                        cancel.check()?;
                        Ok(result)
                    })
                    .map(Phase::Bundle)
                    .map_err(|_| READ_ERROR);
            }
            let job = permit
                .spawn(move |cancel| {
                    let (m, rel) = crate::player_paths::scope_read(&*storage, &path)?;
                    let reader = storage.open_read(&VfsPath::new(m, &rel)?)?;
                    let len = reader.len()?;
                    let body = if head {
                        Vec::new()
                    } else {
                        crysirror_resource::io::read_all_checked(
                            reader.as_ref(),
                            u64::from(BODY_LIMIT),
                            &|| Ok(cancel.check()?),
                        )?
                    };
                    Ok(HttpResponse {
                        status: 0,
                        headers: vec![("Content-Length".into(), len.to_string())],
                        body,
                    })
                })
                .map_err(|_| READ_ERROR)?;
            Ok(Phase::File(job))
        }
        "https" | "http" => {
            // The scoped HTTP backend currently speaks HTTP/1.1. Do not
            // silently downgrade an explicit HTTP/2 or HTTP/1.0 request.
            if !matches!(r.forced_version, 0 | 2) {
                return Err(BAD_PROTOCOL);
            }
            let method = match r.method.as_str() {
                "GET" => HttpMethod::Get,
                "PUT" => HttpMethod::Put,
                "POST" => HttpMethod::Post,
                "DELETE" => HttpMethod::Delete,
                "HEAD" => HttpMethod::Head,
                _ => return Err(BAD_PROTOCOL),
            };
            let mut headers = r.headers.clone();
            if let Some(content_type) = upload.as_ref().and_then(|u| u.content_type.as_ref())
                && header(&headers, "Content-Type").is_none()
            {
                headers.push(("Content-Type".into(), content_type.clone()))
            }
            let body = upload.map_or_else(Vec::new, |u| match &mut u.sink {
                Sink::StreamUpload { pending, .. } => std::mem::take(pending),
                _ => u.bytes.to_vec(),
            });
            let count = body.len() as u64;
            let job = begin(HttpRequest {
                url: r.url.clone(),
                method,
                headers,
                body,
                response_limit: 8 << 20,
                timeout_ms: if r.timeout > 0 {
                    (r.timeout as u32).min(60_000)
                } else {
                    60_000
                },
            })
            .map_err(|err| {
                // Report only the origin. Paths, queries and credentials
                // can contain private data. Keep the host grant mandatory.
                if matches!(err, crysirror_core::Error::Unsupported("HTTP origin is not authorized")) {
                    e.warn(format!("UnityWebRequest: HTTP origin {} is not authorized", url.origin().ascii_serialization()));
                }
                DENIED
            })?;
            r.uploaded = count;
            Ok(Phase::Http(job))
        }
        _ => Err(BAD_PROTOCOL),
    }
}

pub(crate) fn poll(
    e: &Engine,
    vm: &mut Runtime,
    begin: &mut BeginHttp<'_>,
    pool: &TaskPool,
) -> R<()> {
    if cloud5::supported(e) {cloud5::poll(e,vm,begin)?;}
    curl::poll(e, vm, begin, pool)?;
    let mut ready_bundles = Vec::new();
    let mut finished: Vec<(isize, bool)> = Vec::new();
    let mut store = state(e)?;
    let Requests {
        requests,
        handlers,
        callbacks,
        cache,
        ..
    } = &mut *store;
    for (&key, r) in requests.iter_mut() {
        let bundle_crc = r
            .download
            .and_then(|id| handlers.get(&id))
            .and_then(|h| h.bundle_crc);
        let version = r.download.and_then(|id| handlers.get(&id)).and_then(|h| h.version);
        let outcome = match &mut r.phase {
            Phase::Configuring | Phase::Done | Phase::Publishing => continue,
            Phase::Queued => {
                if let (Some(stamp), Some(crc)) = (version, bundle_crc)
                    && cache.hit(r, stamp, crc, key)? {
                    if let Some(h) = r.download.and_then(|id| handlers.get_mut(&id)) {
                        h.downloaded_bundle = true;
                    }
                    continue;
                }
                let upload = r.upload.and_then(|id| handlers.get_mut(&id));
                // The host accepts an owned HTTP body. Keep the request queued
                // while managed code supplies more chunks, without blocking the VM.
                let next = match upload {
                    Some(Handler { sink: Sink::StreamUpload { closed: false, .. }, released, .. }) => {
                        if !*released { continue; }
                        Err(ABORTED)
                    }
                    other => submit(e, r, other, bundle_crc, begin, pool),
                };
                match next {
                    Ok(phase) => {
                        r.phase = phase;
                        continue;
                    }
                    Err(code) => Err(code),
                }
            }
            Phase::File(job) => match job.try_take() {
                Ok(None) => continue,
                Ok(Some(data)) => Ok(data),
                Err(_) => Err(READ_ERROR),
            },
            Phase::Bundle(job) => match job.try_take() {
                Ok(None) => continue,
                Err(_) => Err(READ_ERROR),
                Ok(Some(prepared)) => {
                    if let Some(h) = r.download.and_then(|id| handlers.get_mut(&id)) {
                        h.downloaded_bundle = true;
                        if !h.auto_load {
                            r.downloaded = prepared.size;
                            if let Some((stamp, reader)) = r.pending_cache.take() {
                                cache.insert(&r.url, stamp, reader, prepared.size);
                            }
                            h.deferred = Some(Box::new(prepared));
                            h.done = true;
                            r.error = OK;
                            r.phase = Phase::Done;
                            if let Some(op) = r.operation.take() {
                                callbacks.push(op);
                            }
                            continue;
                        }
                    }
                    ready_bundles.push((key, prepared));
                    r.phase = Phase::Publishing;
                    continue;
                }
            },
            Phase::Http(job) => match job.poll() {
                Ok(HttpRequestState::Pending) => continue,
                Ok(HttpRequestState::Ready(data)) if bundle_crc.is_some() && data.status < 400 => {
                    if let Some(h) = r.download.and_then(|id| handlers.get_mut(&id)) {
                        h.downloaded_bundle = true;
                    }
                    r.downloaded = data.body.len() as u64;
                    r.status = i64::from(data.status);
                    r.response_headers = data.headers;
                    let path = VfsPath::new(
                        crysirror_core::path::Mount::Asset,
                        &format!("downloaded/bundle-{key}"),
                    )
                    .map_err(|e| host(e.to_string()))?;
                    let source =
                        Arc::new(crysirror_core::service::MemoryAssetReader(data.body.into()));
                    let crc = bundle_crc.unwrap_or(0);
                    if let Some(stamp) = version && r.method == "GET" && r.headers.is_empty()
                        && r.upload.is_none() && data.status == 200
                    {
                        r.pending_cache = Some((stamp, source.clone()));
                    }
                    r.phase = Phase::DownloadedBundle(source, path, crc);
                    continue;
                }
                Ok(HttpRequestState::Ready(data)) => Ok(data),
                _ => Err(CANNOT_CONNECT),
            },
            Phase::DownloadedBundle(source, path, crc) => {
                match pool.reserve() {
                    Ok(permit) => {
                        let source = source.clone();
                        let path = path.clone();
                        let crc = *crc;
                        r.phase = Phase::Bundle(permit.spawn(move |cancel| {
                            cancel.check()?;
                            prepare_bundle(source, path, crc, &cancel)
                        }).map_err(crate::native::anyhow_err)?);
                        continue;
                    }
                    Err(e) if e.is::<crysirror_tasks::CapacityExceeded>() => continue,
                    Err(_) => Err(READ_ERROR),
                }
            }
        };
        let handler = r.download.and_then(|id| handlers.get_mut(&id));
        match outcome {
            Ok(response) => {
                r.status = i64::from(response.status);
                r.error = if r.status >= 400 { HTTP_ERROR } else { OK };
                if bundle_crc.is_none() || !response.body.is_empty() {
                    r.downloaded = response.body.len() as u64;
                }
                r.response_headers = response.headers;
                if let Some(h) = handler {
                    h.bytes = response.body.into();
                    h.content_type = header(&r.response_headers, "content-type").map(str::to_owned);
                    h.done = true;
                    if let Some(id) = r.download {
                        finished.push((id, r.error == OK));
                    }
                }
            }
            Err(code) => {
                r.pending_cache = None;
                r.error = code;
                if let Some(h) = handler {
                    h.done = true;
                    if let Some(id) = r.download {
                        finished.push((id, false));
                    }
                }
            }
        }
        r.phase = Phase::Done;
        if let Some(id) = r.operation.take() {
            callbacks.push(id)
        }
    }
    let completed = std::mem::take(callbacks);
    drop(store);
    for (id, ok) in finished {
        handlers::finish(e, vm, id, ok)?;
    }
    let mut completed = completed;
    for (key, prepared) in ready_bundles {
        // Wrapper construction can resolve types and allocate managed objects.
        // It must never run under the transport lock.
        let size = prepared.size;
        let wrapper = publish(e, vm, prepared)?;
        let mut store = state(e)?;
        let Requests {
            requests, handlers, cache, ..
        } = &mut *store;
        if let Some(r) = requests.get_mut(&key)
            && matches!(r.phase, Phase::Publishing)
        {
            if let Some((stamp, reader)) = r.pending_cache.take() && wrapper.is_some() {
                cache.insert(&r.url, stamp, reader, size);
            }
            r.error = if wrapper.is_some() { OK } else { READ_ERROR };
            r.downloaded = size;
            if let Some(h) = r.download.and_then(|id| handlers.get_mut(&id)) {
                h.bundle = wrapper;
                h.done = true;
            }
            r.phase = Phase::Done;
            if let Some(op) = r.operation.take() {
                completed.push(op);
            }
        }
    }
    for id in completed {
        e.complete_op(vm, id)?
    }
    Ok(())
}

pub(super) fn install_cache5(vm: &mut Runtime, e: &Shared) -> bool {
    if !legacy_request::active(e) && !bundle_cache5::middle(e) { return false; }
    bundle_cache5::install(vm, e);
    true
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    curl::install(vm,e);
    cloud5::install(vm,e);
    bindings::install(vm, e);
    handlers::install(vm, e);
    streams::install(vm, e);
    handlers::install_kinds(vm, e);
    handlers::install_request_settings(vm, e);
    legacy_www::install(vm, e);
    legacy_request::install(vm, e);
}
