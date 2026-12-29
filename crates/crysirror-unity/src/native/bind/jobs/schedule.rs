// SPDX-License-Identifier: MPL-2.0
//! Mono jobs: transform, single (IJob) and parallel-for (IJobParallelFor).
//! Schedule copies the job before its stack frame expires.
//! Completion runs the shipped producer delegate under the CLR domain permit;
//! its Execute loop maps the sorted transform range back to original user indices.
use super::{Engine, R, Shared, host, on};
use crate::native::{
    lock,
    math::{byref, deref, put},
};
use crysirror_dotnet::clr::{
    Error, MethodHandle, Runtime, TypeHandle, Value, heap::RootedObject, value::ManagedByRef,
};
use std::{collections::BTreeMap, sync::Arc};

const UTILITY: &str = "Unity.Jobs.LowLevel.Unsafe.JobsUtility";
const HANDLE: &str = "Unity.Jobs.JobHandle";
const RANGES: &str = "Unity.Jobs.LowLevel.Unsafe.JobRanges";
const ACCESS: &str = "UnityEngine.Jobs.TransformAccess";

#[derive(Clone)]
struct Reflection {
    job_ty: TypeHandle,
    /// Absent for batches which native code executes (physics queries).
    producer: Option<Arc<RootedObject>>,
    /// JobType before 2020.2; the schedule call alone decides since.
    kind: Option<i32>,
}
struct Job {
    reflection: Reflection,
    data: Value,
    /// Transform access array; 0 for single and parallel-for jobs.
    array: isize,
    /// Iteration count of a parallel-for job.
    length: Option<i32>,
    depends: isize,
}
struct Active {
    group: isize,
    array: isize,
    indices: usize,
    access: usize,
    ids: Vec<i32>,
}

#[derive(Default)]
pub(super) struct Scheduler {
    reflections: Vec<Reflection>,
    next: isize,
    pending: BTreeMap<isize, Job>,
    external: std::collections::BTreeSet<isize>,
    errors: BTreeMap<isize, Error>,
    active: Option<Active>,
    /// Guest cell behind GetSystemIdCellPtr; 0 before its first use.
    system_id: usize,
}

pub(super) fn field(vm: &Runtime, value: &Value, name: &str) -> R<Value> {
    let Value::Struct(s) = value else {
        return Err(host(format!("expected struct for {name}")));
    };
    for (f, v) in s.fields.iter() {
        if vm.assembly(f.assembly)?.field(f.token)?.name == name {
            return Ok(v.clone());
        }
    }
    Err(host(format!("missing managed field {name}")))
}

fn record(e: &Engine, vm: &mut Runtime, name: &str, fields: &[(&str, Value)]) -> R<Value> {
    let layout = e.layouts.get(vm, name)?;
    let Value::Struct(mut s) = vm.default_value(&layout.ty)? else {
        return Err(host(format!("expected struct {name}")));
    };
    for (n, v) in fields {
        let f = layout
            .fields
            .iter()
            .find(|f| {
                vm.assembly(f.assembly)
                    .and_then(|a| a.field(f.token))
                    .is_ok_and(|d| d.name == *n)
            })
            .ok_or_else(|| host(format!("missing managed field {name}.{n}")));
        // Phases went away in 2022.2.
        if f.is_err() && *n == "NumPhases" {
            continue;
        }
        let f = f?;
        s.fields.insert(f.clone(), v.clone());
    }
    Ok(Value::Struct(s))
}

/// `JobHandle.jobGroup` became a `ulong` in 2022.2.
fn group_id(value: &Value) -> R<isize> {
    Ok(match value {
        Value::I64(id) => *id as isize,
        other => other.as_native_int()?,
    })
}

pub(in crate::native::bind) fn handle(e: &Engine, vm: &mut Runtime, id: isize) -> R<Value> {
    let blank = record(e, vm, HANDLE, &[])?;
    let group = match field(vm, &blank, "jobGroup")? {
        Value::I64(_) => Value::I64(id as i64),
        _ => Value::NativeInt(id),
    };
    record(e, vm, HANDLE, &[("jobGroup", group), ("version", Value::I32(0))])
}

