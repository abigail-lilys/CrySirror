// SPDX-License-Identifier: MPL-2.0
//! Profiler samplers, the garbage-collector mode, frame timing statistics,
//! the Burst compiler service and asynchronous file reads.
//!
//! - The profiler is not enabled (`instrument.rs`): samplers and custom
//!   samplers are named handles over the shared marker registry, record
//!   no samples, and their recorders report disabled; a sampler is found by
//!   name only once created.
//! - The managed collector always runs; the mode and incremental slice are
//!   kept as set, and an incremental collection runs a full one.
//! - Frame timing statistics are not captured: no timings, zero timer
//!   frequencies, 60 vsyncs per second.
//! - There is no Burst compiler: it reports uninitialized, and compile
//!   requests yield no function pointer, so callers keep the managed code.
//! - `AsyncReadManager` reads complete when issued, into guest memory, from
//!   the scoped player file system.
use super::on;
use super::extras::put_fields;
use crate::native::math::{boolean, put};
use crate::native::{Engine, R, Shared, host, text};
use crysirror_dotnet::clr::{Runtime, Value};
use std::collections::BTreeMap;

mod async_reads;
pub(super) mod content;
mod memory_2019;
mod network_address_2019;
mod sockets;
mod pages_2019;
mod file_io;
mod registered_net_2019;

/// Per-session state: GC mode, incremental slice and async reads.
pub(crate) struct Services {
    gc_mode: i32,
    slice_ns: u64,
    files: async_reads::Reads,
    content: content::State,
}

impl Default for Services {
    fn default() -> Self {
        Self { gc_mode: 1, slice_ns: 3_000_000, files: Default::default(), content: Default::default() }
    }
}

fn lock(e: &Engine) -> R<std::sync::MutexGuard<'_, Services>> {
    e.services.lock().map_err(|_| host("runtime services lock"))
}

