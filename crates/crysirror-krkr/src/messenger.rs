// SPDX-License-Identifier: MPL-2.0
//! wamsoft/messenger 8045e2556a24 and msgreceiver 4a17aea4333e.
//! Transport is limited to managed Windows in the current VM. No process
//! enumeration, external handles or native callback pointers.
use crate::natives::{Rt, has_member, object_arg, this_of};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use std::collections::{BTreeMap, VecDeque};
#[derive(Default)]
pub(crate) struct State {
    ids: BTreeMap<usize, i64>,
    next: i64,
    posted: VecDeque<(H, String, i64, i64)>,
    depth: usize,
}
impl State {
    pub(crate) fn invalidate(&mut self, h: H) {
        self.ids.remove(&h.0);
        self.posted.retain(|p| p.0 != h);
    }
}
pub(crate) fn id(rt: &mut Rt, h: H) -> i64 {
    let s = &mut rt.host_mut().messenger;
    *s.ids.entry(h.0).or_insert_with(|| {
        s.next += 1;
        s.next
    })
}
fn window(rt: &Rt, t: Option<H>) -> Result<H> {
    let h = this_of(rt, t, "Window")?;
    if !rt.host().windows.contains_key(&h.0) {
        return Err(TjsError::runtime("Window not constructed"));
    }
    Ok(h)
}
fn key(msg: &V) -> Result<String> {
    Ok(match msg {
        V::String(s) if !s.is_empty() && s.len() <= 255 => format!("__msg_s_{}", s.to_lowercase()),
        V::String(_) => return Err(TjsError::runtime("invalid registered message name")),
        _ => format!("__msg_i_{}", msg.to_integer()? as u32),
    })
}
fn enabled(rt: &Rt, h: H) -> bool {
    rt.object_member(h, "__messageEnable").is_truthy()
}
fn store(rt: &mut Rt, h: H, key: &str) -> Result<()> {
    if key.is_empty() {
        return Ok(());
    }
    if key.len() > 128 || key.contains(['/', '\\', '\0', ':']) {
        return Err(TjsError::runtime("invalid window key"));
    }
    let exe = rt.host().executable.as_deref().unwrap_or("crysirror");
    let path = format!("file://./{exe}.{key}");
    let data = id(rt, h).to_string();
    crate::binary_stream::commit(rt, &path, data.as_bytes())
}
fn receive(rt: &mut Rt, h: H, key: &str, w: i64, l: i64) -> Result<()> {
    if rt.object_valid(h) && let Some(msg)=key.strip_prefix("__msg_i_").and_then(|s|s.parse().ok()) {
        crate::classic_plugins::trace(rt,h,msg,w,l);
        if crate::classic_plugins::tray_message(rt,h,msg,l)? { return Ok(()) }
    }
    if !rt.object_valid(h) || !enabled(rt, h) {
        return Ok(());
    }
    let Some(array) = rt.object_member(h, key).object_handle() else {
        return Ok(());
    };
    let Some([proc, data]) = rt.array_elements(array) else {
        return Ok(());
    };
    let args = vec![data.clone(), V::Integer(w), V::Integer(l)];
    match proc.clone() {
        V::String(name) => rt.call_object_method(h, &name, args)?,
        proc => rt.call_function(proc, args)?,
    };
    Ok(())
}
pub(crate) fn poll(rt: &mut Rt) -> Result<()> {
    // Messages posted by a receiver are deferred until the next owner step.
    for _ in 0..rt.host().messenger.posted.len().min(128) {
        let Some((h, key, w, l)) = rt.host_mut().messenger.posted.pop_front() else {
            break;
        };
        receive(rt, h, &key, w, l)?;
    }
    Ok(())
}
fn send(rt: &mut Rt, h: H, name: &str, a: &[V]) -> Result<V> {
    let direct = name.ends_with("Direct");
    let user = name.contains("User");
    let offset = usize::from(direct);
    if a.len() < offset + if user { 3 } else { 2 } {
        return Err(TjsError::bad_param_count());
    }
    let targets: Vec<H> = if direct {
        let target = a[0].to_integer()?;
        rt.host()
            .messenger
            .ids
            .iter()
            .filter_map(|(&x, &token)| (token == target).then_some(H(x)))
            .collect()
    } else {
        rt.host()
            .windows
            .keys()
            .filter(|&&x| x != h.0)
            .copied()
            .map(H)
            .collect()
    };
    let a = &a[offset..];
    if user {
        let (key, w, l) = (key(&a[0])?, a[1].to_integer()?, a[2].to_integer()?);
        if name.starts_with("post") {
            let queue = &mut rt.host_mut().messenger.posted;
            if queue.len() + targets.len() > 1024 {
                return Err(TjsError::runtime("window message queue full"));
            }
            queue.extend(targets.into_iter().map(|t| (t, key.clone(), w, l)));
        } else {
            for t in targets {
                receive(rt, t, &key, w, l)?;
            }
        }
    } else {
        let (key, message) = (a[0].to_tjs_string()?, a[1].to_tjs_string()?);
        for t in targets {
            if rt.object_valid(t) { crate::classic_plugins::trace(rt,t,0x4a,0,0); }
            if rt.object_valid(t) && enabled(rt, t) && has_member(rt, t, "onMessageReceived") {
                rt.call_object_method(
                    t,
                    "onMessageReceived",
                    vec![V::String(key.clone()), V::String(message.clone())],
                )?;
            }
            if rt.object_valid(t)
                && rt.object_member(t, "__wmr").is_truthy()
                && has_member(rt, t, "onCopyData")
            {
                rt.call_object_method(t, "onCopyData", vec![V::String(message.clone())])?;
            }
        }
    }
    Ok(V::Void)
}
pub(crate) fn install_receiver(rt: &mut Rt) {
    for name in ["wmrStart", "wmrStop"] {
        rt.register_global_native(name, move |rt: &mut Rt, _, a: Vec<V>| {
            let h = window(rt, a.first().and_then(object_arg))?;
            if name == "wmrStart" {
                store(rt, h, "HWND")?;
            }
            rt.set_object_member(h, "__wmr", V::Integer((name == "wmrStart").into()));
            Ok(V::Void)
        });
    }
}
pub(crate) fn install(rt: &mut Rt) -> Result<()> {
    let class = rt
        .global_member("Window")
        .object_handle()
        .ok_or_else(|| TjsError::runtime("Window missing"))?;
    for (name, v) in [("wrmRegister", 0), ("wrmUnregister", 1)] {
        rt.set_global_member(name, V::Integer(v));
    }
    rt.register_object_native_property(
        class,
        "messageEnable",
        |rt, t| Ok(V::Integer(enabled(rt, window(rt, t)?).into())),
        |rt, t, v| {
            let h = window(rt, t)?;
            if v.is_truthy()
                && !enabled(rt, h)
                && let V::String(key) = rt.object_member(h, "__storeHWND")
            {
                store(rt, h, &key)?
            }
            rt.set_object_member(h, "__messageEnable", V::Integer(v.is_truthy().into()));
            Ok(())
        },
    );
    rt.register_object_native_property(
        class,
        "storeHWND",
        |rt, t| {
            Ok(match rt.object_member(window(rt, t)?, "__storeHWND") {
                V::Void => V::String(String::new()),
                v => v,
            })
        },
        |rt, t, v| {
            let h = window(rt, t)?;
            let key = v.to_tjs_string()?;
            if enabled(rt, h) {
                store(rt, h, &key)?
            }
            rt.set_object_member(h, "__storeHWND", V::String(key));
            Ok(())
        },
    );
    rt.register_object_native(
        class,
        "registerUserMessageReceiver",
        |rt: &mut Rt, t, a: Vec<V>| {
            let h = window(rt, t)?;
            let [mode, msg, ..] = a.as_slice() else {
                return Err(TjsError::bad_param_count());
            };
            let key = key(msg)?;
            match mode.to_integer()? {
                0 => {
                    if a.len() < 4 {
                        return Err(TjsError::bad_param_count());
                    }
                    if !matches!(a[2], V::String(_) | V::Object(_) | V::Closure(_)) {
                        return Err(TjsError::runtime("expected TJS message receiver"));
                    }
                    let pair = rt.alloc_array_object(a[2..4].to_vec());
                    rt.set_object_member(h, key, V::Object(pair));
                }
                1 => {
                    rt.delete_object_member(h, &key);
                }
                _ => return Err(TjsError::runtime("invalid registration mode")),
            }
            Ok(V::Void)
        },
    );
    for name in [
        "sendUserMessage",
        "sendUserMessageDirect",
        "postUserMessage",
        "postUserMessageDirect",
        "sendMessage",
        "sendMessageDirect",
    ] {
        rt.register_object_native(class, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let h = window(rt, t)?;
            if rt.host().messenger.depth >= 16 {
                return Err(TjsError::runtime("recursive window messages"));
            }
            rt.host_mut().messenger.depth += 1;
            let result = send(rt, h, name, &a);
            rt.host_mut().messenger.depth -= 1;
            result
        });
    }
    Ok(())
}
