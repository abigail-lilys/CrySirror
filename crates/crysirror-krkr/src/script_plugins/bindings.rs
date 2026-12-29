// SPDX-License-Identifier: MPL-2.0
//! krkr2_extra_plugin a2b1f666 squirrel/Main.cpp. Only the executing
//! interpreter may borrow this TJS owner, and only for synchronous calls.
use super::*;
use crysirror_squirrel::Argument;
use scoped_tls_hkt::scoped_thread_local;

scoped_thread_local!(static mut OWNER: Rt);

pub(super) fn dispatch(ticket: u32, args_in: Vec<Export>) -> anyhow::Result<Argument<'static>> {
    anyhow::ensure!(OWNER.is_set(), "Squirrel callback outside a TJS call");
    OWNER.with(|rt| {
        let old = std::mem::replace(&mut rt.host_mut().can_suspend, false);
        let result = (|| -> Result<Argument<'static>> {
            if ticket == 0
                || ticket & sq_classes::CONSTRUCTOR != 0
                || rt.host().scripts.sq_classes.contains_key(&ticket)
                || !rt.host().scripts.sq_exports.contains_key(&ticket)
            {
                return sq_classes::dispatch(rt, ticket, args_in);
            }
            let f = rt
                .host()
                .scripts
                .sq_exports
                .get(&ticket)
                .cloned()
                .ok_or_else(|| err("expired TJS callback"))?;
            let params = args_in
                .into_iter()
                .map(|x| sq_value(rt, x))
                .collect::<Result<Vec<_>>>()?;
            let v = rt.call_function(f, params)?;
            argument(rt, &v, 0, &mut 16384)
        })();
        rt.host_mut().can_suspend = old;
        result.map_err(|e| anyhow::anyhow!("{e}"))
    })
}

pub(super) fn enter<T>(
    rt: &mut Rt,
    f: impl FnOnce(&mut Interpreter) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let state = &mut rt.host_mut().scripts;
    let mut vm = state
        .sq
        .take()
        .ok_or_else(|| anyhow::anyhow!("recursive Squirrel call"))?;
    state.sq_busy = true;
    let result = OWNER.set(rt, || f(&mut vm));
    let state = &mut rt.host_mut().scripts;
    state.sq_busy = false;
    for ticket in state.released_receivers.drain(..) {
        vm.release_receiver(ticket);
    }
    for id in state.retired.drain(..) {
        let _ = vm.cancel(id);
    }
    state.sq = Some(vm);
    result
}

pub(super) fn argument(
    rt: &mut Rt,
    v: &V,
    depth: u32,
    left: &mut usize,
) -> Result<Argument<'static>> {
    if depth >= 16 || *left == 0 {
        return Err(err("Squirrel argument size or nesting limit"));
    }
    *left -= 1;
    let Some(h) = v.object_handle() else {
        return Ok(Argument::Owned(
            args(rt, std::slice::from_ref(v))?.remove(0),
        ));
    };
    if let Some(&ticket) = rt.host().scripts.sq_receivers.get(&h.0) {
        return Ok(Argument::Receiver(ticket));
    }
    if rt.object_is_callable(h) {
        let state = &mut rt.host_mut().scripts;
        let slot = if let Some(id) = state.sq_functions.get(&h.0) {
            Argument::Closure(*id)
        } else if let Some((&id, _)) = state.sq_exports.iter().find(|(_, f)| f.discern_eq(v)) {
            Argument::Host(id)
        } else {
            if state.sq_exports.len() >= 4096 {
                return Err(err("Squirrel host callback limit"));
            }
            state.next_export = state
                .next_export
                .checked_add(1)
                .filter(|n| *n <= i32::MAX as u32)
                .ok_or_else(|| err("Squirrel callback serial exhausted"))?;
            state.sq_exports.insert(state.next_export, v.clone());
            Argument::Host(state.next_export)
        };
        return Ok(slot);
    }
    if let Some(items) = rt.array_elements(h) {
        if items.len() > 4096 {
            return Err(err("Squirrel array limit"));
        }
        let items = items.to_vec();
        return Ok(Argument::List(
            items
                .iter()
                .map(|v| argument(rt, v, depth + 1, left))
                .collect::<Result<_>>()?,
        ));
    }
    let items = rt.object_members(h);
    if items.len() > 4096 {
        return Err(err("Squirrel table limit"));
    }
    let mut fields = Vec::with_capacity(items.len());
    for (key, value) in items {
        let bound = match value {
            V::Object(f) if rt.object_is_callable(f) => {
                V::Closure(crysirror_tjs2::runtime::Closure::new(f, Some(h)))
            }
            V::Closure(c) if c.this_obj.is_none() => {
                V::Closure(crysirror_tjs2::runtime::Closure::new(c.object, Some(h)))
            }
            other => other,
        };
        fields.push((key, argument(rt, &bound, depth + 1, left)?));
    }
    Ok(Argument::Table(fields))
}
pub(super) fn arguments(
    rt: &mut Rt,
    a: &[V],
    fork: bool,
) -> Result<(Vec<Argument<'static>>, Vec<i64>)> {
    if rt.host().scripts.sq_busy {
        return Err(err("recursive Squirrel call"));
    }
    if a.len() > 64 {
        return Err(err("Squirrel argument limit"));
    }
    let mut left = 16384;
    let mut values = Vec::with_capacity(a.len());
    let mut deps = Vec::new();
    for v in a {
        if fork
            && let Some(h) = v.object_handle()
            && let Some(job) = rt.host().scripts.jobs.iter().find(|j| j.owner == h.0)
        {
            deps.push(job.ticket);
            values.push(Argument::Owned(
                serde_json::json!({"__krkr_thread":job.ticket}),
            ));
        } else {
            values.push(argument(rt, v, 0, &mut left)?);
        }
    }
    Ok((values, deps))
}

