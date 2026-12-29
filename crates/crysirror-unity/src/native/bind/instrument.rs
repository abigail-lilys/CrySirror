// SPDX-License-Identifier: MPL-2.0
//! Command buffers attached to cameras and lights (per event, executed by
//! the presentation when that camera renders), and the profiling API:
//! samples, markers and recorders are accepted without a profiler attached;
//! memory queries report the CLR heap, metadata and domain allocations.
#[cfg(test)]
mod memory_tests;
mod snapshot19;
pub(super) mod sampler55;
#[cfg(test)]
mod renderer_tests;
use super::on;
use crate::native::{Engine, R, Shared, host, math::bool_arg};
use crysirror_dotnet::clr::{Runtime, Value, heap::RootedObject};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct Attachments {
    samples: sampler55::Samples,
    pub buffers: HashMap<(i32, i32), Vec<RootedObject>>,
}

impl Engine {
    pub(crate) fn attachments(&self) -> R<std::sync::MutexGuard<'_, Attachments>> {
        self.attachments.try_lock().map_err(|_| host("reentrant command buffer attachment lock"))
    }
}

pub(super) fn add(e: &Engine, vm: &mut Runtime, owner: &Value, event: &Value, buffer: &Value) -> R<Option<Value>> {
    let id = e.world()?.id(owner)?;
    let ev = event.as_i32()?;
    let root = vm.root(buffer.as_object()?)?;
    e.attachments()?.buffers.entry((id, ev)).or_default().push(root);
    Ok(None)
}

pub(super) fn remove(e: &Engine, owner: &Value, event: Option<i32>, buffer: Option<&Value>) -> R<Option<Value>> {
    let id = e.world()?.id(owner)?;
    let target = buffer.and_then(|b| b.object_ref());
    let mut a = e.attachments()?;
    for ((o, ev), list) in a.buffers.iter_mut() {
        if *o != id || event.is_some_and(|x| x != *ev) {
            continue;
        }
        match target {
            Some(t) => list.retain(|r| r.object() != t),
            None => list.clear(),
        }
    }
    Ok(None)
}

pub(super) fn get(e: &Engine, vm: &mut Runtime, owner: &Value, event: i32) -> R<Option<Value>> {
    let id = e.world()?.id(owner)?;
    let objects: Vec<Value> = e.attachments()?.buffers.get(&(id, event)).map(|l| l.iter().map(|r| Value::Object(r.object())).collect()).unwrap_or_default();
    let ty = e.managed_type(vm, "UnityEngine.Rendering.CommandBuffer")?;
    Ok(Some(Value::Object(vm.new_array(ty, objects)?)))
}

pub(super) fn count(e: &Engine, owner: &Value) -> R<Option<Value>> {
    let id = e.world()?.id(owner)?;
    let n: usize = e.attachments()?.buffers.iter().filter(|((o, _), _)| *o == id).map(|(_, l)| l.len()).sum();
    Ok(Some(Value::I32(n as i32)))
}

