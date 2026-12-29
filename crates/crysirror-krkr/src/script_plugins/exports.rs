// SPDX-License-Identifier: MPL-2.0
//! javascript/Main.cpp, tjsobj.cpp and tjsinstance.cpp from krkr2_extra_plugin
//! a2b1f666. Each suspended borrow is available only for its synchronous
//! dispatch. Re-entering either VM reborrows it, never aliases it.
use super::*;
use boa_engine::{
    JsNativeError, JsResult, NativeFunction, object::FunctionObjectBuilder, property::Attribute,
};
use crysirror_tjs2::runtime::Closure;
use scoped_tls_hkt::scoped_thread_local;

scoped_thread_local!(static mut OWNER: Rt);
scoped_thread_local!(static mut REALM: Context);

#[derive(Default)]
pub(super) struct Exports {
    make: Option<JsObject>,
    pub(super) keys: Option<JsObject>,
    pub(super) remove: Option<JsObject>,
    links: BTreeMap<u64, (V, JsObject)>,
    next: u64,
    depth: usize,
}

impl Exports {
    pub(super) fn roots(&self, out: &mut Vec<H>) {
        for (value, _) in self.links.values() {
            out.extend(value.object_handle());
            if let V::Closure(c) = value {
                out.extend(c.this_obj);
            }
        }
    }
    pub(super) fn invalidate(&mut self, h: usize) {
        self.links.retain(|_, (v, _)| {
            v.object_handle() != Some(H(h)) && !matches!(v,V::Closure(c) if c.this_obj==Some(H(h)))
        });
    }
    pub(super) fn original(&self, o: &JsObject) -> Option<V> {
        self.links
            .values()
            .find(|(_, p)| JsObject::equals(o, p))
            .map(|(v, _)| v.clone())
    }
    pub(super) fn ready(&self) -> bool {
        self.make.is_some()
    }
}

pub(super) fn enter<T>(rt: &mut Rt, f: impl FnOnce(&mut Context) -> JsResult<T>) -> Result<T> {
    if rt.host().scripts.exports.depth >= 16 {
        return Err(err("JavaScript bridge recursion limit"));
    }
    rt.host_mut().scripts.exports.depth += 1;
    let result = if let Some(mut cx) = rt.host_mut().scripts.js.take() {
        let result = OWNER.set(rt, || f(&mut cx));
        rt.host_mut().scripts.js = Some(cx);
        result.map_err(err)
    } else if REALM.is_set() {
        OWNER.set(rt, || REALM.with(f)).map_err(err)
    } else {
        Err(err("JavaScript context unavailable"))
    };
    rt.host_mut().scripts.exports.depth -= 1;
    result
}

fn callback(cx: &mut Context, f: impl FnOnce(&mut Rt) -> Result<JsValue>) -> JsResult<JsValue> {
    if !OWNER.is_set() {
        return Err(JsNativeError::error()
            .with_message("expired JavaScript owner")
            .into());
    }
    REALM.set(cx, || {
        OWNER.with(|rt| {
            let old = std::mem::replace(&mut rt.host_mut().can_suspend, false);
            let result = f(rt);
            rt.host_mut().can_suspend = old;
            result.map_err(|e| JsNativeError::error().with_message(e.to_string()).into())
        })
    })
}

pub(super) fn install(rt: &mut Rt) -> Result<()> {
    let keys = enter(rt, |cx| cx.eval(Source::from_bytes("Object.keys")))?.as_callable();
    let remove = enter(rt, |cx| {
        cx.eval(Source::from_bytes("Reflect.deleteProperty"))
    })?
    .as_callable();
    rt.host_mut().scripts.exports.keys = keys;
    rt.host_mut().scripts.exports.remove = remove;
    let factory = enter(rt, |cx| {
        cx.register_global_builtin_callable(
            JsString::from("log"),
            1,
            NativeFunction::from_fn_ptr(|_, a, cx| {
                if let Some(v) = a.first() {
                    let line = v.to_string(cx)?.to_std_string_escaped();
                    return callback(cx, |rt| {
                        rt.host_mut().push_log(line);
                        Ok(JsValue::undefined())
                    });
                }
                Ok(JsValue::undefined())
            }),
        )?;
        cx.eval(Source::from_bytes(include_str!("exports.js")))
    })?
    .as_callable()
    .ok_or_else(|| err("JavaScript export bootstrap"))?;
    rt.host_mut().scripts.exports.make = Some(factory);
    let global = V::Object(rt.global_handle());
    let root = export(rt, &global)?;
    enter(rt, |cx| {
        cx.register_global_property(JsString::from("krkr"), root, Attribute::all())
    })
}

pub(super) fn export(rt: &mut Rt, v: &V) -> Result<JsValue> {
    let h = v
        .object_handle()
        .ok_or_else(|| err("TJS object required"))?;
    if !rt.object_valid(h) {
        return Err(err("invalidated TJS object"));
    }
    let kind = if rt.object_is_callable(h) {
        1
    } else if rt.array_elements(h).is_some() {
        2
    } else {
        0
    };
    let value = if kind == 1 { v.clone() } else { V::Object(h) };
    let state = &mut rt.host_mut().scripts.exports;
    if let Some((_, o)) = state.links.values().find(|(x, _)| x == &value) {
        return Ok(o.clone().into());
    }
    if state.links.len() >= 4096 {
        return Err(err("TJS export budget"));
    }
    let factory = state
        .make
        .clone()
        .ok_or_else(|| err("JavaScript bootstrap not installed"))?;
    state.next = state
        .next
        .checked_add(1)
        .ok_or_else(|| err("TJS export tickets exhausted"))?;
    let ticket = state.next;
    let proxy = enter(rt, |cx| {
        let fun = NativeFunction::from_copy_closure(move |_, args, cx| {
            callback(cx, |rt| dispatch(rt, ticket, args))
        });
        let f = FunctionObjectBuilder::new(cx.realm(), fun).build();
        factory.call(&JsValue::undefined(), &[f.into(), JsValue::from(kind)], cx)
    })?
    .as_object()
    .ok_or_else(|| err("TJS export failed"))?;
    rt.host_mut()
        .scripts
        .exports
        .links
        .insert(ticket, (value, proxy.clone()));
    Ok(proxy.into())
}

