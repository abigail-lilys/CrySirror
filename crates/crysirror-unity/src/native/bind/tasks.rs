// SPDX-License-Identifier: MPL-2.0
//! Main-thread continuations: `UnitySynchronizationContext` (since 2017.1)
//! and the native side of `UnityEngine.Awaitable` (since 2023.1).
//!
//! The player installs the context before any script runs and executes its
//! posted work once per frame, after the coroutines of the Update phase.
//! A native awaitable owns the GCHandle attached to it. Completion raises
//! the managed continuation of the target; the managed side releases the
//! awaitable when its result is read.
use super::{Engine, R, Runtime, Shared, Value, on};
use crate::native::{host, lifecycle::{self, CoroutinePhase}};
use std::collections::BTreeMap;

const CONTEXT: &str = "UnityEngine.UnitySynchronizationContext";
const AWAITABLE: &str = "UnityEngine.Awaitable";
/// Continuations run per frame; more than this waits for the next frame.
const FRAME_CALLBACKS: usize = 65536;

#[derive(Clone, Copy, PartialEq)]
enum Wait {
    /// Resumes in a later frame than the one it was created in.
    NextFrame(i32),
    EndOfFrame,
    Fixed,
    Until(f64),
    Operation(isize),
    Done,
}

struct Native {
    wait: Wait,
    /// GCHandle of the managed awaitable; 0 until attached.
    handle: isize,
}

#[derive(Default)]
pub(crate) struct Tasks {
    /// `UnitySynchronizationContext` was installed on the main thread.
    context: bool,
    /// `Awaitable` asked for its per-frame callbacks.
    frames: bool,
    last: isize,
    live: BTreeMap<isize, Native>,
}

fn tasks(e: &Engine) -> R<std::sync::MutexGuard<'_, Tasks>> {
    crate::native::lock(&e.tasks, "tasks")
}

/// Install the main-thread context, before the first script callback.
pub(crate) fn start(e: &Engine, vm: &mut Runtime) -> R<()> {
    let Some(ty) = e.managed_type_if_loaded(vm, CONTEXT)? else { return Ok(()) };
    if vm.find_method(ty.assembly, CONTEXT, "InitializeSynchronizationContext", 0).is_err() {
        return Ok(());
    }
    vm.invoke_static(ty.assembly, CONTEXT, "InitializeSynchronizationContext", &[])?;
    tasks(e)?.context = true;
    Ok(())
}

fn call(e: &Engine, vm: &mut Runtime, owner: &str, name: &str) -> R<()> {
    let module = e.managed_type(vm, owner)?.assembly;
    lifecycle::guarded(e, vm, name, |vm| vm.invoke_static(module, owner, name, &[]))?;
    Ok(())
}

/// The awaitable's managed target, if it is attached.
fn target(e: &Engine, vm: &mut Runtime, id: isize) -> R<Option<Value>> {
    let handle = tasks(e)?.live.get(&id).map_or(0, |n| n.handle);
    if handle == 0 {
        return Ok(None);
    }
    Ok(vm.resolve_gc_handle(&Value::NativeInt(handle))?.map(Value::Object))
}

fn invoke(e: &Engine, vm: &mut Runtime, name: &str, args: &[Value]) -> R<()> {
    let module = e.managed_type(vm, AWAITABLE)?.assembly;
    // Instance methods up to 6000.6, static relays afterwards.
    let method = vm.find_method(module, AWAITABLE, name, args.len() - 1).or_else(|_| vm.find_method(module, AWAITABLE, name, args.len()))?;
    lifecycle::guarded(e, vm, name, |vm| vm.invoke(method, args))?;
    Ok(())
}

fn complete(e: &Engine, vm: &mut Runtime, id: isize) -> R<()> {
    match tasks(e)?.live.get_mut(&id) {
        Some(n) if n.wait != Wait::Done => n.wait = Wait::Done,
        _ => return Ok(()),
    }
    match target(e, vm, id)? {
        Some(this) => invoke(e, vm, "RunContinuation", &[this]),
        None => Ok(()),
    }
}

