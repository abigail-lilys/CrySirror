// SPDX-License-Identifier: MPL-2.0
//! krkr2_extra_plugin a2b1f666, xmlhttprequest/Main.cpp. Ready-state
//! notifications are drained by the caller, never on the transport thread.
use super::*;

pub(crate) fn install(rt: &mut Rt) {
    if rt.global_member("XMLHttpRequest").object_handle().is_some() {
        return;
    }
    let class = rt.alloc_native_constructor(|rt: &mut Rt, this: Option<ObjectHandle>, _| {
        let h = this
            .map(|x| rt.bound_this(x).unwrap_or(x))
            .filter(|x| *x != rt.global_handle())
            .unwrap_or_else(|| rt.alloc_ordinary_object());
        rt.add_object_class_info(h, "XMLHttpRequest");
        attach(rt, h, false);
        Ok(Variant::Object(h))
    });
    rt.add_object_class_info(class, "XMLHttpRequest");
    rt.set_global_member("XMLHttpRequest", Variant::Object(class));
}

pub(crate) fn attach(rt: &mut Rt, h: ObjectHandle, ole: bool) {
    members(rt, h, ole);
    rt.host_mut().http.requests.insert(
        h.0,
        Request {
            xhr_async: Some(true),
            ..Default::default()
        },
    );
}
fn invalid() -> TjsError {
    TjsError::runtime("INVALID_STATE_ERR")
}
fn string(v: &Variant) -> Result<String> {
    if let Variant::String(s) = v {
        Ok(s.clone())
    } else {
        Err(TjsError::runtime("invalid parameter type"))
    }
}
fn members(rt: &mut Rt, h: ObjectHandle, ole: bool) {
    rt.register_object_native_with_arg_count(
        h,
        "open",
        NativeArgCount::AtLeast(2),
        |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = instance(rt, t, "XMLHttpRequest.open")?;
            let method = match string(&a[0])?.as_str() {
                "GET" => HttpMethod::Get,
                "POST" => HttpMethod::Post,
                _ => return Err(TjsError::runtime("SYNTAX_ERR (Wrong method)")),
            };
            let url = string(&a[1])?;
            if !url.starts_with("http://") && !url.starts_with("https://") {
                return Err(TjsError::runtime("Wrong URL"));
            }
            let asynchronous = a
                .get(2)
                .is_none_or(|v| matches!(v, Variant::Void) || v.is_truthy());
            let mut headers = Vec::new();
            if let Some(user) = a.get(3).filter(|v| !matches!(v, Variant::Void)) {
                use base64::Engine as _;
                let pass = a
                    .get(4)
                    .filter(|v| !matches!(v, Variant::Void))
                    .map(string)
                    .transpose()?
                    .unwrap_or_default();
                let auth = base64::engine::general_purpose::STANDARD
                    .encode(format!("{}:{pass}", string(user)?));
                headers.push(("Authorization".to_owned(), format!("Basic {auth}")));
            }
            *request(rt, h) = Request {
                method: Some(method),
                url,
                headers,
                xhr_async: Some(asynchronous),
                ..Default::default()
            };
            set_state(rt, h, OPEN);
            Ok(Variant::Void)
        },
    );
    rt.register_object_native_with_arg_count(
        h,
        "setRequestHeader",
        NativeArgCount::AtLeast(2),
        |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = instance(rt, t, "XMLHttpRequest.setRequestHeader")?;
            let r = request(rt, h);
            if r.ready_state != OPEN {
                return Err(invalid());
            }
            let (name, value) = (string(&a[0])?, string(&a[1])?);
            if name.is_empty()
                || !name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c))
                || value.bytes().any(|c| c.is_ascii_control() && c != b'\t')
            {
                return Err(TjsError::runtime("SYNTAX_ERR"));
            }
            r.headers.retain(|(n, _)| !n.eq_ignore_ascii_case(&name));
            if r.headers.len() >= 64 {
                return Err(TjsError::runtime("too many request headers"));
            }
            r.headers.push((name, value));
            Ok(Variant::Void)
        },
    );
    rt.register_object_native(h, "send", move |rt: &mut Rt, t, mut a: Vec<Variant>| {
        let h = instance(rt, t, "XMLHttpRequest.send")?;
        let r = request(rt, h);
        if !r.sync_waiting && r.ready_state != OPEN {
            return Err(invalid());
        }
        if ole && let Some(Variant::String(text)) = a.first() {
            a[0] = Variant::Octet(text.as_bytes().to_vec());
        }
        if !matches!(a.first(), None | Some(Variant::Void | Variant::Octet(_))) {
            return Err(TjsError::runtime("expected octet data"));
        }
        let sync = r.xhr_async == Some(false);
        a.truncate(1);
        send(rt, t, a, false, sync)?;
        Ok(Variant::Void)
    });
    rt.register_object_native(h, "abort", |rt: &mut Rt, t, _| {
        let h = instance(rt, t, "XMLHttpRequest.abort")?;
        *request(rt, h) = Request {
            xhr_async: Some(true),
            ..Default::default()
        };
        Ok(Variant::Void)
    });
    rt.register_object_native(h, "executeCallback", |rt: &mut Rt, t, _| {
        let h = instance(rt, t, "XMLHttpRequest.executeCallback")?;
        let count = std::mem::take(&mut request(rt, h).pending_callbacks);
        for _ in 0..count {
            if !rt.object_valid(h) {
                break;
            }
            rt.call_object_method(h, "onreadystatechange", vec![Variant::Object(h)])?;
        }
        Ok(Variant::Void)
    });
    rt.register_object_native_with_arg_count(
        h,
        "getResponseHeader",
        NativeArgCount::AtLeast(1),
        |rt: &mut Rt, t, a: Vec<Variant>| {
            let h = instance(rt, t, "XMLHttpRequest.getResponseHeader")?;
            let r = request(rt, h);
            if r.ready_state < RECEIVING {
                return Err(invalid());
            }
            let key = string(&a[0])?;
            Ok(r.response_headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&key))
                .map_or(Variant::Void, |(_, v)| Variant::String(v.clone())))
        },
    );
    rt.register_object_native(h, "printRequestHeaders", |rt: &mut Rt, t, _| {
        let h = instance(rt, t, "XMLHttpRequest.printRequestHeaders")?;
        let names = request(rt, h)
            .headers
            .iter()
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        rt.host_mut()
            .push_log(format!("XMLHttpRequest headers: {names}"));
        Ok(Variant::Void)
    });
    let mut properties = vec!["readyState", "status", "statusText", "responseText"];
    if ole {
        properties.push("responseBody");
    }
    for name in properties {
        rt.register_object_native_property(
            h,
            name,
            move |rt, t| {
                let h = instance(rt, t, name)?;
                let r = request(rt, h);
                if name != "readyState" && r.ready_state < RECEIVING {
                    return Err(invalid());
                }
                Ok(match name {
                    "readyState" => Variant::Integer(r.ready_state),
                    "status" => Variant::Integer(r.status),
                    "statusText" => Variant::String(r.status_text.clone()),
                    "responseText" if ole => Variant::String(super::decode(&r.output, &r.encoding)),
                    _ => Variant::Octet(r.output.clone()),
                })
            },
            move |_, _, _| Err(TjsError::runtime(format!("{name} read-only"))),
        );
    }
}