/// Complete the job behind a caller's `JobHandle`.
pub(in crate::native::bind) fn wait(e: &Engine, vm: &mut Runtime, handle: &Value) -> R<()> {
    let value = deref(vm, handle)?;
    let group = group_id(&field(vm, &value, "jobGroup")?)?;
    complete(e, vm, group)
}

pub(super) fn transform_id(e: &Engine, vm: &mut Runtime, v: &Value) -> R<i32> {
    let value = deref(vm, v)?;
    let group = field(vm, &value, "hierarchy")?.as_native_int()?;
    let index = field(vm, &value, "index")?.as_i32()? as usize;
    let arrays = lock(&e.transform_arrays, "transform arrays")?;
    arrays
        .scheduler
        .active
        .as_ref()
        .filter(|a| a.group == group)
        .and_then(|a| a.ids.get(index))
        .copied()
        .ok_or_else(|| host("TransformAccess is outside its executing job"))
}

fn store(vm: &mut Runtime, address: usize, element: &TypeHandle, v: Value) -> R<()> {
    vm.write_byref(
        &ManagedByRef::Native {
            address,
            element: element.clone().into(),
            read_only: false,
        },
        v,
    )
}

fn boxed_ref(vm: &mut Runtime, ty: &TypeHandle, v: Value) -> R<(RootedObject, Value)> {
    let array = vm.new_array(ty.clone(), vec![v])?;
    Ok((
        vm.root(array)?,
        Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }),
    ))
}

impl Reflection {
    fn delegate(&self) -> R<Value> {
        let producer = self.producer.as_ref().ok_or_else(|| host("job type without a managed producer"))?;
        Ok(Value::Object(producer.object()))
    }
}

fn producer_invoke(vm: &mut Runtime, reflection: &Reflection) -> R<(Value, MethodHandle)> {
    producer_invoke_arity(vm, reflection, 5)
}

fn producer_invoke_arity(vm: &mut Runtime, reflection: &Reflection, arity: usize) -> R<(Value, MethodHandle)> {
    let delegate = reflection.delegate()?;
    let ty = vm.runtime_type(&delegate)?;
    let asm = vm.assembly(ty.assembly)?;
    let token = asm
        .type_def(ty.token)?
        .methods
        .iter()
        .copied()
        .find(|&t| asm.method(t).is_ok_and(|m| m.name == "Invoke" && m.signature.params.len() == arity))
        .ok_or_else(|| host("job producer lacks ExecuteJobFunction.Invoke"))?;
    let mut invoke = MethodHandle::new(ty.assembly, token);
    invoke.type_args = (ty.generic_args).into();
    Ok((delegate, invoke))
}

/// A single or parallel-for job: the one executor owns the whole range,
/// published as an `[begin, end)` pair GetWorkStealingRange consumes once.
fn execute_plain(e: &Engine, vm: &mut Runtime, job: Job) -> R<()> {
    let word = std::mem::size_of::<usize>();
    let length = job.length.unwrap_or(1).max(0);
    let buf = vm.allocate_domain_storage(8, word)?;
    let result = (|| {
        let i4 = TypeHandle::builtin(8);
        store(vm, buf, &i4, Value::I32(0))?;
        store(vm, buf + 4, &i4, Value::I32(length))?;
        let range_ty = e.managed_type(vm, RANGES)?;
        let ranges = record(e, vm, RANGES, &[
            ("StartEndIndex", Value::NativeInt(buf as isize)),
            ("NumJobs", Value::I32(1)),
            ("NumPhases", Value::I32(1)),
            ("BatchSize", Value::I32(length.max(1))),
            ("TotalIterationCount", Value::I32(length)),
        ])?;
        let (_job_root, data) = boxed_ref(vm, &job.reflection.job_ty, job.data)?;
        let (_range_root, range) = boxed_ref(vm, &range_ty, ranges)?;
        let (delegate, invoke) = producer_invoke(vm, &job.reflection)?;
        vm.invoke(invoke, &[delegate, data, Value::NativeInt(0), Value::NativeInt(0), range, Value::I32(0)])
            .map(|_| ())
    })();
    vm.release_domain_storage(buf)?;
    result
}

