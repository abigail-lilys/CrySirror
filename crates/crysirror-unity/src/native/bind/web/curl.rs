// SPDX-License-Identifier: MPL-2.0
//! UnityCurl is a lower-level API than UnityWebRequest. Both submit through
//! the same player storage and owner-authorized HTTP service. No libcurl
//! function pointers or host addresses cross the managed boundary.
use super::*;
use crate::native::{bind::collections, math::put};
use crysirror_dotnet::clr::runtime::NativeBufferBorrow;
use std::collections::{HashSet, VecDeque};

const TY: &str = "Unity.Curl.UnityCurl";
const SEND: u32 = 1;
const HEADERS: u32 = 2;
const BODY: u32 = 4;
const FOLLOW: u32 = 8;
const MAX_HEADER_BYTES: usize = 64 * 1024;

// 6000.7 Linux 1833def..1833f29 returns curl option IDs, not HTTP verbs.
fn option(s: &str) -> i32 {
    match s {
        "GET" => 80,
        "HEAD" => 44,
        "POST" => 47,
        "PUT" => 46,
        _ => 10036,
    }
}
#[derive(Default)]
pub(super) struct Handles {
    multi: HashSet<isize>,
    easy: BTreeMap<isize, Easy>,
    headers: HashMap<isize, Vec<(String, String)>>,
}
impl Handles {
    fn get(&mut self, v: &Value) -> R<&mut Easy> {
        self.easy
            .get_mut(&v.as_native_int()?)
            .ok_or_else(|| host("released UnityCurl request"))
    }
}

