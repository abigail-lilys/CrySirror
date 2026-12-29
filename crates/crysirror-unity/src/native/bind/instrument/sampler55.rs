// SPDX-License-Identifier: MPL-2.0
//! The 5.5 player exposes samplers directly through Profiler. The public
//! object wraps a stable index. Never turn a guest IntPtr into a host pointer.
use super::*;
use crate::native::{math::boolean, text};
use std::time::{Duration, Instant};
const P: &str = "UnityEngine.Profiling.Profiler";
const S: &str = "UnityEngine.Profiling.Sampler";

#[derive(Default)]
pub(super) struct Samples {
    entries: Vec<Entry>,
    ids: HashMap<String, usize>,
    stacks: HashMap<std::thread::ThreadId, Vec<Option<(usize, Instant)>>>,
    recording: bool,
}
struct Entry {
    name: String,
    enabled: bool,
    elapsed: Duration,
    calls: u64,
}
fn index(vm: &mut Runtime, v: &Value) -> R<usize> {
    let raw = vm.get_field(v.as_object()?, "m_Ptr")?.as_native_int()?;
    usize::try_from(raw)
        .ok()
        .and_then(|p| p.checked_sub(1))
        .ok_or_else(|| host("invalid profiler sampler"))
}
pub(in crate::native::bind) fn install(vm: &mut Runtime, e: &Shared) {
    for (name, arity) in [("BeginSampleOnly", 1), ("BeginSample", 2)] {
        on(vm, e, P, &[name], arity, true, |e, vm, a| {
            let name = text(vm, &a[0])?;
            let mut lock = e.attachments()?;
            let s = &mut lock.samples;
            let id = if let Some(id) = s.ids.get(&name) {
                *id
            } else {
                if s.entries.len() >= 65536 {
                    return Err(host("sampler capacity exceeded"));
                }
                let id = s.entries.len();
                s.ids.insert(name.clone(), id);
                s.entries.push(Entry {
                    name,
                    enabled: true,
                    elapsed: Duration::ZERO,
                    calls: 0,
                });
                id
            };
            let frame = (s.recording && s.entries[id].enabled).then(|| (id, Instant::now()));
            let stack = s.stacks.entry(std::thread::current().id()).or_default();
            if stack.len() >= 4096 {
                return Err(host("profiler nesting limit"));
            }
            stack.push(frame);
            Ok(None)
        });
    }
    on(vm, e, P, &["EndSample"], 0, true, |e, _, _| {
        let mut lock = e.attachments()?;
        let s = &mut lock.samples;
        let thread = std::thread::current().id();
        if let Some(stack) = s.stacks.get_mut(&thread) {
            if let Some(Some((id, start))) = stack.pop() {
                let item = &mut s.entries[id];
                item.calls = item.calls.saturating_add(1);
                item.elapsed = item.elapsed.saturating_add(start.elapsed());
            }
            if stack.is_empty() {
                s.stacks.remove(&thread);
            }
        }
        Ok(None)
    });
    on(vm, e, P, &["get_enabled"], 0, true, |e, _, _| {
        Ok(boolean(e.attachments()?.samples.recording))
    });
    on(vm, e, P, &["set_enabled"], 1, true, |e, _, a| {
        e.attachments()?.samples.recording = bool_arg(&a[0])?;
        Ok(None)
    });
    on(vm, e, P, &["GetSamplerNames"], 0, true, |e, vm, _| {
        let names = e
            .attachments()?
            .samples
            .entries
            .iter()
            .map(|v| v.name.clone())
            .collect::<Vec<_>>();
        let data = names
            .into_iter()
            .map(|n| vm.string(&n).map(Value::Object))
            .collect::<R<Vec<_>>>()?;
        let ty = vm.builtin("System.String");
        Ok(Some(Value::Object(vm.new_array(ty, data)?)))
    });
    on(vm, e, P, &["GetSampler"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let Some(id) = e.attachments()?.samples.ids.get(&name).copied() else {
            return Ok(Some(Value::Null));
        };
        let ty = e.managed_type(vm, S)?;
        let wrapper = vm.new_object(&ty)?;
        vm.set_field(wrapper, "m_Ptr", Value::NativeInt((id + 1) as isize))?;
        Ok(Some(Value::Object(wrapper)))
    });
    on(vm, e, P, &["SetSamplersEnabled"], 1, true, |e, _, a| {
        let enabled = bool_arg(&a[0])?;
        for item in &mut e.attachments()?.samples.entries {
            item.enabled = enabled
        }
        Ok(None)
    });
    for (method, n) in [("get_name", 0), ("get_enabled", 0), ("set_enabled", 1)] {
        on(vm, e, S, &[method], n, false, move |e, vm, a| {
            let id = index(vm, &a[0])?;
            let mut lock = e.attachments()?;
            let item = lock
                .samples
                .entries
                .get_mut(id)
                .ok_or_else(|| host("unknown profiler sampler"))?;
            if n == 1 {
                item.enabled = bool_arg(&a[1])?;
                Ok(None)
            } else if method == "get_name" {
                e.string(vm, &item.name)
            } else {
                Ok(boolean(item.enabled))
            }
        });
    }
}
#[cfg(test)]
pub(in crate::native::bind) fn calls(e: &Engine, name: &str) -> R<Option<u64>> {
    let lock = e.attachments()?;
    Ok(lock
        .samples
        .ids
        .get(name)
        .map(|&i| lock.samples.entries[i].calls))
}