fn execute(e: &Engine, vm: &mut Runtime, group: isize, job: Job) -> R<()> {
    if job.array == 0 {
        return execute_plain(e, vm, job);
    }
    let refs = super::access(e, &Value::NativeInt(job.array), |a| Ok(a.ids.clone()))?;
    let w = e.world()?;
    let mut order = Vec::new();
    for (i, id) in refs.into_iter().enumerate() {
        if let Some(tr) = id.filter(|&id| w.tr(id).is_ok()) {
            let mut depth = 0usize;
            let mut root = tr;
            while let Some(p) = w.tr(root)?.parent {
                root = p;
                depth += 1;
            }
            order.push((root, depth, i, tr));
        }
    }
    drop(w);
    // Transforms in a hierarchy must see their parents' writes before children.
    order.sort_unstable();
    let count = order.len();
    let word = std::mem::size_of::<usize>();
    let stride = 2 * word; // TransformAccess: IntPtr hierarchy, Int32 index + native padding.
    let bytes = count
        .checked_mul(stride + 4)
        .and_then(|n| n.checked_add(word + 8))
        .ok_or_else(|| host("transform job buffer overflow"))?;
    let buf = vm.allocate_domain_storage(bytes, word)?;
    let result = (|| {
        let indices = buf + word + 8 + stride * count;
        let access = buf + word + 8;
        let i4 = TypeHandle::builtin(8);
        let range_ty = e.managed_type(vm, RANGES)?;
        let access_ty = e.managed_type(vm, ACCESS)?;
        store(
            vm,
            buf,
            &TypeHandle::builtin(0x18),
            Value::NativeInt(job.array),
        )?;
        store(vm, buf + word, &i4, Value::I32(0))?;
        store(vm, buf + word + 4, &i4, Value::I32(count as i32))?;
        for (k, &(_, _, i, _)) in order.iter().enumerate() {
            store(vm, indices + 4 * k, &i4, Value::I32(i as i32))?;
            let item = record(
                e,
                vm,
                ACCESS,
                &[
                    ("hierarchy", Value::NativeInt(group)),
                    ("index", Value::I32(k as i32)),
                ],
            )?;
            store(vm, access + stride * k, &access_ty, item)?;
        }
        let ranges = record(
            e,
            vm,
            RANGES,
            &[
                ("StartEndIndex", Value::NativeInt((buf + word) as isize)),
                ("NumJobs", Value::I32(1)),
                ("NumPhases", Value::I32(1)),
                ("BatchSize", Value::I32(count as i32)),
                ("TotalIterationCount", Value::I32(count as i32)),
            ],
        )?;
        let (_job_root, data) = boxed_ref(vm, &job.reflection.job_ty, job.data)?;
        let (_range_root, range) = boxed_ref(vm, &range_ty, ranges)?;
        let delegate = job.reflection.delegate()?;
        let ty = vm.runtime_type(&delegate)?;
        let asm = vm.assembly(ty.assembly)?;
        let token = asm
            .type_def(ty.token)?
            .methods
            .iter()
            .copied()
            .find(|&t| {
                asm.method(t)
                    .is_ok_and(|m| m.name == "Invoke" && m.signature.params.len() == 5)
            })
            .ok_or_else(|| host("transform job producer lacks ExecuteJobFunction.Invoke"))?;
        let mut invoke = MethodHandle::new(ty.assembly, token);
        invoke.type_args = (ty.generic_args).into();
        let ids = order.into_iter().map(|(_, _, _, tr)| tr).collect();
        lock(&e.transform_arrays, "transform arrays")?
            .scheduler
            .active = Some(Active {
            group,
            array: job.array,
            indices,
            access,
            ids,
        });
        let result = vm.invoke(
            invoke,
            &[
                delegate,
                data,
                Value::NativeInt(buf as isize),
                Value::NativeInt(0),
                range,
                Value::I32(0),
            ],
        );
        lock(&e.transform_arrays, "transform arrays")?
            .scheduler
            .active = None;
        result.map(|_| ())
    })();
    vm.release_domain_storage(buf)?;
    result
}