pub(super) fn install(rt: &mut Rt, scripts: H) {
    for name in ["compileSQ", "compileStorageSQ"] {
        rt.register_object_native(scripts, name, move |rt: &mut Rt, _, a: Vec<V>| {
            let src = input(rt, &a, name == "compileStorageSQ")?;
            let dest = a
                .get(1)
                .ok_or_else(TjsError::bad_param_count)?
                .to_tjs_string()?;
            let endian = a.get(2).map(V::to_integer).transpose()?.unwrap_or_default();
            let big_endian = match endian {
                0 => cfg!(target_endian = "big"),
                1 => false,
                2 => true,
                _ => return Err(err("invalid Squirrel byte order")),
            };
            let bytes = rt
                .host_mut()
                .scripts
                .sq
                .as_mut()
                .ok_or_else(|| err("recursive compileSQ"))?
                .bytecode_224(&src, big_endian)
                .map_err(err)?;
            crate::binary_stream::commit(rt, &dest, &bytes)?;
            Ok(V::Void)
        });
    }
    for class_name in ["SQFunction", "SQContinuous"] {
        let class = rt.alloc_native_constructor(move |rt: &mut Rt, _, a: Vec<V>| {
            let name = input(rt, &a, false)?;
            let id = rt
                .host_mut()
                .scripts
                .sq
                .as_mut()
                .ok_or_else(|| err("recursive Squirrel constructor"))?
                .resolve(&name)
                .map_err(err)?;
            let h = rt.alloc_ordinary_object();
            rt.add_object_class_info(h, class_name);
            if class_name == "SQFunction" {
                rt.register_object_native(h, "call", move |rt: &mut Rt, _, a: Vec<V>| {
                    sq_invoke(rt, Callable::Closure(id), &a)
                });
            } else {
                for op in ["start", "stop"] {
                    rt.register_object_native(h, op, move |rt: &mut Rt, _, _| {
                        let state = &mut rt.host_mut().scripts;
                        state.continuous.retain(|(owner, _, _)| *owner != h);
                        if op == "start" {
                            state.next_hook = state
                                .next_hook
                                .checked_add(1)
                                .ok_or_else(|| err("SQContinuous serial exhausted"))?;
                            state.continuous.push((h, id, state.next_hook));
                        }
                        Ok(V::Void)
                    });
                }
            }
            Ok(V::Object(h))
        });
        rt.add_object_class_info(class, class_name);
        rt.set_global_member(class_name, V::Object(class));
    }
}

pub(crate) fn tick(rt: &mut Rt, now: i64) -> Result<()> {
    let hooks = rt.host().scripts.continuous.clone();
    for hook @ (_, id, _) in hooks {
        if !rt.host().scripts.continuous.contains(&hook) {
            continue;
        }
        if let Err(e) = sq_invoke(rt, Callable::Closure(id), &[V::Integer(now)]) {
            rt.host_mut().scripts.continuous.retain(|h| h != &hook);
            return Err(e);
        }
    }
    Ok(())
}