/// Bucket free blocks in [2^i, 2^(i+1)), folding overflow into the
/// last bin as specified by Profiler.GetTotalFragmentationInfo.
pub(super) fn fragmentation(vm: &mut Runtime, address: usize, count: usize) -> R<i64> {
    let mut bins = [0u32; usize::BITS as usize];
    let mut total = 0i64;
    vm.heap.visit_free_blocks(|size, n| {
        total += n as i64;
        if count != 0 {
            let index = (size.ilog2() as usize).min(count - 1);
            bins[index] = bins[index].wrapping_add(n as u32);
        }
    });
    if count != 0 {
        let size = count.checked_mul(4).ok_or_else(|| host("fragmentation array size"))?;
        // Check the entire guest range before changing any byte. Long
        // arrays need no proportional host allocation.
        vm.fill_guest_memory(address, 0, size)?;
        let mut bytes = [0u8; usize::BITS as usize * 4];
        let used = count.min(bins.len()) * 4;
        for (word, n) in bytes[..used].chunks_exact_mut(4).zip(bins) {
            word.copy_from_slice(&n.to_le_bytes());
        }
        vm.write_native(address, &bytes[..used])?;
    }
    Ok(total)
}

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    snapshot19::install(vm, e);
    for owner in ["UnityEngine.Camera", "UnityEngine.Light"] {
        on(vm, e, owner, &["AddCommandBufferImpl", "AddCommandBuffer"], 2, false, |e, vm, a| add(e, vm, &a[0], &a[1], &a[2]));
        on(vm, e, owner, &["AddCommandBuffer", "AddCommandBufferAsyncImpl"], 3, false, |e, vm, a| add(e, vm, &a[0], &a[1], &a[2]));
        on(vm, e, owner, &["AddCommandBufferAsync"], 4, false, |e, vm, a| add(e, vm, &a[0], &a[1], &a[2]));
        on(vm, e, owner, &["RemoveCommandBufferImpl", "RemoveCommandBuffer"], 2, false, |e, _, a| remove(e, &a[0], Some(a[1].as_i32()?), Some(&a[2])));
        on(vm, e, owner, &["RemoveCommandBuffers"], 1, false, |e, _, a| remove(e, &a[0], Some(a[1].as_i32()?), None));
        on(vm, e, owner, &["RemoveAllCommandBuffers"], 0, false, |e, _, a| remove(e, &a[0], None, None));
        on(vm, e, owner, &["GetCommandBuffers"], 1, false, |e, vm, a| get(e, vm, &a[0], a[1].as_i32()?));
        on(vm, e, owner, &["get_commandBufferCount"], 0, false, |e, _, a| count(e, &a[0]));
    }

    const P: &str = "UnityEngine.Profiling.Profiler";
    // Windows 2019.1: 91a630/640 query the collector, but 91a700
    // (usedHeapSizeLong) jumps to 822d70 (GetTotalAllocatedMemoryLong).
    // Count the allocation domains owned by this runtime. Host graphics
    // driver and external allocations are not part of these counters.
    for name in [
        "GetMonoUsedSizeLong", "GetMonoHeapSizeLong", "get_usedHeapSizeLong",
        "GetTotalAllocatedMemoryLong", "GetTotalReservedMemoryLong",
        "GetTotalUnusedReservedMemoryLong", "get_usedHeapSize",
    ] {
        on(vm, e, P, &[name], 0, true, move |_, vm, _| {
            let (used, reserved) = vm.heap.managed_allocation_bytes();
            let bytes = match name {
                "GetMonoUsedSizeLong" => used,
                "GetMonoHeapSizeLong" => reserved,
                "GetTotalUnusedReservedMemoryLong" => reserved - used,
                "GetTotalReservedMemoryLong" => reserved + vm.runtime_allocation_bytes(),
                _ => used + vm.runtime_allocation_bytes(),
            };
            Ok(Some(if name == "get_usedHeapSize" {
                Value::I32(bytes.min(u64::from(u32::MAX)) as u32 as i32)
            } else {
                Value::I64(bytes.min(i64::MAX as u64) as i64)
            }))
        });
    }
    on(vm, e, P, &["GetAllocatedMemoryForGraphicsDriver"], 0, true, |_, _, _| Ok(Some(Value::I64(0))));
    on(vm, e, P, &["GetRuntimeMemorySizeLong"], 1, true, |_, _, _| Ok(Some(Value::I64(0))));
    for name in ["get_enabled", "get_supported", "get_enableBinaryLog", "get_enableAllocationCallstacks"] {
        on(vm, e, P, &[name], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    }
    on(vm, e, P, &["GetAreaEnabled"], 1, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, P, &["SetTempAllocatorRequestedSize"], 1, true, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, P, &["GetTempAllocatorSize"], 0, true, |_, _, _| Ok(Some(Value::I32(256 * 1024))));
    on(vm, e, P, &["get_maxNumberOfSamplesPerFrame", "get_maxUsedMemory"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, P, &["get_logFile"], 0, true, |e, vm, _| e.string(vm, ""));
    for (names, arity) in [
        (&["EndSample", "EndThreadProfiling"][..], 0usize),
        (&["BeginSampleOnly", "set_enabled", "set_logFile", "set_enableBinaryLog", "set_enableAllocationCallstacks", "set_maxNumberOfSamplesPerFrame", "set_maxUsedMemory", "AddFramesFromFile"], 1),
        (&["BeginSample", "BeginSampleImpl", "BeginThreadProfiling", "BeginThreadProfilingInternal", "SetAreaEnabled", "AddFramesFromFile_Internal"], 2),
        (&["Internal_EmitFrameMetaData_Array", "Internal_EmitFrameMetaData_Native"], 5),
    ] {
        on(vm, e, P, names, arity, true, |_, _, _| Ok(None));
    }
    const REC: &str = "UnityEngine.Profiling.Recorder";
    on(vm, e, REC, &["GetInternal"], 1, true, |_, _, _| Ok(Some(Value::NativeInt(1))));
    on(vm, e, REC, &["DisposeNative"], 1, true, |_, _, _| Ok(None));
    on(vm, e, REC, &["DisposeNative", "CollectFromAllThreads", "FilterToCurrentThread"], 0, false, |_, _, _| Ok(None));
    on(vm, e, REC, &["IsEnabled", "get_enabled"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, REC, &["SetEnabled", "set_enabled"], 1, false, |_, _, a| {
        let _ = bool_arg(&a[1]);
        Ok(None)
    });
    on(vm, e, REC, &["GetElapsedNanoseconds", "get_elapsedNanoseconds"], 0, false, |_, _, _| Ok(Some(Value::I64(0))));
    on(vm, e, REC, &["GetSampleBlockCount", "get_sampleBlockCount"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
    const PM: &str = "Unity.Profiling.ProfilerMarker";
    on(vm, e, PM, &["Internal_Create"], 2, true, |e, vm, a| {
        let name = if a[0].is_null() { String::new() } else { crate::native::text(vm, &a[0])? };
        let _ = e;
        let ptr = marker_names().lock().map(|mut m| {
            m.push(name);
            m.len() as isize
        }).unwrap_or(0);
        Ok(Some(Value::NativeInt(ptr)))
    });
    on(vm, e, PM, &["Internal_GetName"], 1, true, |e, vm, a| {
        let i = match a[0] {
            Value::NativeInt(p) => p as usize,
            _ => 0,
        };
        let name = marker_names().lock().ok().and_then(|m| m.get(i.wrapping_sub(1)).cloned()).unwrap_or_default();
        e.string(vm, &name)
    });
    on(vm, e, PM, &["Internal_Begin", "Internal_End"], 1, true, |_, _, _| Ok(None));
    on(vm, e, PM, &["Internal_BeginWithObject"], 2, true, |_, _, _| Ok(None));
    on(vm, e, PM, &["Internal_Emit"], 4, true, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.Profiling.Memory.Experimental.MemoryProfiler", &["StartOperation"], 4, true, |_, _, _| Ok(None));
}

/// Registers a profiler marker/sampler name; its handle is 1-based.
pub(crate) fn marker(name: &str) -> isize {
    marker_names().lock().map(|mut m| {
        if let Some(i) = m.iter().position(|n| n == name) {
            return i as isize + 1;
        }
        m.push(name.to_owned());
        m.len() as isize
    }).unwrap_or(0)
}

/// Handles in one block, and the bytes between two of them.
const MARKER_BLOCK: usize = 1024;
const MARKER_STEP: usize = 8;

/// The value managed code holds for a marker. From 6000.7 it reads the
/// marker record itself; with no listener every callback in it is null, so
/// the records may overlap in zeroed memory.
pub(crate) fn marker_pointer(e: &Engine, vm: &mut Runtime, handle: isize) -> R<isize> {
    if handle <= 0 || !e.since(6000, 7) {
        return Ok(handle);
    }
    let at = handle as usize;
    let mut blocks = e.marker_blocks.lock().map_err(|_| crate::native::host("profiler marker lock"))?;
    while blocks.len() <= at / MARKER_BLOCK {
        let size = MARKER_BLOCK * MARKER_STEP + 128;
        let block = vm.allocate_domain_storage(size, 16)?;
        vm.write_native(block, &vec![0; size])?;
        blocks.push(block);
    }
    Ok((blocks[at / MARKER_BLOCK] + at % MARKER_BLOCK * MARKER_STEP) as isize)
}

/// The handle behind a value from `marker_pointer`.
pub(crate) fn marker_handle(e: &Engine, pointer: isize) -> isize {
    let Ok(blocks) = e.marker_blocks.lock() else { return pointer };
    blocks
        .iter()
        .enumerate()
        .find_map(|(i, b)| (pointer as usize).checked_sub(*b).filter(|o| *o < MARKER_BLOCK * MARKER_STEP).map(|o| (i * MARKER_BLOCK + o / MARKER_STEP) as isize))
        .unwrap_or(pointer)
}

/// The handle of a registered name.
pub(crate) fn find_marker(name: &str) -> Option<isize> {
    marker_names().lock().ok()?.iter().position(|n| n == name).map(|i| i as isize + 1)
}

pub(crate) fn marker_name(handle: isize) -> String {
    marker_names().lock().ok().and_then(|m| m.get((handle as usize).wrapping_sub(1)).cloned()).unwrap_or_default()
}

pub(crate) fn marker_names_list() -> Vec<String> {
    marker_names().lock().map(|m| m.clone()).unwrap_or_default()
}

fn marker_names() -> &'static std::sync::Mutex<Vec<String>> {
    static NAMES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    &NAMES
}