fn dispatch(rt: &mut Rt, ticket: u64, a: &[JsValue]) -> Result<JsValue> {
    let string = |i: usize| {
        a.get(i)
            .and_then(JsValue::as_string)
            .map(|s| s.to_std_string_escaped())
            .ok_or_else(|| err("expected string property"))
    };
    let op = string(0)?;
    let value = rt
        .host()
        .scripts
        .exports
        .links
        .get(&ticket)
        .map(|(v, _)| v.clone());
    if op == "valid" {
        return Ok(JsValue::from(value.is_some()));
    }
    let mut value = value.ok_or_else(|| err("invalidated TJS reference"))?;
    let h = value
        .object_handle()
        .ok_or_else(|| err("missing TJS receiver"))?;
    if !rt.object_valid(h) {
        return Err(err("invalidated TJS reference"));
    }
    match op.as_str() {
        "members" => {
            let entries = rt.object_members(h);
            if entries.len() > 16384 {
                return Err(err("TJS class member limit"));
            }
            let mut members = Vec::with_capacity(entries.len());
            for (key, v) in entries {
                let kind = if rt.variant_is_property(&v) {
                    "property"
                } else if v.object_handle().is_some_and(|m| rt.object_is_callable(m)) {
                    "method"
                } else {
                    "field"
                };
                members.push(serde_json::json!([key, kind]));
            }
            enter(rt, |cx| JsValue::from_json(&Value::Array(members), cx))
        }
        "bind" => {
            let receiver = a
                .get(1)
                .and_then(JsValue::as_object)
                .ok_or_else(|| err("TJS class receiver"))?;
            if rt.host().scripts.instances.contains_key(&h.0) || h == rt.global_handle() {
                return Err(err("duplicate TJS receiver"));
            }
            rt.host_mut().scripts.instances.insert(h.0, receiver);
            install_missing(rt, h);
            Ok(JsValue::undefined())
        }
        "invoke" => {
            if !(3..=67).contains(&a.len()) {
                return Err(err("TJS method argument limit"));
            }
            let key = string(1)?;
            let receiver = js_value(rt, a[2].clone(), None)?
                .object_handle()
                .ok_or_else(|| err("TJS method receiver"))?;
            let method = rt
                .object_member(h, &key)
                .object_handle()
                .filter(|m| rt.object_is_callable(*m))
                .ok_or_else(|| err("TJS class method missing"))?;
            let args = a[3..]
                .iter()
                .map(|v| js_value(rt, v.clone(), None))
                .collect::<Result<Vec<_>>>()?;
            let result =
                rt.call_function(V::Closure(Closure::new(method, Some(receiver))), args)?;
            js_arg(rt, &result)
        }
        "call" | "new" => {
            if a.len() < 2 || a.len() > 66 {
                return Err(err("TJS callback argument limit"));
            }
            let args = a[2..]
                .iter()
                .map(|v| js_value(rt, v.clone(), None))
                .collect::<Result<Vec<_>>>()?;
            let result = if op == "new" {
                rt.construct(value, args)?
            } else {
                if matches!(
                    &value,
                    V::Object(_) | V::Closure(Closure { this_obj: None, .. })
                ) && let Some(o) = a[1].as_object()
                    && let Some(bound) = rt
                        .host()
                        .scripts
                        .exports
                        .original(&o)
                        .and_then(|v| v.object_handle())
                {
                    value = V::Closure(Closure::new(h, Some(bound)));
                }
                rt.call_function(value, args)?
            };
            js_arg(rt, &result)
        }
        "get" => {
            let key = string(1)?;
            let mut v = rt.resolve_object_member(h, &key)?;
            if let Some(method) = v.object_handle()
                && rt.object_is_callable(method)
                && !matches!(
                    v,
                    V::Closure(Closure {
                        this_obj: Some(_),
                        ..
                    })
                )
            {
                v = V::Closure(Closure::new(method, Some(h)));
            }
            js_arg(rt, &v)
        }
        "set" | "override" => {
            let key = string(1)?;
            let receiver = a.get(3).and_then(JsValue::as_object);
            let v = js_value(
                rt,
                a.get(2).cloned().ok_or_else(TjsError::bad_param_count)?,
                receiver,
            )?;
            if op == "override" {
                rt.set_object_member(h, key, v);
            } else {
                rt.put_object_member(h, &key, v)?;
            }
            Ok(JsValue::from(true))
        }
        "delete" => Ok(JsValue::from(rt.delete_object_member(h, &string(1)?))),
        "has" => {
            let k = string(1)?;
            let index = rt
                .array_elements(h)
                .is_some_and(|a| k.parse::<usize>().is_ok_and(|i| i < a.len()));
            Ok(JsValue::from(index || rt.has_object_member(h, &k)))
        }
        "keys" => {
            let keys: Vec<_> = rt.object_members(h).into_iter().map(|(k, _)| k).collect();
            if keys.len() > 16384 {
                return Err(err("TJS enumeration budget"));
            }
            let list = Value::Array(keys.into_iter().map(Value::String).collect());
            enter(rt, |cx| JsValue::from_json(&list, cx))
        }
        _ => Err(err("unknown TJS dispatch")),
    }
}