// DSP request jobs are run by the graph mixer, not by flushing ordinary jobs.
pub(in crate::native::bind) fn external_fence(e: &Engine) -> R<isize> {
    let mut arrays = lock(&e.transform_arrays, "transform arrays")?;
    let s = &mut arrays.scheduler;
    s.next = s.next.checked_add(1).ok_or_else(|| host("job handle limit"))?;
    s.external.insert(s.next);
    Ok(s.next)
}
pub(in crate::native::bind) fn signal_fence(e: &Engine, group: isize) -> R<()> {
    if group != 0 {
        lock(&e.transform_arrays, "transform arrays")?.scheduler.external.remove(&group);
    }
    Ok(())
}

fn complete(e: &Engine, vm: &mut Runtime, group: isize) -> R<()> {
    let mut chain = Vec::new();
    {
        let arrays = lock(&e.transform_arrays, "transform arrays")?;
        let s = &arrays.scheduler;
        if group < 0 || group > s.next || s.active.is_some() {
            return Err(host("invalid or reentrant job completion"));
        }
        let mut id = group;
        while id != 0 {
            if s.external.contains(&id) {
                return Err(host("job is waiting for the DSP mixer"));
            }
            if let Some(error) = s.errors.get(&id) {
                return Err(error.clone());
            }
            let Some(job) = s.pending.get(&id) else { break };
            chain.push(id);
            id = job.depends;
        }
    }
    for id in chain.into_iter().rev() {
        let Some(job) = lock(&e.transform_arrays, "transform arrays")?
            .scheduler
            .pending
            .remove(&id)
        else {
            continue;
        };
        if let Err(error) = execute(e, vm, id, job) {
            lock(&e.transform_arrays, "transform arrays")?
                .scheduler
                .errors
                .insert(id, error.clone());
            return Err(error);
        }
    }
    Ok(())
}

/// The job struct type of a reflection-data handle.
pub(super) fn reflection_type(e: &Engine, handle: isize) -> R<TypeHandle> {
    let arrays = lock(&e.transform_arrays, "transform arrays")?;
    let i = usize::try_from(handle - 1).map_err(|_| host("invalid job reflection data"))?;
    arrays.scheduler.reflections.get(i).map(|r| r.job_ty.clone()).ok_or_else(|| host("invalid job reflection data"))
}

/// Run a reflection's producer on job data held in native memory at
/// `address` with the two pointer arguments its ExecuteJobFunction takes
/// (animation jobs: the AnimationStream address and the method index).
pub(super) fn run_producer(e: &Engine, vm: &mut Runtime, handle: isize, address: usize, arg0: isize, arg1: isize) -> R<()> {
    let reflection = {
        let arrays = lock(&e.transform_arrays, "transform arrays")?;
        let i = usize::try_from(handle - 1).map_err(|_| host("invalid job reflection data"))?;
        arrays.scheduler.reflections.get(i).cloned().ok_or_else(|| host("invalid job reflection data"))?
    };
    let range_ty = e.managed_type(vm, RANGES)?;
    let ranges = record(e, vm, RANGES, &[("NumJobs", Value::I32(1)), ("NumPhases", Value::I32(1)), ("BatchSize", Value::I32(1)), ("TotalIterationCount", Value::I32(1))])?;
    let (_range_root, range) = boxed_ref(vm, &range_ty, ranges)?;
    // The job runs on a copy that is stored back afterwards.
    let value = vm.native_typed_read(address, &reflection.job_ty)?;
    let (_job_root, data) = boxed_ref(vm, &reflection.job_ty, value)?;
    let (delegate, invoke) = producer_invoke(vm, &reflection)?;
    let result = vm.invoke(invoke, &[delegate, data.clone(), Value::NativeInt(arg0), Value::NativeInt(arg1), range, Value::I32(0)]).map(|_| ());
    let Value::ByRef(r) = &data else { return result };
    let after = vm.read_byref(r)?;
    vm.native_typed_write(address, &reflection.job_ty, &after)?;
    result
}