enum Chunk {
    Owned(Vec<u8>),
    Borrowed(NativeBufferBorrow),
}
struct Easy {
    request: Request,
    multi: Option<isize>,
    flags: u32,
    length: u64,
    sent: u64,
    end: bool,
    chunks: Vec<Chunk>,
    upload: Option<Handler>,
    status: i32,
    abort_requested: bool,
    error: i32,
    expected: u64,
    lines: Vec<(buffers::Buffer, usize)>,
    body: VecDeque<Vec<u8>>,
}
impl Easy {
    fn new(method: String, url: String) -> Self {
        Self {
            request: Request {
                method,
                url,
                ..Default::default()
            },
            multi: None,
            flags: 0,
            length: 0,
            sent: 0,
            end: false,
            chunks: vec![],
            upload: None,
            status: 0,
            abort_requested: false,
            error: 0,
            expected: 0,
            lines: vec![],
            body: VecDeque::new(),
        }
    }
    fn fail(&mut self, error: i32) {
        self.status = 6;
        self.error = error;
        self.upload = None;
        self.chunks.clear();
        self.request.phase = Phase::Done;
    }
    fn send(&mut self, e: &Engine, vm: &mut Runtime, p: usize, n: usize, ownership: i32) -> R<()> {
        if self.status >= 5 {
            return Ok(());
        }
        if self.end || self.flags & SEND == 0 {
            return Err(host("UnityCurl upload is not open"));
        }
        if self.sent + n as u64 > u64::from(BODY_LIMIT) || self.chunks.len() >= 65536 {
            return Err(host("UnityCurl upload exceeds player limit"));
        }
        if n == 0 {
            self.end = true;
            return Ok(());
        }
        let part = match ownership {
            0 => Chunk::Owned(buffers::upload(e, vm, p, n)?),
            1 => {
                let bytes = buffers::upload(e, vm, p, n)?;
                collections::take_persistent(e, vm, p, n)?;
                vm.release_domain_storage(p)?;
                Chunk::Owned(bytes)
            }
            2 => Chunk::Borrowed(vm.borrow_native_buffer(p, n)?),
            _ => return Err(host("invalid UnityCurl buffer ownership")),
        };
        self.chunks.push(part);
        self.sent += n as u64;
        Ok(())
    }
    fn prepare(&mut self, vm: &mut Runtime) -> R<bool> {
        if self.flags & SEND == 0 || self.upload.is_some() {
            return Ok(true);
        }
        if !self.end && (self.length == 0 || self.sent < self.length) {
            return Ok(false);
        }
        if self.length != 0 && self.sent != self.length {
            self.fail(10);
            return Ok(false);
        }
        let mut bytes = Vec::with_capacity(self.sent as usize);
        for chunk in std::mem::take(&mut self.chunks) {
            match chunk {
                Chunk::Owned(b) => bytes.extend_from_slice(&b),
                Chunk::Borrowed(token) => match vm.read_native_buffer_borrow(token) {
                    Ok(b) => bytes.extend_from_slice(&b),
                    Err(_) => {
                        self.fail(10);
                        return Ok(false);
                    }
                },
            }
        }
        self.upload = Some(Handler {
            bytes: bytes.into(),
            upload: true,
            ..Default::default()
        });
        Ok(true)
    }
    fn line(&mut self, e: &Engine, vm: &mut Runtime, mut line: String) -> R<()> {
        // Header storage belongs to the easy handle, including CRLF and
        // a trailing NUL which is not part of the returned byte count.
        let n = line.len();
        line.push('\0');
        self.lines
            .push((buffers::Buffer::copy(e, vm, line.as_bytes())?, n));
        Ok(())
    }
    fn complete(&mut self, e: &Engine, vm: &mut Runtime, mut reply: HttpResponse) -> R<()> {
        let file = self.request.url.starts_with("file:");
        self.request.status = if file { 0 } else { reply.status.into() };
        if reply.body.len() > BODY_LIMIT as usize
            || reply
                .headers
                .iter()
                .try_fold(0usize, |sum, (k, v)| sum.checked_add(k.len() + v.len() + 4))
                .is_none_or(|n| n > MAX_HEADER_BYTES)
        {
            self.fail(9);
            return Ok(());
        }
        if self.flags & HEADERS != 0 {
            if !file {
                let reason = http::StatusCode::from_u16(reply.status)
                    .ok()
                    .and_then(|s| s.canonical_reason())
                    .unwrap_or("");
                self.line(e, vm, format!("HTTP/1.1 {} {reason}\r\n", reply.status))?;
            }
            for (k, v) in &reply.headers {
                self.line(e, vm, format!("{k}: {v}\r\n"))?;
            }
            self.line(e, vm, "\r\n".into())?;
        }
        if self.flags & BODY != 0 && self.request.method != "HEAD" && !reply.body.is_empty() {
            self.expected = header(&reply.headers, "content-length")
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            self.request.downloaded = reply.body.len() as u64;
            if self.expected < self.request.downloaded {
                self.expected = 0
            }
            // Native request +0 is a 64 KiB read queue allocation size.
            if reply.body.len() <= 65536 {
                self.body.push_back(std::mem::take(&mut reply.body));
            } else {
                self.body
                    .extend(reply.body.chunks(65536).map(<[u8]>::to_vec));
            }
        }
        self.status = 5;
        self.request.phase = Phase::Done;
        Ok(())
    }
    fn advance(
        &mut self,
        e: &Engine,
        vm: &mut Runtime,
        begin: &mut BeginHttp<'_>,
        pool: &TaskPool,
    ) -> R<()> {
        if self.abort_requested && self.status < 5 {
            self.fail(12);
            return Ok(());
        }
        let reply = match &mut self.request.phase {
            Phase::Queued => {
                self.status = 1;
                if self.flags & SEND != 0 {
                    self.status = 2;
                }
                if !self.prepare(vm)? {
                    return Ok(());
                }
                match submit(
                    e,
                    &mut self.request,
                    self.upload.as_mut(),
                    None,
                    begin,
                    pool,
                ) {
                    Ok(phase) => {
                        if !matches!(phase, Phase::Queued) {
                            self.upload = None;
                        }
                        self.request.phase = phase;
                    }
                    Err(code) => self.fail(match code {
                        BAD_URL => 2,
                        BAD_PROTOCOL => -1,
                        DENIED => 8,
                        _ => 9,
                    }),
                }
                return Ok(());
            }
            Phase::Http(job) => match job.poll() {
                Ok(HttpRequestState::Pending) => return Ok(()),
                Ok(HttpRequestState::Ready(r)) => r,
                _ => {
                    self.fail(6);
                    return Ok(());
                }
            },
            Phase::File(job) => match job.try_take() {
                Ok(None) => return Ok(()),
                Ok(Some(r)) => r,
                Err(_) => {
                    self.fail(9);
                    return Ok(());
                }
            },
            _ => return Ok(()),
        };
        self.complete(e, vm, reply)
    }
    fn release(self, e: &Engine, vm: &mut Runtime) -> R<()> {
        for (line, _) in self.lines {
            line.release(e, vm)?;
        }
        Ok(())
    }
}