/// TestTools.Coverage: the player enables the Mono coverage profiler only
/// for a `-enableCodeCoverage` command line, which it never receives here.
/// A method that does not resolve is an ArgumentException first
/// (921B10/921FC0/922170); otherwise every query and reset raises
/// "Coverage is not enabled." (921DB0/9220F0).
fn install_coverage(vm: &mut Runtime, e: &Shared) {
    const COV: &str = "UnityEngine.TestTools.Coverage";
    fn disabled() -> crysirror_dotnet::clr::Error {
        crysirror_dotnet::clr::Error::Managed {
            type_name: "System.InvalidOperationException".into(),
            message: "Coverage is not enabled.".into(),
            stack_trace: Vec::new(),
        }
    }
    fn method(vm: &mut Runtime, v: &Value) -> R<()> {
        if v.is_null() || vm.method_of_object(v)?.is_none() {
            return Err(crysirror_dotnet::clr::Error::Managed {
                type_name: "System.ArgumentException".into(),
                message: "Invalid MethodInfo object.".into(),
                stack_trace: Vec::new(),
            });
        }
        Ok(())
    }
    on(vm, e, COV, &["get_enabled"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, COV, &["GetStatsForAllCoveredMethods", "ResetAll"], 0, true, |_, _, _| Err(disabled()));
    on(vm, e, COV, &["GetSequencePointsFor_Internal", "ResetFor_Internal"], 1, true, |_, vm, a| {
        method(vm, &a[0])?;
        Err(disabled())
    });
    on(vm, e, COV, &["GetStatsFor_Internal_Injected"], 2, true, |_, vm, a| {
        method(vm, &a[0])?;
        Err(disabled())
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, spans: Option<&super::binding_spans::Allocator>, arrays: Option<&super::mesh::ArrayCapsule>) {
    content::install(vm, e, spans, arrays);
    memory_2019::install(vm, e);
    network_address_2019::install(vm, e);
    let transport = sockets::install(vm, e);
    let pages = pages_2019::install(vm, e);
    file_io::install(vm, e);
    registered_net_2019::install(vm, e, transport, pages);
    install_coverage(vm, e);
    // ---- Samplers ----
    const S: &str = "UnityEngine.Profiling.Sampler";
    const CS: &str = "UnityEngine.Profiling.CustomSampler";
    // 2019.4: pointers; 2017.4: Sampler/CustomSampler objects with m_Ptr.
    fn wrap(e: &Engine, vm: &mut Runtime, ty: &str, ptr: isize) -> R<Option<Value>> {
        let t = e.managed_type(vm, ty)?;
        let obj = vm.new_object(&t)?;
        vm.set_field(obj, "m_Ptr", Value::NativeInt(ptr))?;
        Ok(Some(Value::Object(obj)))
    }
    on(vm, e, CS, &["CreateInternal"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let ptr = super::instrument::marker_pointer(e, vm, super::instrument::marker(&name))?;
        if e.unity_version.starts_with("2017.") { wrap(e, vm, CS, ptr) } else { Ok(Some(Value::NativeInt(ptr))) }
    });
    on(vm, e, S, &["GetSamplerInternal"], 1, true, |e, vm, a| {
        let name = text(vm, &a[0])?;
        let ptr = super::instrument::marker_pointer(e, vm, super::instrument::find_marker(&name).unwrap_or(0))?;
        if e.unity_version.starts_with("2017.") {
            if ptr == 0 { Ok(Some(Value::Null)) } else { wrap(e, vm, S, ptr) }
        } else {
            Ok(Some(Value::NativeInt(ptr)))
        }
    });
    on(vm, e, S, &["GetSamplerName", "get_name"], 0, false, |e, vm, a| {
        let ptr = vm.get_field(a[0].as_object()?, "m_Ptr")?.as_native_int()?;
        e.string(vm, &super::instrument::marker_name(super::instrument::marker_handle(e, ptr)))
    });
    // The recorder of a sampler: a disabled Recorder (`instrument.rs`).
    on(vm, e, S, &["GetRecorderInternal"], 1, true, |_, _, a| Ok(Some(Value::NativeInt(if a[0].as_native_int()? == 0 { 0 } else { 1 }))));
    on(vm, e, S, &["GetRecorderInternal"], 0, false, |e, vm, _| wrap(e, vm, "UnityEngine.Profiling.Recorder", 1));
    on(vm, e, S, &["GetSamplerNamesInternal"], 1, true, |e, vm, a| {
        let names = super::instrument::marker_names_list();
        if let Value::Object(list) = &a[0] {
            let values = names.iter().map(|n| e.string(vm, n).map(|v| v.unwrap_or(Value::Null))).collect::<R<Vec<_>>>()?;
            vm.list_assign(*list, values)?;
        }
        Ok(Some(Value::I32(names.len() as i32)))
    });
    on(vm, e, CS, &["Begin", "End"], 0, false, |_, _, _| Ok(None));
    on(vm, e, CS, &["BeginWithObject"], 1, false, |_, _, _| Ok(None));

    if e.unity_version.starts_with("5.5.") {
        super::instrument::sampler55::install(vm, e);
    }

    // ---- Garbage collector ----
    const GC: &str = "UnityEngine.Scripting.GarbageCollector";
    on(vm, e, GC, &["GetMode"], 0, true, |e, _, _| Ok(Some(Value::I32(lock(e)?.gc_mode))));
    on(vm, e, GC, &["SetMode"], 1, true, |e, _, a| {
        lock(e)?.gc_mode = a[0].as_i32()?.clamp(0, 1);
        Ok(None)
    });
    on(vm, e, GC, &["get_isIncremental"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, GC, &["get_incrementalTimeSliceNanoseconds"], 0, true, |e, _, _| Ok(Some(Value::I64(lock(e)?.slice_ns as i64))));
    on(vm, e, GC, &["set_incrementalTimeSliceNanoseconds"], 1, true, |e, _, a| {
        lock(e)?.slice_ns = a[0].as_i64()? as u64;
        Ok(None)
    });
    on(vm, e, GC, &["CollectIncremental"], 1, true, |_, vm, _| {
        vm.collect_garbage()?;
        Ok(boolean(false))
    });

    // ---- Frame timing ----
    const FT: &str = "UnityEngine.FrameTimingManager";
    on(vm, e, FT, &["CaptureFrameTimings"], 0, true, |_, _, _| Ok(None));
    on(vm, e, FT, &["GetLatestTimings"], 2, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, FT, &["GetCpuTimerFrequency", "GetGpuTimerFrequency"], 0, true, |_, _, _| Ok(Some(Value::I64(0))));
    on(vm, e, FT, &["GetVSyncsPerSecond"], 0, true, |_, _, _| Ok(Some(Value::F32(60.0))));

    // The state block of a profiler nothing listens to.
    if let Ok(state) = vm.allocate_domain_storage(256, 16) {
        if vm.write_native(state, &[0; 256]).is_ok() {
            on(vm, e, "Unity.Profiling.LowLevel.Unsafe.ProfilerUnsafeUtility", &["GetProfilerState"], 0, true, move |_, _, _| Ok(Some(Value::NativeInt(state as isize))));
        }
    }

    // ---- Burst ----
    const B: &str = "Unity.Burst.LowLevel.BurstCompilerService";
    on(vm, e, B, &["get_IsInitialized"], 0, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, B, &["InitializeInternal"], 2, true, |e, vm, _| e.string(vm, "Burst compiler is unavailable"));
    on(vm, e, B, &["GetCurrentExecutionMode"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, B, &["SetCurrentExecutionMode"], 1, true, |_, _, _| Ok(None));
    on(vm, e, B, &["CompileAsyncDelegateMethod"], 2, true, |_, _, _| Ok(Some(Value::I32(-1))));
    on(vm, e, B, &["GetAsyncCompiledAsyncDelegateMethod"], 1, true, |_, _, _| Ok(Some(Value::NativeInt(0))));
    on(vm, e, B, &["GetDisassembly"], 2, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, B, &["GetMethodSignature"], 1, true, |_, _, _| Ok(Some(Value::Null)));

    on(vm, e, B, &["LoadBurstLibrary"], 1, true, |_, _, _| Ok(boolean(false)));
    on(vm, e, B, &["Log", "RuntimeLog"], 5, true, |e, vm, a| {
        let mut read = |v: &Value| -> R<String> {
            let mut at = v.as_native_int()? as usize;
            let mut bytes = Vec::new();
            while at != 0 && bytes.len() < 4096 {
                match vm.read_native(at, 1)?[0] {
                    0 => break,
                    b => bytes.push(b),
                }
                at += 1;
            }
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        };
        let (message, file) = (read(&a[2])?, read(&a[3])?);
        e.warn(format!("{message} ({file}:{})", a[4].as_i32()?));
        Ok(None)
    });
    async_reads::install(vm, e);
}
