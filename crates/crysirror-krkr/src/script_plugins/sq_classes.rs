// SPDX-License-Identifier: MPL-2.0
//! KiriKiri2 dec49af9 squirrel/sqtjsobj.cpp. Class lookup, construction
//! and member dispatch stay on the TJS owner. Only copied slots enter SQ.
use super::*;
use crysirror_squirrel::Argument;
use crysirror_tjs2::runtime::Closure;

pub(super) const CONSTRUCTOR: u32 = 1 << 31;

fn retain(rt: &mut Rt, v: V, bases: Vec<H>) -> Result<u32> {
    let state = &mut rt.host_mut().scripts;
    if state.sq_exports.len() >= 4096 || state.next_export >= CONSTRUCTOR - 1 {
        return Err(err("Squirrel receiver limit"));
    }
    state.next_export += 1;
    let id = state.next_export;
    state.sq_exports.insert(id, v);
    state.sq_classes.insert(id, bases);
    Ok(id)
}
fn lookup(rt: &mut Rt, path: &str) -> Result<H> {
    let mut object = rt.global_handle();
    if path.len() > 1024 || path.split('.').count() > 32 {
        return Err(err("TJS class path limit"));
    }
    for key in path.split('.') {
        object = rt
            .resolve_object_member(object, key)?
            .object_handle()
            .ok_or_else(|| err("missing TJS class"))?;
    }
    if !rt.object_is_callable(object) {
        return Err(err("expected TJS constructor"));
    }
    Ok(object)
}
pub(super) fn dispatch(rt: &mut Rt, ticket: u32, args: Vec<Export>) -> Result<Argument<'static>> {
    if args.len() > 64 {
        return Err(err("TJS argument limit"));
    }
    if ticket == 0 {
        let bases = args
            .iter()
            .map(|a| lookup(rt, a.as_str().ok_or_else(TjsError::invalid_param)?))
            .collect::<Result<Vec<_>>>()?;
        let primary = *bases.first().ok_or_else(TjsError::bad_param_count)?;
        let constructor = retain(rt, V::Object(primary), bases)? | CONSTRUCTOR;
        return Ok(Argument::Class {
            constructor,
            helpers: vec![("tjsIsValid", false), ("tjsOverride", true)],
        });
    }
    let id = ticket & !CONSTRUCTOR;
    let object = rt
        .host()
        .scripts
        .sq_exports
        .get(&id)
        .and_then(V::object_handle)
        .filter(|&h| rt.object_valid(h));
    let op = args.first().and_then(Export::as_str).unwrap_or_default();
    if ticket == id && op == "tjsIsValid" {
        return Ok(Argument::Owned(Value::Bool(
            object.is_some() && rt.host().scripts.sq_classes.contains_key(&id),
        )));
    }
    let h = object.ok_or_else(|| err("expired TJS instance"))?;
    let bases = rt
        .host()
        .scripts
        .sq_classes
        .get(&id)
        .cloned()
        .ok_or_else(|| err("expired TJS class"))?;
    if ticket != id {
        let params = args
            .into_iter()
            .map(|v| sq_value(rt, v))
            .collect::<Result<_>>()?;
        let instance = rt.construct(V::Object(h), params)?;
        let handle = instance
            .object_handle()
            .ok_or_else(|| err("missing TJS instance"))?;
        let mut fields = std::collections::BTreeSet::new();
        for &class in bases.iter().chain([&handle]) {
            for (key, _) in rt.object_members(class) {
                fields.insert(key);
                if fields.len() > 4096 {
                    return Err(err("TJS member limit"));
                }
            }
        }
        let ticket = retain(rt, instance, bases)?;
        rt.host_mut().scripts.sq_receivers.insert(handle.0, ticket);
        bind_guest(rt, handle, ticket);
        return Ok(Argument::Instance {
            ticket,
            fields: fields.into_iter().collect(),
        });
    }
    let key = args
        .get(1)
        .and_then(Export::as_str)
        .ok_or_else(TjsError::invalid_param)?;
    let value = match op {
        "get" => {
            let mut v = rt.resolve_object_member(h, key)?;
            if matches!(v, V::Void) && !rt.has_object_member(h, key) {
                for base in bases {
                    if rt.has_object_member(base, key) {
                        v = rt.object_member(base, key);
                        break;
                    }
                }
            }
            if let Some(f) = v.object_handle().filter(|&f| rt.object_is_callable(f)) {
                v = V::Closure(Closure::new(f, Some(h)));
            }
            v
        }
        "set" | "tjsOverride" => {
            let value = sq_value(
                rt,
                args.get(2).cloned().ok_or_else(TjsError::bad_param_count)?,
            )?;
            if op == "tjsOverride" {
                rt.set_object_member(h, key, value);
                V::Void
            } else {
                rt.put_object_member(h, key, value.clone())?;
                value
            }
        }
        _ => return Err(err("invalid TJS member operation")),
    };
    bindings::argument(rt, &value, 0, &mut 16384)
}

fn bind_guest(rt: &mut Rt, h: H, ticket: u32) {
    rt.register_object_native(h, "callSQ", move |rt: &mut Rt, _, a: Vec<V>| {
        let key = input(rt, &a, false)?;
        let value = bindings::enter(rt, |vm| vm.receiver_slot_export(ticket, &key))
            .map_err(err)?
            .ok_or_else(|| err("missing Squirrel method"))?;
        let Export::Function(id) = value else {
            return Err(err("expected Squirrel method"));
        };
        sq_invoke(rt, Callable::Closure(id), &a[1..])
    });
    rt.register_object_native(h, "missing", move |rt: &mut Rt, _, a: Vec<V>| {
        let [write, key, slot] = a.as_slice() else {
            return Err(TjsError::bad_param_count());
        };
        if rt.host().scripts.sq_busy {
            return Ok(V::Integer(0));
        }
        let name = key.to_tjs_string()?;
        let tmp = rt.alloc_ordinary_object();
        rt.set_object_member(tmp, "result", slot.clone());
        let found = if write.is_truthy() {
            let v = rt.resolve_object_member(tmp, "result")?;
            let arg = bindings::argument(rt, &v, 0, &mut 16384)?;
            bindings::enter(rt, |vm| vm.put_receiver_slot(ticket, &name, &arg)).map_err(err)?
        } else if let Some(data) =
            bindings::enter(rt, |vm| vm.receiver_slot_export(ticket, &name)).map_err(err)?
        {
            let v = sq_value(rt, data)?;
            rt.put_object_member(tmp, "result", v)?;
            true
        } else {
            false
        };
        Ok(V::Integer(found.into()))
    });
    rt.set_object_call_missing(h, "missing");
}
