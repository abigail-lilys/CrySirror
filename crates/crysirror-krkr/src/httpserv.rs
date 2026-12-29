// SPDX-License-Identifier: MPL-2.0
//! wamsoft/httpserv d030847de3c5b74cc61ef4ea56efea27793999db,
//! main.cpp, serv.cpp and manual.tjs. The VM owns only callback dispatch.
use crate::natives::{Rt, this_of};
use crysirror_core::service::{
    LocalHttpRequest, LocalHttpResponse, LoopbackHttpGrant, LoopbackHttpServer,
};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use encoding_rs::Encoding;
use std::{collections::BTreeMap, sync::Arc};
#[derive(Default)]
pub(crate) struct State {
    pub(crate) grant: Option<Arc<dyn LoopbackHttpGrant>>,
    servers: BTreeMap<usize, Server>,
}
impl State {
    pub(crate) fn invalidate(&mut self, h: H) {
        self.servers.remove(&h.0);
    }
}
struct Server {
    requested: u16,
    port: u16,
    timeout: u32,
    cp: i64,
    generation: u64,
    listener: Option<Box<dyn LoopbackHttpServer>>,
}
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("SimpleHTTPServer: {e}"))
}
fn encoding(cp: i64) -> Result<&'static Encoding> {
    Ok(match cp {
        65001 => encoding_rs::UTF_8,
        0 | 1 | 932 => encoding_rs::SHIFT_JIS,
        20932 | 51932 => encoding_rs::EUC_JP,
        50220 => encoding_rs::ISO_2022_JP,
        _ => return Err(err("unsupported code page")),
    })
}
fn server(rt: &mut Rt, t: Option<H>) -> Result<&mut Server> {
    let h = this_of(rt, t, "SimpleHTTPServer")?;
    rt.host_mut()
        .httpserv
        .servers
        .get_mut(&h.0)
        .ok_or_else(|| err("invalid instance"))
}
pub(crate) fn install(rt: &mut Rt) {
    let class = rt.alloc_native_constructor(|rt: &mut Rt, t: Option<H>, a: Vec<V>| {
        let h = t
            .map(|h| rt.bound_this(h).unwrap_or(h))
            .filter(|h| *h != rt.global_handle())
            .unwrap_or_else(|| rt.alloc_ordinary_object());
        let num = |i: usize, d: i64| match a.get(i) {
            Some(V::Integer(v)) => *v,
            _ => d,
        };
        let port = u16::try_from(num(0, 0)).map_err(err)?;
        let timeout = u32::try_from(num(1, 10)).map_err(err)?;
        let cp = num(2, 65001);
        encoding(cp)?;
        let servers = &mut rt.host_mut().httpserv.servers;
        if servers.len() >= 8 {
            return Err(err("listener limit"));
        }
        servers.insert(
            h.0,
            Server {
                requested: port,
                port,
                timeout,
                cp,
                generation: 0,
                listener: None,
            },
        );
        rt.add_object_class_info(h, "SimpleHTTPServer");
        for name in ["port", "timeout", "codepage"] {
            rt.register_object_native_property(
                h,
                name,
                move |rt, t| {
                    let s = server(rt, t)?;
                    Ok(V::Integer(match name {
                        "port" => s.port as i64,
                        "timeout" => s.timeout as i64,
                        _ => s.cp,
                    }))
                },
                move |rt, t, v| {
                    if name != "codepage" {
                        return Err(err("read-only property"));
                    }
                    let cp = v.to_integer()?;
                    encoding(cp)?;
                    server(rt, t)?.cp = cp;
                    Ok(())
                },
            );
        }
        rt.register_object_native(h, "start", |rt: &mut Rt, t, _| {
            let grant = rt
                .host()
                .httpserv
                .grant
                .clone()
                .ok_or_else(|| err("loopback HTTP not granted"))?;
            let s = server(rt, t)?;
            s.listener = None;
            s.generation = s.generation.wrapping_add(1);
            let listener = grant.listen(s.requested, s.timeout).map_err(err)?;
            s.port = listener.port();
            s.listener = Some(listener);
            Ok(V::Integer(s.port as i64))
        });
        rt.register_object_native(h, "stop", |rt: &mut Rt, t, _| {
            server(rt, t)?.listener = None;
            Ok(V::Void)
        });
        Ok(V::Object(h))
    });
    rt.add_object_class_info(class, "SimpleHTTPServer");
    for (key, value) in [
        ("cpACP", 0),
        ("cpOEM", 1),
        ("cpUTF8", 65001),
        ("cpSJIS", 932),
        ("cpEUC", 20932),
        ("cpJIS", 50220),
    ] {
        rt.set_object_member(class, key, V::Integer(value));
    }
    rt.set_global_member("SimpleHTTPServer", V::Object(class));
}
fn response(status: u16, body: Vec<u8>) -> LocalHttpResponse {
    LocalHttpResponse {
        status,
        body,
        content_type: "text/plain; charset=utf-8".into(),
        redirect: String::new(),
    }
}
fn handle(rt: &mut Rt, h: H, req: LocalHttpRequest, cp: i64) -> Result<LocalHttpResponse> {
    let enc = encoding(cp)?;
    let decode = |b: &[u8]| enc.decode(b).0.into_owned();
    let arg = rt.alloc_dictionary_object();
    let header = rt.alloc_dictionary_object();
    let form = rt.alloc_dictionary_object();
    for (key, value) in req.headers {
        rt.set_object_member(header, key, V::String(decode(&value)));
    }
    for (key, value) in req.form {
        if !key.is_empty() {
            rt.set_object_member(form, decode(&key), V::String(decode(&value)));
        }
    }
    for (key, v) in [
        ("method", req.method),
        ("request", req.uri),
        ("path", decode(&req.path)),
        ("host", req.host),
        ("client", req.client),
    ] {
        rt.set_object_member(arg, key, V::String(v));
    }
    rt.set_object_member(arg, "header", V::Object(header));
    rt.set_object_member(arg, "form", V::Object(form));
    let result = rt
        .call_object_method(h, "onRequest", vec![V::Object(arg)])?
        .object_handle()
        .ok_or_else(|| err("onRequest must return an object"))?;
    let field = |key: &str| rt.object_member(result, key);
    let strval = |key: &str| match field(key) {
        V::Void => Ok(String::new()),
        v => v.to_tjs_string(),
    };
    let mut status = match field("status") {
        V::Void => 200,
        v => u16::try_from(v.to_integer()?).map_err(err)?,
    };
    let content_type = strval("content_type")?;
    let redirect = strval("redirect")?;
    if !redirect.is_empty() && !matches!(status, 301 | 302 | 307) {
        status = 301;
    }
    let body = if rt.has_object_member(result, "text") {
        let enc = content_type
            .split(';')
            .skip(1)
            .filter_map(|p| p.trim().split_once('='))
            .find(|(k, _)| k.eq_ignore_ascii_case("charset"))
            .and_then(|(_, v)| Encoding::for_label(v.trim_matches('"').as_bytes()))
            .unwrap_or(enc);
        enc.encode(&strval("text")?).0.into_owned()
    } else if rt.has_object_member(result, "file") {
        let path = strval("file")?;
        match rt.host().storage()?.read_limited(&path, 8 << 20) {
            Ok(bytes) => bytes.to_vec(),
            Err(_) => return Ok(response(404, b"Not Found".to_vec())),
        }
    } else if rt.has_object_member(result, "binary") {
        match field("binary") {
            V::Octet(b) => b,
            v => v
                .object_handle()
                .and_then(|o| rt.array_elements(o))
                .ok_or_else(|| err("invalid binary data"))?
                .iter()
                .map(|v| v.to_integer().map(|x| x as u8))
                .collect::<Result<Vec<_>>>()?,
        }
    } else if redirect.is_empty() {
        return Ok(response(
            if status == 200 { 500 } else { status },
            format!("{}: {}", strval("error_type")?, strval("error_desc")?).into_bytes(),
        ));
    } else {
        vec![]
    };
    Ok(LocalHttpResponse {
        status,
        content_type,
        redirect,
        body,
    })
}
pub(crate) fn poll(rt: &mut Rt) {
    let ids: Vec<_> = rt.host().httpserv.servers.keys().copied().collect();
    for id in ids {
        let Some(s) = rt.host_mut().httpserv.servers.get_mut(&id) else {
            continue;
        };
        let Some(listener) = &mut s.listener else {
            continue;
        };
        let (generation, cp) = (s.generation, s.cp);
        let req = match listener.poll() {
            Ok(Some(r)) => r,
            Ok(None) => continue,
            Err(e) => {
                s.listener = None;
                rt.host_mut().push_log(format!("httpserv: {e}"));
                continue;
            }
        };
        let suspend = std::mem::replace(&mut rt.host_mut().can_suspend, false);
        let reply = handle(rt, H(id), req, cp).unwrap_or_else(|e| {
            rt.host_mut().push_log(format!("httpserv callback: {e}"));
            response(500, b"Internal Server Error".to_vec())
        });
        rt.host_mut().can_suspend = suspend;
        // A callback can stop, invalidate or restart its own listener.
        if let Some(listener) = rt
            .host_mut()
            .httpserv
            .servers
            .get_mut(&id)
            .filter(|s| s.generation == generation)
            .and_then(|s| s.listener.as_mut())
            && let Err(e) = listener.respond(reply)
        {
            rt.host_mut().push_log(format!("httpserv: {e}"));
        }
    }
}