/// Run a two-struct producer (`ExecuteJobFunction(ref TUpdate, ref TKernel,
/// IntPtr, IntPtr, ref JobRanges, int)`, DSPGraph kernel updates) on the
/// job at `first` and the job of reflection `second` at `second_address`.
pub(super) fn run_producer2(e: &Engine, vm: &mut Runtime, handle: isize, first: usize, second: isize, second_address: usize, arg0: isize, arg1: isize) -> R<()> {
    let pick = |h: isize| -> R<Reflection> {
        let arrays = lock(&e.transform_arrays, "transform arrays")?;
        let i = usize::try_from(h - 1).map_err(|_| host("invalid job reflection data"))?;
        arrays.scheduler.reflections.get(i).cloned().ok_or_else(|| host("invalid job reflection data"))
    };
    let (reflection, other) = (pick(handle)?, pick(second)?);
    let range_ty = e.managed_type(vm, RANGES)?;
    let ranges = record(e, vm, RANGES, &[("NumJobs", Value::I32(1)), ("NumPhases", Value::I32(1)), ("BatchSize", Value::I32(1)), ("TotalIterationCount", Value::I32(1))])?;
    let (_range_root, range) = boxed_ref(vm, &range_ty, ranges)?;
    let a = vm.native_typed_read(first, &reflection.job_ty)?;
    let (_a_root, a_ref) = boxed_ref(vm, &reflection.job_ty, a)?;
    let b = vm.native_typed_read(second_address, &other.job_ty)?;
    let (_b_root, b_ref) = boxed_ref(vm, &other.job_ty, b)?;
    let (delegate, invoke) = producer_invoke_arity(vm, &reflection, 6)?;
    let result = vm.invoke(invoke, &[delegate, a_ref.clone(), b_ref.clone(), Value::NativeInt(arg0), Value::NativeInt(arg1), range, Value::I32(0)]).map(|_| ());
    for (r, address, ty) in [(&a_ref, first, &reflection.job_ty), (&b_ref, second_address, &other.job_ty)] {
        if let Value::ByRef(r) = r {
            let after = vm.read_byref(r)?;
            vm.native_typed_write(address, ty, &after)?;
        }
    }
    result
}

pub(crate) fn flush(e: &Engine, vm: &mut Runtime) -> R<()> {
    loop {
        let id = lock(&e.transform_arrays, "transform arrays")?
            .scheduler
            .pending
            .first_key_value()
            .map(|(&id, _)| id);
        let Some(id) = id else { return Ok(()) };
        complete(e, vm, id)?;
    }
}