pub(super) fn poll(
    e: &Engine,
    vm: &mut Runtime,
    begin: &mut BeginHttp<'_>,
    pool: &TaskPool,
) -> R<()> {
    let mut store = state(e)?;
    for req in store.curl.easy.values_mut() {
        req.advance(e, vm, begin, pool)?;
    }
    Ok(())
}

fn cstr(e: &Engine, vm: &mut Runtime, v: &Value, limit: usize) -> R<String> {
    let p = v.as_native_int()? as usize;
    let mut data = Vec::new();
    for i in 0..=limit {
        let b = buffers::upload(
            e,
            vm,
            p.checked_add(i)
                .ok_or_else(|| host("UnityCurl string address"))?,
            1,
        )?[0];
        if b == 0 {
            return String::from_utf8(data).map_err(|_| host("invalid UTF8 UnityCurl argument"));
        }
        data.push(b);
    }
    Err(host("UnityCurl argument too long"))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2020, 1) || !e.managed_type_if_loaded(vm, TY).is_ok_and(|t| t.is_some()) {
        return;
    }
    on(vm, e, TY, &["CreateMultiHandle"], 0, true, |e, _, _| {
        let mut store = state(e)?;
        if store.curl.multi.len() >= MAX_ACTIVE {
            return Err(host("UnityCurl multi limit"));
        }
        let id = store.allocate()?;
        store.curl.multi.insert(id);
        Ok(Some(Value::NativeInt(id)))
    });
    on(vm, e, TY, &["DestroyMultiHandle"], 1, true, |e, _, a| {
        let id = a[0].as_native_int()?;
        let handles = &mut state(e)?.curl;
        if !handles.multi.remove(&id) {
            return Err(host("released UnityCurl multi handle"));
        }
        for r in handles.easy.values_mut().filter(|r| r.multi == Some(id)) {
            r.multi = None;
            if r.status < 5 {
                r.fail(12);
            }
        }
        Ok(None)
    });
    on(vm, e, TY, &["CreateEasyHandle"], 3, true, |e, vm, a| {
        let method = cstr(e, vm, &a[0], 256)?;
        let url = cstr(e, vm, &a[1], MAX_HEADER_BYTES)?;
        let mut store = state(e)?;
        if store.curl.easy.len() >= MAX_ACTIVE {
            return Err(host("UnityCurl request limit"));
        }
        let id = store.allocate()?;
        put(vm, &a[2], Value::I32(option(&method)))?;
        store.curl.easy.insert(id, Easy::new(method, url));
        Ok(Some(Value::NativeInt(id)))
    });
    on(vm, e, TY, &["AppendHeader"], 2, true, |e, vm, a| {
        let mut id = a[0].as_native_int()?;
        let s = cstr(e, vm, &a[1], MAX_HEADER_BYTES)?;
        let (k, v) = s
            .split_once(':')
            .ok_or_else(|| host("expected UnityCurl name: value"))?;
        let v = v.trim();
        if http::header::HeaderName::from_bytes(k.as_bytes()).is_err()
            || http::header::HeaderValue::from_bytes(v.as_bytes()).is_err()
        {
            return Err(host("invalid UnityCurl header"));
        }
        let mut store = state(e)?;
        if id == 0 {
            if store.curl.headers.len() >= MAX_ACTIVE {
                return Err(host("UnityCurl header list limit"));
            }
            id = store.allocate()?;
            store.curl.headers.insert(id, Vec::new());
        }
        let list = store
            .curl
            .headers
            .get_mut(&id)
            .ok_or_else(|| host("released header list"))?;
        if list
            .iter()
            .map(|(k, v)| k.len() + v.len() + 4)
            .sum::<usize>()
            + s.len()
            + 4
            > MAX_HEADER_BYTES
        {
            return Err(host("UnityCurl headers too large"));
        }
        list.push((k.to_owned(), v.to_owned()));
        Ok(Some(Value::NativeInt(id)))
    });
    on(vm, e, TY, &["FreeHeaderList"], 1, true, |e, _, a| {
        let id = a[0].as_native_int()?;
        if id != 0 && state(e)?.curl.headers.remove(&id).is_none() {
            return Err(host("released header list"));
        }
        Ok(None)
    });
    on(vm, e, TY, &["SetupEasyHandle"], 5, true, |e, _, a| {
        let handles = &mut state(e)?.curl;
        let id = a[2].as_native_int()?;
        let headers = if id == 0 {
            Vec::new()
        } else {
            handles
                .headers
                .get(&id)
                .ok_or_else(|| host("released UnityCurl headers"))?
                .clone()
        };
        let easy = handles.get(&a[0])?;
        if easy.multi.is_some() || easy.sent > 0 {
            return Err(host("UnityCurl request already started"));
        }
        let flags = a[4].as_i32()? as u32;
        if option(&easy.request.method) != a[1].as_i32()?
            || flags & !(SEND | HEADERS | BODY | FOLLOW) != 0
        {
            return Err(host("invalid UnityCurl options"));
        }
        easy.flags = flags;
        easy.request.headers = headers;
        easy.request.redirect_limit = if flags & FOLLOW != 0 { 32 } else { 0 };
        easy.length = a[3].as_i64()? as u64;
        Ok(None)
    });
    on(vm, e, TY, &["QueueRequest"], 2, true, |e, _, a| {
        let id = a[0].as_native_int()?;
        let handles = &mut state(e)?.curl;
        if !handles.multi.contains(&id) {
            return Err(host("released UnityCurl multi handle"));
        }
        let easy = handles.get(&a[1])?;
        if easy.multi.is_some() || easy.status != 0 {
            return Err(host("UnityCurl request already submitted"));
        }
        easy.multi = Some(id);
        easy.request.phase = Phase::Queued;
        Ok(None)
    });
    on(vm, e, TY, &["SendMoreBody"], 4, true, |e, vm, a| {
        state(e)?.curl.get(&a[0])?.send(
            e,
            vm,
            a[1].as_native_int()? as usize,
            a[2].as_i32()? as u32 as usize,
            a[3].as_i32()?,
        )?;
        Ok(None)
    });
    on(vm, e, TY, &["AbortRequest"], 1, true, |e, _, a| {
        let mut store = state(e)?;
        let r = store.curl.get(&a[0])?;
        if r.status < 5 {
            // AbortRequest sets a flag. The transfer pump reports the cancellation.
            r.abort_requested = true;
        }
        Ok(None)
    });
    on(vm, e, TY, &["DestroyEasyHandle"], 1, true, |e, vm, a| {
        let req = state(e)?
            .curl
            .easy
            .remove(&a[0].as_native_int()?)
            .ok_or_else(|| host("released UnityCurl easy handle"))?;
        req.release(e, vm)?;
        Ok(None)
    });
    for method in [
        "GetRequestStatus",
        "GetRequestErrorCode",
        "GetRequestStatusCode",
    ] {
        on(vm, e, TY, &[method], 1, true, move |e, _, a| {
            let mut store = state(e)?;
            let r = store.curl.get(&a[0])?;
            Ok(Some(Value::I32(match method {
                "GetRequestStatus" => r.status,
                "GetRequestErrorCode" => r.error,
                _ => r.request.status as i32,
            })))
        });
    }
    on(vm, e, TY, &["GetDownloadSize"], 3, true, |e, vm, a| {
        let mut store = state(e)?;
        let r = store.curl.get(&a[0])?;
        put(vm, &a[1], Value::I64(r.request.downloaded as i64))?;
        put(vm, &a[2], Value::I64(r.expected as i64))?;
        Ok(None)
    });
    on(vm, e, TY, &["GetResponseHeader"], 3, true, |e, vm, a| {
        let mut store = state(e)?;
        let r = store.curl.get(&a[0])?;
        let (addr, len) = r
            .lines
            .get(a[1].as_i32()? as usize)
            .map_or((0, 0), |(buf, len)| (buf.address(), *len));
        put(vm, &a[2], Value::I32(len as i32))?;
        Ok(Some(Value::NativeInt(addr as isize)))
    });
    on(vm, e, TY, &["GetMoreBody"], 2, true, |e, vm, a| {
        let mut store = state(e)?;
        let r = store.curl.get(&a[0])?;
        let data = r.body.front().map(Vec::as_slice).unwrap_or_default();
        put(vm, &a[1], Value::I32(data.len() as i32))?;
        let addr = if data.is_empty() {
            0
        } else {
            collections::persistent_bytes(e, vm, data)?
        };
        r.body.pop_front();
        Ok(Some(Value::NativeInt(addr as isize)))
    });
}
#[cfg(test)]
mod tests;