/// Work of one coroutine phase, after its coroutines ran.
pub(crate) fn phase(e: &Engine, vm: &mut Runtime, phase: CoroutinePhase) -> R<()> {
    let (frame, time) = {
        let clock = e.clock()?;
        (clock.frame as i32, clock.time)
    };
    let (context, frames, ready) = {
        let t = tasks(e)?;
        let ready: Vec<isize> = t.live.iter().filter(|(_, n)| match (n.wait, phase) {
            (Wait::NextFrame(created), CoroutinePhase::Update) => created != frame,
            (Wait::Until(at), CoroutinePhase::Update) => time >= at,
            (Wait::Fixed, CoroutinePhase::Fixed) | (Wait::EndOfFrame, CoroutinePhase::End) => true,
            _ => false,
        }).map(|(&id, _)| id).collect();
        (t.context, t.frames, ready)
    };
    for id in ready {
        complete(e, vm, id)?;
    }
    match phase {
        CoroutinePhase::Update => {
            if frames {
                call(e, vm, AWAITABLE, "OnUpdate")?;
            }
            lifecycle::guarded(e, vm, "Task continuations", |vm| vm.poll_tasks(FRAME_CALLBACKS).map(|_| None))?;
            if context {
                call(e, vm, CONTEXT, "ExecuteTasks")?;
            }
        }
        CoroutinePhase::End if frames => call(e, vm, AWAITABLE, "OnEndOfFrame")?,
        _ => {}
    }
    Ok(())
}

/// Resume awaitables of a completed AsyncOperation.
pub(crate) fn operation_done(e: &Engine, vm: &mut Runtime, op: isize) -> R<()> {
    let ready: Vec<isize> = tasks(e)?.live.iter()
        .filter(|(_, n)| n.wait == Wait::Operation(op)).map(|(&id, _)| id).collect();
    for id in ready {
        complete(e, vm, id)?;
    }
    Ok(())
}

fn create(e: &Engine, wait: Wait) -> R<Option<Value>> {
    let mut t = tasks(e)?;
    t.last += 1;
    let id = t.last;
    t.live.insert(id, Native { wait, handle: 0 });
    Ok(Some(Value::NativeInt(id)))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, AWAITABLE, &["NextFrameInternal"], 0, true, |e, _, _| {
        let frame = e.clock()?.frame as i32;
        create(e, Wait::NextFrame(frame))
    });
    on(vm, e, AWAITABLE, &["EndOfFrameInternal"], 0, true, |e, _, _| create(e, Wait::EndOfFrame));
    on(vm, e, AWAITABLE, &["FixedUpdateInternal"], 0, true, |e, _, _| create(e, Wait::Fixed));
    // The InternalCall's name is misspelt in every release.
    on(vm, e, AWAITABLE, &["WaitForScondsInternal"], 1, true, |e, _, a| {
        let seconds = crate::native::math::f32_arg(&a[0])?;
        let now = e.clock()?.time;
        create(e, Wait::Until(now + f64::from(seconds)))
    });
    on(vm, e, AWAITABLE, &["FromAsyncOperationInternal"], 1, true, |e, _, a| {
        let op = a[0].as_native_int()?;
        let done = e.with_op(op, |o| o.done)?;
        create(e, if done { Wait::Done } else { Wait::Operation(op) })
    });
    on(vm, e, AWAITABLE, &["AttachManagedGCHandleToNativeAwaitable"], 2, true, |e, vm, a| {
        let handle = a[1].as_native_int()?;
        let old = {
            let mut t = tasks(e)?;
            let n = t.live.get_mut(&a[0].as_native_int()?).ok_or_else(|| host("released Awaitable"))?;
            std::mem::replace(&mut n.handle, handle)
        };
        if old != 0 && old != handle {
            vm.free_gc_handle(old)?;
        }
        Ok(None)
    });
    on(vm, e, AWAITABLE, &["ReleaseNativeAwaitable"], 1, true, |e, vm, a| {
        let released = tasks(e)?.live.remove(&a[0].as_native_int()?);
        if let Some(n) = released
            && n.handle != 0
        {
            vm.free_gc_handle(n.handle)?;
        }
        Ok(None)
    });
    on(vm, e, AWAITABLE, &["CancelNativeAwaitable"], 1, true, |e, vm, a| {
        let id = a[0].as_native_int()?;
        if tasks(e)?.live.get(&id).is_none_or(|n| n.wait == Wait::Done) {
            return Ok(None);
        }
        if let Some(this) = target(e, vm, id)? {
            let error = vm.operation_canceled()?;
            invoke(e, vm, "SetExceptionFromNative", &[this, Value::Object(error)])?;
        }
        complete(e, vm, id)?;
        Ok(None)
    });
    on(vm, e, AWAITABLE, &["IsNativeAwaitableCompleted"], 1, true, |e, _, a| {
        let t = tasks(e)?;
        let done = t.live.get(&a[0].as_native_int()?).is_none_or(|n| n.wait == Wait::Done);
        Ok(Some(Value::I32(done.into())))
    });
    on(vm, e, AWAITABLE, &["WireupNextFrameAndEndOfFrameCallbacks"], 0, true, |e, _, _| {
        tasks(e)?.frames = true;
        Ok(None)
    });
}