/// Queue a single or parallel-for job; immediate mode runs it at once.
fn schedule_plain(e: &Engine, vm: &mut Runtime, parameters: &Value, length: Option<i32>) -> R<Value> {
    let params = deref(vm, parameters)?;
    let k = field(vm, &params, "ReflectionData")?.as_native_int()?;
    let reflection = lock(&e.transform_arrays, "transform arrays")?
        .scheduler
        .reflections
        .get(k.wrapping_sub(1) as usize)
        .cloned()
        .ok_or_else(|| host("invalid Unity job reflection handle"))?;
    let depends = group_id(&field(vm, &field(vm, &params, "Dependency")?, "jobGroup")?)?;
    let address = field(vm, &params, "JobDataPtr")?.as_native_int()? as usize;
    let data = vm.native_typed_read(address, &reflection.job_ty)?;
    let mode = field(vm, &params, "ScheduleMode")?.as_i32()?;
    let id = {
        let mut arrays = lock(&e.transform_arrays, "transform arrays")?;
        let s = &mut arrays.scheduler;
        if depends < 0 || depends > s.next {
            return Err(host("invalid job dependency"));
        }
        let id = s.next.checked_add(1).ok_or_else(|| host("job handle limit"))?;
        s.next = id;
        s.pending.insert(id, Job { reflection, data, array: 0, length, depends });
        id
    };
    // A job scheduled from inside another job's Execute runs when completed.
    if mode == 0 && lock(&e.transform_arrays, "transform arrays")?.scheduler.active.is_none() {
        complete(e, vm, id)?;
    }
    handle(e, vm, id)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, UTILITY, &["Schedule_Injected"], 2, true, |e, vm, a| {
        let h = schedule_plain(e, vm, &a[0], None)?;
        put(vm, &a[1], h)?;
        Ok(None)
    });
    on(vm, e, UTILITY, &["ScheduleParallelFor_Injected"], 4, true, |e, vm, a| {
        let h = schedule_plain(e, vm, &a[0], Some(a[1].as_i32()?))?;
        put(vm, &a[3], h)?;
        Ok(None)
    });
    on(vm, e, UTILITY, &["GetWorkStealingRange"], 4, true, |_, vm, a| {
        let ranges = deref(vm, &a[0])?;
        let pair = field(vm, &ranges, "StartEndIndex")?.as_native_int()? as usize;
        let i4 = TypeHandle::builtin(8);
        let begin = vm.native_typed_read(pair, &i4)?.as_i32()?;
        let end = vm.native_typed_read(pair + 4, &i4)?.as_i32()?;
        if begin >= end {
            return Ok(Some(Value::I32(0)));
        }
        store(vm, pair, &i4, Value::I32(end))?;
        put(vm, &a[2], Value::I32(begin))?;
        put(vm, &a[3], Value::I32(end))?;
        Ok(Some(Value::I32(1)))
    });
    for arity in [5usize, 6] {
        on(vm, e, UTILITY, &["CreateJobReflectionData"], arity, true, move |e, vm, a| {
            // The producer receives the wrapper type `JobDataPtr` addresses.
            let job_ty = vm.type_of_object(&a[0])?.ok_or_else(|| host("job reflection requires a concrete type"))?;
            let functions = &a[arity - 3..];
            let producer = if functions[0].is_null() { None } else { Some(Arc::new(vm.root(functions[0].as_object()?)?)) };
            // This registration admits the standard producer ABI with one executor.
            if !functions[1].is_null() || !functions[2].is_null() {
                return Err(host("multiple Unity job producer functions are unsupported"));
            }
            let kind = if arity == 6 { Some(a[2].as_i32()?) } else { None };
            let mut arrays = lock(&e.transform_arrays, "transform arrays")?;
            arrays.scheduler.reflections.push(Reflection { job_ty, producer, kind });
            Ok(Some(Value::NativeInt(arrays.scheduler.reflections.len() as isize)))
        });
    }
    // The read-only form adds a batch size; one executor takes every index.
    for (name, arity) in [("ScheduleParallelForTransform_Injected", 3usize), ("ScheduleParallelForTransformReadOnly_Injected", 4)] {
      on(
        vm,
        e,
        UTILITY,
        &[name],
        arity,
        true,
        move |e, vm, a| {
            let params = deref(vm, &a[0])?;
            let k = field(vm, &params, "ReflectionData")?.as_native_int()?;
            let reflection = lock(&e.transform_arrays, "transform arrays")?
                .scheduler
                .reflections
                .get(k.wrapping_sub(1) as usize)
                .cloned()
                .ok_or_else(|| host("invalid Unity job reflection handle"))?;
            if reflection.kind.is_some_and(|kind| kind != 1) {
                return Err(host("expected a parallel-for transform producer"));
            }
            let depends = group_id(&field(vm, &field(vm, &params, "Dependency")?, "jobGroup")?)?;
            let address = field(vm, &params, "JobDataPtr")?.as_native_int()? as usize;
            let data = vm.native_typed_read(address, &reflection.job_ty)?;
            let mode = field(vm, &params, "ScheduleMode")?.as_i32()?;
            let array = a[1].as_native_int()?;
            let id = {
                let mut arrays = lock(&e.transform_arrays, "transform arrays")?;
                if !arrays.live.contains_key(&array) {
                    return Err(host("released transform array scheduled"));
                }
                let s = &mut arrays.scheduler;
                if s.active.is_some() || depends < 0 || depends > s.next {
                    return Err(host("invalid dependency or nested job scheduling"));
                }
                let id = s
                    .next
                    .checked_add(1)
                    .ok_or_else(|| host("job handle limit"))?;
                s.next = id;
                s.pending.insert(
                    id,
                    Job {
                        reflection,
                        data,
                        array,
                        length: None,
                        depends,
                    },
                );
                id
            };
            if mode == 0 {
                complete(e, vm, id)?;
            }
            let result = handle(e, vm, id)?;
            put(vm, &a[arity - 1], result)?;
            Ok(None)
        },
      );
    }
    for (name, indices) in [
        ("GetSortedToUserIndex", true),
        ("GetSortedTransformAccess", false),
    ] {
        on(
            vm,
            e,
            "UnityEngine.Jobs.TransformAccessArray",
            &[name],
            1,
            true,
            move |e, _, a| {
                let array = a[0].as_native_int()?;
                let arrays = lock(&e.transform_arrays, "transform arrays")?;
                let frame = arrays
                    .scheduler
                    .active
                    .as_ref()
                    .filter(|v| v.array == array)
                    .ok_or_else(|| host("sorted transforms requested outside a job"))?;
                Ok(Some(Value::NativeInt(
                    if indices { frame.indices } else { frame.access } as isize,
                )))
            },
        );
    }
    on(
        vm,
        e,
        UTILITY,
        &["get_IsExecutingJob"],
        0,
        true,
        |e, _, _| {
            Ok(Some(Value::I32(i32::from(
                lock(&e.transform_arrays, "transform arrays")?
                    .scheduler
                    .active
                    .is_some(),
            ))))
        },
    );
    on(
        vm,
        e,
        HANDLE,
        &["ScheduleBatchedJobs"],
        0,
        true,
        |e, vm, _| {
            flush(e, vm)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        HANDLE,
        &["ScheduleBatchedJobsAndComplete"],
        1,
        true,
        |e, vm, a| {
            let h = deref(vm, &a[0])?;
            complete(e, vm, group_id(&field(vm, &h, "jobGroup")?)?)?;
            let empty = handle(e, vm, 0)?;
            vm.write_byref(byref(&a[0])?, empty)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        HANDLE,
        &["ScheduleBatchedJobsAndIsCompleted"],
        1,
        true,
        |e, vm, a| {
            let h = deref(vm, &a[0])?;
            let id = group_id(&field(vm, &h, "jobGroup")?)?;
            if lock(&e.transform_arrays, "transform arrays")?.scheduler.external.contains(&id) {
                return Ok(Some(Value::I32(0)));
            }
            complete(e, vm, id)?;
            Ok(Some(Value::I32(1)))
        },
    );

    // Combining handles completes the inputs: jobs run synchronously when
    // completed or flushed, so the combined handle is already complete.
    fn group_of(vm: &mut Runtime, h: &Value) -> R<isize> {
        let h = deref(vm, h)?;
        group_id(&field(vm, &h, "jobGroup")?)
    }
    for (name, n) in [("CombineDependenciesInternal2_Injected", 2usize), ("CombineDependenciesInternal3_Injected", 3)] {
        on(vm, e, HANDLE, &[name], n + 1, true, move |e, vm, a| {
            for h in &a[..n] {
                let g = group_of(vm, h)?;
                complete(e, vm, g)?;
            }
            let empty = handle(e, vm, 0)?;
            put(vm, &a[n], empty)?;
            Ok(None)
        });
    }
    // JobHandle arrays in guest memory: (IntPtr jobGroup, int version).
    fn handle_array(vm: &mut Runtime, ptr: &Value, count: &Value) -> R<Vec<isize>> {
        let (base, n) = (ptr.as_native_int()? as usize, count.as_i32()?.max(0) as usize);
        let stride = std::mem::size_of::<usize>() * 2;
        (0..n).map(|i| {
            let raw = vm.read_native(base + i * stride, std::mem::size_of::<usize>())?;
            Ok(isize::from_le_bytes(raw.try_into().map_err(|_| host("job handle read"))?))
        }).collect()
    }
    on(vm, e, HANDLE, &["CombineDependenciesInternalPtr_Injected"], 3, true, |e, vm, a| {
        for g in handle_array(vm, &a[0], &a[1])? {
            complete(e, vm, g)?;
        }
        let empty = handle(e, vm, 0)?;
        put(vm, &a[2], empty)?;
        Ok(None)
    });
    on(vm, e, HANDLE, &["ScheduleBatchedJobsAndCompleteAll"], 2, true, |e, vm, a| {
        for g in handle_array(vm, &a[0], &a[1])? {
            complete(e, vm, g)?;
        }
        Ok(None)
    });
    // IJobParallelForDefer: the iteration count is the list's length (the
    // int after the list's data pointer) when the job is scheduled.
    on(vm, e, UTILITY, &["ScheduleParallelForDeferArraySize_Injected"], 5, true, |e, vm, a| {
        let list = a[2].as_native_int()? as usize;
        let length = if list == 0 { 0 } else {
            let raw = vm.read_native(list + std::mem::size_of::<usize>(), 4)?;
            i32::from_le_bytes(raw.try_into().map_err(|_| host("deferred list length"))?).max(0)
        };
        let h = schedule_plain(e, vm, &a[0], Some(length))?;
        put(vm, &a[4], h)?;
        Ok(None)
    });
    // Jobs execute synchronously on the main thread: one logical worker
    // (the managed setter accepts 1…maximum), no job compiler.
    on(vm, e, UTILITY, &["GetJobQueueWorkerThreadCount", "get_JobWorkerMaximumCount"], 0, true, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, UTILITY, &["SetJobQueueMaximumActiveThreadCount"], 1, true, |_, _, _| Ok(None));
    on(vm, e, UTILITY, &["ResetJobWorkerCount"], 0, true, |_, _, _| Ok(None));
    on(vm, e, UTILITY, &["get_JobCompilerEnabled"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, UTILITY, &["set_JobCompilerEnabled"], 1, true, |_, _, _| Ok(None));
    on(vm, e, UTILITY, &["get_JobDebuggerEnabled", "GetJobBatchingEnabled"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, UTILITY, &["set_JobDebuggerEnabled"], 1, true, |_, _, _| Ok(None));
    // The main thread is index 0, followed by the logical worker.
    on(vm, e, UTILITY, &["get_ThreadIndex"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, UTILITY, &["get_ThreadIndexCount"], 0, true, |_, _, _| Ok(Some(Value::I32(2))));
    // Entities notes the executing system here for job diagnostics.
    on(vm, e, UTILITY, &["GetSystemIdCellPtr"], 0, true, |e, vm, _| {
        let known = lock(&e.transform_arrays, "transform arrays")?.scheduler.system_id;
        if known != 0 {
            return Ok(Some(Value::NativeInt(known as isize)));
        }
        let cell = vm.allocate_domain_storage(4, 4)?;
        lock(&e.transform_arrays, "transform arrays")?.scheduler.system_id = cell;
        Ok(Some(Value::NativeInt(cell as isize)))
    });
    on(vm, e, UTILITY, &["ClearSystemIds"], 0, true, |_, _, _| Ok(None));
    on(vm, e, UTILITY, &["GetSystemIdMappings"], 3, true, |_, _, _| Ok(Some(Value::I32(0))));
    on(vm, e, HANDLE, &["CheckFenceIsDependencyOrDidSyncFence_Injected"], 2, true, |e, vm, a| {
        let (mut job, wanted) = (group_of(vm, &a[0])?, group_of(vm, &a[1])?);
        let arrays = lock(&e.transform_arrays, "transform arrays")?;
        let pending = &arrays.scheduler.pending;
        // A finished job is synchronized with everyone.
        let mut found = !pending.contains_key(&wanted);
        while !found && let Some(next) = pending.get(&job) {
            found = job == wanted;
            job = next.depends;
        }
        Ok(Some(Value::I32(i32::from(found))))
    });
    // Safety-system range patching only matters to the job debugger.
    on(vm, e, UTILITY, &["PatchBufferMinMaxRanges"], 4, true, |_, _, _| Ok(None));
}
