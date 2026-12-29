//! Blocking/bounding over the real managed IProducerConsumerCollection<T>.
//!
//! Permits and in-flight reservations are traced fields. A wait parks through
//! the domain gate and is notified by producers, consumers, completion or a
//! registered cancellation callback; no native address represents a collection.
//! Module functions keep this body out of Runtime's shared codegen grouping,
//! including the constrained per-object GOT used by some 32-bit targets.
use super::*;
use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

const BLOCKING: &str = "System.Collections.Concurrent.BlockingCollection`1";
const CONSUMING: &str =
    "System.Collections.Concurrent.BlockingCollection`1+<GetConsumingEnumerable>d__68";
const PRODUCER: &str = "System.Collections.Concurrent.IProducerConsumerCollection`1";
const STORE: u32 = 0xfb11_0001;
const CAPACITY: u32 = 0xfb11_0002;
const OCCUPIED: u32 = 0xfb11_0003;
const FREE: u32 = 0xfb11_0004;
const ADDERS: u32 = 0xfb11_0005;
const COMPLETING: u32 = 0xfb11_0006;
const DISPOSED: u32 = 0xfb11_0007;
const WAITERS: u32 = 0xfb11_0008;
const TAKERS: u32 = 0xfb11_0009;
const ITER_OWNER: u32 = 0xfb11_0020;
const ITER_TOKEN: u32 = 0xfb11_0021;
const ITER_CURRENT: u32 = 0xfb11_0022;
const ITER_STATE: u32 = 0xfb11_0023;
const ITER_THREAD: u32 = 0xfb11_0024;
const ITER_TEMP: u32 = 0xfb11_0025;

fn state(message: &str) -> Trap {
    managed("System.InvalidOperationException", message).into()
}

#[derive(Clone)]
struct WaitOptions {
    milliseconds: i32,
    token: Value,
}

fn bc_parameter(vm: &mut Runtime, name: &str, parameter: &str) -> Trap {
    vm.completion_parameter_error(name, parameter)
}

fn bc_shape(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    instance: bool,
    parameters: &[TypeHandle],
    returned: &TypeHandle,
) -> bool {
    let s = &e.signature;
    s.has_this == instance
        && !s.explicit_this
        && s.calling_convention == 0
        && s.sentinel.is_none()
        && s.generic_arity == 0
        && e.method_args.is_empty()
        && args.len() == parameters.len() + usize::from(instance)
        && s.params.len() == parameters.len()
        && s.params.iter().zip(parameters).all(|(actual, expected)| {
            vm.linq_signature_type_kind(e, actual, 0)
                && vm
                    .resolve_sig(e.assembly, actual, &e.owner.generic_args, &[])
                    .as_ref()
                    .ok()
                    == Some(expected)
        })
        && vm.linq_signature_type_kind(e, &s.return_type, 0)
        && vm
            .resolve_sig(e.assembly, &s.return_type, &e.owner.generic_args, &[])
            .as_ref()
            .ok()
            == Some(returned)
}

fn bc_enum_shape(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    element: &TypeHandle,
) -> bool {
    vm.linq_signature_type_kind(e, &e.signature.return_type, 0)
        && vm.cc_enum_signature(e, args, element, false)
}

fn bc_base(vm: &mut Runtime, mut ty: TypeHandle) -> Result<Option<TypeHandle>> {
    for _ in 0..128 {
        if ty.is_builtin() {
            return Ok(
                (vm.base_type_name(&ty)? == BLOCKING && ty.generic_args.len() == 1).then_some(ty),
            );
        }
        let Some(base) = vm.assembly(ty.assembly)?.type_def(ty.token)?.extends else {
            return Ok(None);
        };
        ty = vm.resolve_type(ty.assembly, base, &ty.generic_args, &[])?;
    }
    Err(invalid("BlockingCollection base chain exceeds its limit"))
}

fn bc_open(vm: &Runtime, object: ObjectRef) -> VmResult<()> {
    if vm.cc_number(object, DISPOSED)? != 0 {
        Err(managed(
            "System.ObjectDisposedException",
            "BlockingCollection is disposed",
        )
        .into())
    } else {
        Ok(())
    }
}

fn bc_complete(vm: &Runtime, object: ObjectRef) -> Result<bool> {
    Ok(vm.cc_number(object, COMPLETING)? != 0 && vm.cc_number(object, ADDERS)? == 0)
}

fn bc_finished(vm: &Runtime, object: ObjectRef) -> Result<bool> {
    Ok(bc_complete(vm, object)? && vm.cc_number(object, OCCUPIED)? == 0)
}

fn bc_check_token(vm: &mut Runtime, token: &Value) -> VmResult<()> {
    if vm.semaphore_token_cancelled(token)? {
        Err(Trap::Exception(
            vm.semaphore_cancellation_error(token.clone())?,
        ))
    } else {
        Ok(())
    }
}

fn bc_storage_call(
    vm: &mut Runtime,
    object: ObjectRef,
    element: &TypeHandle,
    name: &str,
    params: Vec<TypeSig>,
    returned: TypeSig,
    args: &[Value],
) -> VmResult<Option<Value>> {
    let source = vm.cc_get(object, STORE)?;
    vm.linq_interface(
        source,
        PRODUCER,
        vec![element.clone()],
        name,
        params,
        returned,
        args,
    )
}

fn bc_out(vm: &mut Runtime, value: &Value, element: &TypeHandle) -> Result<ManagedByRef> {
    let Value::ByRef(address) = value else {
        return Err(invalid(
            "BlockingCollection requires a writable output reference",
        ));
    };
    let mut owner = address;
    while let ManagedByRef::StructField { parent, .. } = owner {
        owner = parent;
    }
    if matches!(owner, ManagedByRef::StringElement { .. })
        || matches!(owner, ManagedByRef::Static(field) if field.owner.is_builtin())
    {
        return Err(invalid("BlockingCollection output reference is readonly"));
    }
    let previous = vm.read_byref(address)?;
    if !vm.value_fits(&previous, element)? {
        return Err(invalid("BlockingCollection output type differs from T"));
    }
    Ok(address.clone())
}

fn bc_initialize(
    vm: &mut Runtime,
    object: ObjectRef,
    element: &TypeHandle,
    source: Option<Value>,
    capacity: Option<i32>,
) -> VmResult<()> {
    if source
        .as_ref()
        .is_some_and(|source| matches!(source, Value::Null))
    {
        return Err(bc_parameter(
            vm,
            "System.ArgumentNullException",
            "collection",
        ));
    }
    if capacity.is_some_and(|value| value <= 0) {
        return Err(bc_parameter(
            vm,
            "System.ArgumentOutOfRangeException",
            "boundedCapacity",
        ));
    }
    let capacity = capacity.unwrap_or(-1);
    let source = if let Some(source) = source {
        let contract = vm.cc_generic(PRODUCER, std::slice::from_ref(element));
        if !vm.assignable(&source, &contract)? {
            return Err(invalid(
                "BlockingCollection storage does not implement its closed interface",
            )
            .into());
        }
        source
    } else {
        let ty = vm.cc_generic(QUEUE, std::slice::from_ref(element));
        let storage = vm.new_object(&ty)?;
        let _root = vm.heap.root(storage)?;
        vm.linq_interface(
            Value::Object(storage),
            QUEUE,
            vec![element.clone()],
            ".ctor",
            vec![],
            TypeSig::Void,
            &[],
        )?;
        Value::Object(storage)
    };
    let _root = vm.heap.root(source.as_object()?)?;
    let count = vm
        .linq_interface(
            source.clone(),
            "System.Collections.ICollection",
            vec![],
            "get_Count",
            vec![],
            TypeSig::I4,
            &[],
        )?
        .ok_or_else(|| invalid("ICollection.Count returned void"))?
        .as_i32()?;
    if capacity >= 0 && count > capacity {
        return Err(managed(
            "System.ArgumentException",
            "collection count exceeds bounded capacity",
        )
        .into());
    }
    if count < 0 || capacity >= 0 && capacity.checked_sub(count).is_none() {
        return Err(bc_parameter(
            vm,
            "System.ArgumentOutOfRangeException",
            "initialCount",
        ));
    }
    for (field, value) in [
        (STORE, source),
        (CAPACITY, Value::I32(capacity)),
        (OCCUPIED, Value::I32(count)),
        (
            FREE,
            Value::I32(if capacity < 0 { -1 } else { capacity - count }),
        ),
        (ADDERS, Value::I32(0)),
        (TAKERS, Value::I32(0)),
        (COMPLETING, Value::I32(0)),
        (DISPOSED, Value::I32(0)),
        (WAITERS, Value::I32(0)),
    ] {
        vm.cc_put(object, field, value)?;
    }
    Ok(())
}

fn bc_waiter(vm: &mut Runtime, owners: &[ObjectRef], token: &Value) -> VmResult<ObjectRef> {
    crate::platform::require_blocking_waits()?;
    // Any permits duplicate collections. Preflight the cumulative count
    // before publishing any reservation, including repeated owners.
    let mut counts = std::collections::HashMap::new();
    for &owner in owners {
        let previous = match counts.get(&owner) {
            Some(&count) => count,
            None => vm.cc_number(owner, WAITERS)?,
        };
        let next = previous
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("BlockingCollection wait count overflow".into()))?;
        counts.insert(owner, next);
    }
    let ty = vm.builtin_type("UnityClr.BlockingCollectionWaiter");
    let waiter = vm.cc_instance(ty, vec![(ITER_TOKEN, token.clone())])?;
    let _root = vm.heap.root(waiter)?;
    for (owner, next) in counts {
        vm.cc_put(owner, WAITERS, Value::I32(next))?;
    }
    if let Err(error) = vm.blocking_register_cancellation(waiter, token) {
        bc_unwait(vm, owners, waiter)?;
        return Err(error);
    }
    Ok(waiter)
}

fn bc_unwait(vm: &mut Runtime, owners: &[ObjectRef], waiter: ObjectRef) -> VmResult<()> {
    vm.semaphore_disarm_wait(waiter)?;
    for &owner in owners {
        let count = vm.cc_number(owner, WAITERS)?;
        if count <= 0 {
            return Err(invalid("BlockingCollection waiter count is inconsistent").into());
        }
        vm.cc_put(owner, WAITERS, Value::I32(count - 1))?;
    }
    vm.cc_put(waiter, ITER_TOKEN, Value::Null)?;
    Ok(())
}

fn bc_deadline(milliseconds: i32) -> Result<Option<Instant>> {
    if milliseconds < 0 {
        Ok(None)
    } else {
        crate::platform::deadline_after(Duration::from_millis(milliseconds as u64)).map(Some)
    }
}

fn bc_remaining(deadline: Option<Instant>) -> Result<Option<Duration>> {
    deadline
        .map(|limit| Ok(limit.saturating_duration_since(crate::platform::instant_now()?)))
        .transpose()
}

fn bc_try_add(
    vm: &mut Runtime,
    object: ObjectRef,
    element: &TypeHandle,
    value: Value,
    options: &WaitOptions,
) -> VmResult<bool> {
    bc_open(vm, object)?;
    bc_check_token(vm, &options.token)?;
    if bc_complete(vm, object)? {
        return Err(state("BlockingCollection adding is complete"));
    }
    if !vm.value_fits(&value, element)? {
        return Err(invalid("BlockingCollection item has the wrong type").into());
    }
    let mut waiter = None;
    let mut deadline = None;
    let outcome = (|| {
        loop {
            vm.cc_charge(1)?;
            bc_check_token(vm, &options.token)?;
            bc_open(vm, object)?;
            if bc_complete(vm, object)? {
                return Err(state("BlockingCollection adding completed while waiting"));
            }
            let free = vm.cc_number(object, FREE)?;
            if free != 0 {
                break;
            }
            if options.milliseconds == 0 {
                return Ok(false);
            }
            if waiter.is_none() {
                deadline = bc_deadline(options.milliseconds)?;
                let pending = bc_waiter(vm, &[object], &options.token)?;
                vm.transient_roots.push(Value::Object(pending));
                waiter = Some(pending);
                continue;
            }
            let remaining = bc_remaining(deadline)?;
            if remaining.is_some_and(|duration| duration.is_zero()) {
                return Ok(false);
            }
            vm.thread_wait_park(remaining)?;
        }
        while vm.cc_number(object, COMPLETING)? != 0 {
            if bc_complete(vm, object)? {
                return Err(state("BlockingCollection adding is complete"));
            }
            vm.cc_charge(1)?;
            vm.thread_wait_park(None)?;
        }
        let adders = vm
            .cc_number(object, ADDERS)?
            .checked_add(1)
            .ok_or_else(|| {
                Error::ResourceLimit("BlockingCollection add reservation overflow".into())
            })?;
        let free = vm.cc_number(object, FREE)?;
        if free > 0 {
            vm.cc_put(object, FREE, Value::I32(free - 1))?;
        }
        vm.cc_put(object, ADDERS, Value::I32(adders))?;
        let mut committed = false;
        let attempt = (|| {
            bc_check_token(vm, &options.token)?;
            committed = bc_storage_call(
                vm,
                object,
                element,
                "TryAdd",
                vec![TypeSig::Var(0)],
                TypeSig::Bool,
                std::slice::from_ref(&value),
            )?
            .ok_or_else(|| invalid("IProducerConsumerCollection.TryAdd returned void"))?
            .as_i32()?
                != 0;
            if !committed {
                return Err(state(
                    "BlockingCollection underlying collection rejected the item",
                ));
            }
            Ok(true)
        })();
        vm.complete_with_cleanup(attempt, &[Value::Object(object), value.clone()], |vm| {
            if committed {
                let count = vm
                    .cc_number(object, OCCUPIED)?
                    .checked_add(1)
                    .ok_or_else(|| {
                        managed(
                            "System.SemaphoreFullException",
                            "BlockingCollection occupied count overflow",
                        )
                    })?;
                vm.cc_put(object, OCCUPIED, Value::I32(count))?;
            } else if vm.cc_number(object, CAPACITY)? >= 0 {
                let free = vm.cc_number(object, FREE)?.checked_add(1).ok_or_else(|| {
                    managed(
                        "System.SemaphoreFullException",
                        "BlockingCollection free count overflow",
                    )
                })?;
                vm.cc_put(object, FREE, Value::I32(free))?;
            }
            let active = vm.cc_number(object, ADDERS)?;
            vm.cc_put(object, ADDERS, Value::I32(active - 1))?;
            vm.thread_notify();
            Ok(())
        })
    })();
    if let Some(waiter) = waiter {
        vm.complete_with_cleanup(
            outcome,
            &[Value::Object(object), Value::Object(waiter)],
            |vm| bc_unwait(vm, &[object], waiter),
        )
    } else {
        outcome
    }
}

fn bc_try_take(
    vm: &mut Runtime,
    object: ObjectRef,
    element: &TypeHandle,
    output: &Value,
    options: &WaitOptions,
) -> VmResult<bool> {
    bc_open(vm, object)?;
    let address = bc_out(vm, output, element)?;
    let empty = vm.default_value(element)?;
    vm.write_byref(&address, empty)?;
    bc_check_token(vm, &options.token)?;
    let mut waiter = None;
    let mut deadline = None;
    let outcome = (|| {
        loop {
            vm.cc_charge(1)?;
            bc_check_token(vm, &options.token)?;
            bc_open(vm, object)?;
            if bc_finished(vm, object)? {
                return Ok(false);
            }
            if vm.cc_number(object, OCCUPIED)? > 0 {
                break;
            }
            if options.milliseconds == 0 {
                return Ok(false);
            }
            if waiter.is_none() {
                deadline = bc_deadline(options.milliseconds)?;
                let pending = bc_waiter(vm, &[object], &options.token)?;
                vm.transient_roots.push(Value::Object(pending));
                waiter = Some(pending);
                continue;
            }
            let remaining = bc_remaining(deadline)?;
            if remaining.is_some_and(|duration| duration.is_zero()) {
                return Ok(false);
            }
            vm.thread_wait_park(remaining)?;
        }
        let count = vm.cc_number(object, OCCUPIED)?;
        let takers = vm
            .cc_number(object, TAKERS)?
            .checked_add(1)
            .ok_or_else(|| {
                Error::ResourceLimit("BlockingCollection take reservation overflow".into())
            })?;
        vm.cc_put(object, OCCUPIED, Value::I32(count - 1))?;
        vm.cc_put(object, TAKERS, Value::I32(takers))?;
        let mut committed = false;
        let attempt = (|| {
            bc_check_token(vm, &options.token)?;
            committed = bc_storage_call(
                vm,
                object,
                element,
                "TryTake",
                vec![TypeSig::ByRef(Box::new(TypeSig::Var(0)))],
                TypeSig::Bool,
                std::slice::from_ref(output),
            )?
            .ok_or_else(|| invalid("IProducerConsumerCollection.TryTake returned void"))?
            .as_i32()?
                != 0;
            if !committed {
                return Err(state(
                    "BlockingCollection underlying collection was modified outside its wrapper",
                ));
            }
            Ok(true)
        })();
        vm.complete_with_cleanup(attempt, &[Value::Object(object), output.clone()], |vm| {
            if committed {
                if vm.cc_number(object, CAPACITY)? >= 0 {
                    let free = vm.cc_number(object, FREE)?.checked_add(1).ok_or_else(|| {
                        managed(
                            "System.SemaphoreFullException",
                            "BlockingCollection free count overflow",
                        )
                    })?;
                    vm.cc_put(object, FREE, Value::I32(free))?;
                }
            } else {
                let count = vm
                    .cc_number(object, OCCUPIED)?
                    .checked_add(1)
                    .ok_or_else(|| {
                        managed(
                            "System.SemaphoreFullException",
                            "BlockingCollection occupied count overflow",
                        )
                    })?;
                vm.cc_put(object, OCCUPIED, Value::I32(count))?;
            }
            let active = vm.cc_number(object, TAKERS)?;
            vm.cc_put(object, TAKERS, Value::I32(active - 1))?;
            vm.thread_notify();
            Ok(())
        })
    })();
    if let Some(waiter) = waiter {
        vm.complete_with_cleanup(
            outcome,
            &[Value::Object(object), Value::Object(waiter), output.clone()],
            |vm| bc_unwait(vm, &[object], waiter),
        )
    } else {
        outcome
    }
}

fn bc_options(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    first: usize,
    trying: bool,
) -> VmResult<WaitOptions> {
    let mut milliseconds = if trying { 0 } else { -1 };
    let mut token = Value::Null;
    for (index, signature) in e.signature.params.iter().enumerate().skip(first) {
        let ty = vm.resolve_sig(e.assembly, signature, &e.owner.generic_args, &[])?;
        let argument = &args[index + usize::from(e.signature.has_this)];
        match vm.base_type_name(&ty)?.as_str() {
            "System.Int32" => {
                milliseconds = argument.as_i32()?;
                if milliseconds < -1 {
                    return Err(bc_parameter(
                        vm,
                        "System.ArgumentOutOfRangeException",
                        "millisecondsTimeout",
                    ));
                }
            }
            "System.TimeSpan" => {
                // The reference truncates TotalMilliseconds to Int64
                // before validation, then uses its Int32 conversion.
                let value = (vm.timespan_ticks(argument)? as f64 / 10_000.0) as i64;
                if value < -1 || value > i64::from(i32::MAX) {
                    return Err(bc_parameter(
                        vm,
                        "System.ArgumentOutOfRangeException",
                        "timeout",
                    ));
                }
                milliseconds = value as i32;
            }
            "System.Threading.CancellationToken" => {
                token = vm.semaphore_token_value(argument)?;
            }
            _ => return Err(unsupported(e)),
        }
    }
    if matches!(token, Value::Null) {
        token = vm.semaphore_token_value(&Value::Null)?;
    }
    Ok(WaitOptions {
        milliseconds,
        token,
    })
}

fn bc_timeout_shape(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    instance: bool,
    prefix: &[TypeHandle],
    trying: bool,
    returned: &TypeHandle,
) -> bool {
    let token = vm.builtin_type("System.Threading.CancellationToken");
    let span = vm.builtin_type("System.TimeSpan");
    let mut variants = vec![prefix.to_vec()];
    if trying {
        for extra in [
            vec![TypeHandle::builtin(8)],
            vec![span],
            vec![TypeHandle::builtin(8), token],
        ] {
            let mut parameters = prefix.to_vec();
            parameters.extend(extra);
            variants.push(parameters);
        }
    } else {
        let mut parameters = prefix.to_vec();
        parameters.push(token);
        variants.push(parameters);
    }
    variants
        .iter()
        .any(|parameters| bc_shape(vm, e, args, instance, parameters, returned))
}

fn bc_iterator_new(
    vm: &mut Runtime,
    owner: ObjectRef,
    element: &TypeHandle,
    token: Value,
    state: i32,
) -> Result<Value> {
    let ty = vm.cc_generic(CONSUMING, std::slice::from_ref(element));
    let current = vm.default_value(element)?;
    vm.cc_instance(
        ty,
        vec![
            (ITER_OWNER, Value::Object(owner)),
            (ITER_TOKEN, token),
            (ITER_TEMP, current.clone()),
            (ITER_CURRENT, current),
            (ITER_STATE, Value::I32(state)),
            (ITER_THREAD, Value::I64(vm.thread_id as i64)),
        ],
    )
    .map(Value::Object)
}

fn bc_iterator_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    ty: &TypeHandle,
) -> VmResult<Option<Value>> {
    let owner = vm.base_type_name(&e.owner)?;
    let element = &ty.generic_args[0];
    let iterable = matches!(
        owner.as_str(),
        CONSUMING | "System.Collections.Generic.IEnumerable`1" | "System.Collections.IEnumerable"
    );
    let cursor = matches!(
        owner.as_str(),
        CONSUMING | "System.Collections.Generic.IEnumerator`1" | "System.Collections.IEnumerator"
    );
    let object_type = TypeHandle::builtin(28);
    let returned = if owner == "System.Collections.IEnumerator" {
        &object_type
    } else if owner == "System.Collections.Generic.IEnumerator`1" {
        &e.owner.generic_args[0]
    } else {
        element
    };
    let valid = match e.name.as_str() {
        "GetEnumerator" if iterable => bc_enum_shape(vm, e, args, element),
        "MoveNext" if cursor => bc_shape(vm, e, args, true, &[], &TypeHandle::builtin(2)),
        "Reset" if cursor => bc_shape(vm, e, args, true, &[], &TypeHandle::builtin(1)),
        "Dispose" if cursor || owner == "System.IDisposable" => {
            bc_shape(vm, e, args, true, &[], &TypeHandle::builtin(1))
        }
        "get_Current" if cursor => bc_shape(vm, e, args, true, &[], returned),
        _ => false,
    };
    if !valid {
        return Err(unsupported(e));
    }
    let object = args[0].as_object()?;
    match e.name.as_str() {
        "GetEnumerator" => {
            if vm.cc_number(object, ITER_STATE)? == -2
                && vm.cc_get(object, ITER_THREAD)?.as_i64()? as u64 == vm.thread_id
            {
                vm.cc_put(object, ITER_STATE, Value::I32(0))?;
                Ok(Some(Value::Object(object)))
            } else {
                let collection = vm.cc_get(object, ITER_OWNER)?.as_object()?;
                let token = vm.cc_get(object, ITER_TOKEN)?;
                bc_iterator_new(vm, collection, element, token, 0)
                    .map(Some)
                    .map_err(Into::into)
            }
        }
        "get_Current" => {
            let current = vm.cc_get(object, ITER_CURRENT)?;
            if owner == "System.Collections.IEnumerator" {
                vm.box_for_type(current, element)
                    .map(Some)
                    .map_err(Into::into)
            } else {
                Ok(Some(current))
            }
        }
        "Reset" => Err(not_supported().into()),
        "Dispose" => {
            vm.cc_put(object, ITER_STATE, Value::I32(-1))?;
            Ok(None)
        }
        "MoveNext" => {
            let state = vm.cc_number(object, ITER_STATE)?;
            if state != 0 && state != 1 {
                return Ok(boolean(false));
            }
            vm.cc_put(object, ITER_STATE, Value::I32(-1))?;
            let collection = vm.cc_get(object, ITER_OWNER)?.as_object()?;
            bc_open(vm, collection)?;
            if state == 0 && bc_finished(vm, collection)? {
                return Ok(boolean(false));
            }
            let token = vm.cc_get(object, ITER_TOKEN)?;
            // The compiler-generated iterator's temporary out variable
            // is distinct from Current, which retains its last yield on
            // exhaustion, cancellation and disposal.
            let address = Value::ByRef(ManagedByRef::Field {
                object,
                field: field(ty, ITER_TEMP).into(),
            });
            let outcome = bc_try_take(
                vm,
                collection,
                element,
                &address,
                &WaitOptions {
                    milliseconds: -1,
                    token,
                },
            );
            if matches!(outcome, Ok(true)) {
                let item = vm.cc_get(object, ITER_TEMP)?;
                vm.cc_put(object, ITER_CURRENT, item)?;
                vm.cc_put(object, ITER_STATE, Value::I32(1))?;
            }
            let empty = vm.default_value(element)?;
            vm.cc_put(object, ITER_TEMP, empty)?;
            outcome.map(boolean)
        }
        _ => unreachable!(),
    }
}

fn bc_copy(
    vm: &mut Runtime,
    object: ObjectRef,
    element: &TypeHandle,
    destination: &Value,
    index: i32,
) -> VmResult<()> {
    bc_open(vm, object)?;
    // ToArray is invoked before Array.Copy validation, as on the reference.
    let snapshot = bc_storage_call(
        vm,
        object,
        element,
        "ToArray",
        vec![],
        TypeSig::SzArray(Box::new(TypeSig::Var(0))),
        &[],
    )?
    .ok_or_else(|| invalid("IProducerConsumerCollection.ToArray returned void"))?;
    if matches!(snapshot, Value::Null) || matches!(destination, Value::Null) {
        return Err(bc_parameter(vm, "System.ArgumentNullException", "array"));
    }
    let _snapshot_root = vm.heap.root(snapshot.as_object()?)?;
    let outcome = vm.with_exception_boundary(|vm| {
        vm.array_copy_into(snapshot.as_object()?, destination.as_object()?, index)
    });
    match outcome {
        Ok(()) => Ok(()),
        Err(error) => {
            let name = match &error {
                Trap::Error(Error::Managed { type_name, .. }) => Some(type_name.clone()),
                Trap::Exception(object) => {
                    let ty = vm.value_type(&Value::Object(*object))?;
                    Some(vm.type_name(&ty)?)
                }
                _ => None,
            };
            let mapped = match name.as_deref() {
                Some("System.ArgumentNullException") => {
                    Some(("System.ArgumentNullException", "array"))
                }
                Some("System.ArgumentOutOfRangeException") => {
                    Some(("System.ArgumentOutOfRangeException", "index"))
                }
                Some("System.ArgumentException") => Some(("System.ArgumentException", "index")),
                Some(
                    "System.RankException"
                    | "System.InvalidCastException"
                    | "System.ArrayTypeMismatchException",
                ) => Some(("System.ArgumentException", "array")),
                _ => None,
            };
            Err(if let Some((kind, parameter)) = mapped {
                bc_parameter(vm, kind, parameter)
            } else {
                error
            })
        }
    }
}

fn bc_any(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    ty: &TypeHandle,
    add: bool,
    trying: bool,
) -> VmResult<Option<Value>> {
    let element = &ty.generic_args[0];
    let options = bc_options(vm, e, args, 2, trying)?;
    if matches!(args[0], Value::Null) {
        return Err(bc_parameter(
            vm,
            "System.ArgumentNullException",
            "collections",
        ));
    }
    let count = vm.cc_array_len(args[0].as_object()?)?;
    if count == 0 {
        return Err(bc_parameter(vm, "System.ArgumentException", "collections"));
    }
    if count > 63 {
        return Err(bc_parameter(
            vm,
            "System.ArgumentOutOfRangeException",
            "collections",
        ));
    }
    vm.cc_charge(count)?;
    let (_, items) = vm.cc_array(&args[0])?;
    let mut owners = Vec::new();
    owners
        .try_reserve_exact(items.len())
        .map_err(|_| Error::ResourceLimit("BlockingCollection Any owner allocation".into()))?;
    for value in items {
        if matches!(value, Value::Null) {
            return Err(bc_parameter(vm, "System.ArgumentException", "collections"));
        }
        let actual = vm.value_type(&value)?;
        if bc_base(vm, actual)?.as_ref() != Some(ty) {
            return Err(
                invalid("BlockingCollection Any array contains an incompatible element").into(),
            );
        }
        let object = value.as_object()?;
        bc_open(vm, object)?;
        if add && bc_complete(vm, object)? {
            return Err(bc_parameter(vm, "System.ArgumentException", "collections"));
        }
        // The caller can replace entries in its array while this operation
        // has released the domain. The captured owner inventory is needed
        // even on cancellation, so root those objects independently.
        vm.transient_roots.push(Value::Object(object));
        owners.push(object);
    }
    let output = if add {
        None
    } else {
        Some(bc_out(vm, &args[1], element)?)
    };
    let no_cancel = WaitOptions {
        milliseconds: 0,
        token: vm.semaphore_token_value(&Value::Null)?,
    };
    if add {
        // The reference's unbounded fast path deliberately precedes the
        // external token check and scans past earlier bounded collections.
        for (index, &object) in owners.iter().enumerate() {
            if vm.cc_number(object, CAPACITY)? < 0 {
                bc_try_add(vm, object, element, args[1].clone(), &no_cancel)?;
                return Ok(Some(Value::I32(index as i32)));
            }
        }
    } else {
        // Take's available-item fast path likewise ignores the external
        // token. Validation still inspects the entire array first.
        for (index, &object) in owners.iter().enumerate() {
            if vm.cc_number(object, OCCUPIED)? > 0
                && bc_try_take(vm, object, element, &args[1], &no_cancel)?
            {
                return Ok(Some(Value::I32(index as i32)));
            }
        }
    }
    let mut waiter = None;
    let mut deadline = None;
    let outcome = (|| {
        loop {
            vm.cc_charge(owners.len())?;
            let mut incomplete = false;
            for &object in &owners {
                bc_open(vm, object)?;
                if !bc_finished(vm, object)? {
                    incomplete = true;
                }
            }
            if !add && !incomplete {
                if !trying {
                    return Err(bc_parameter(vm, "System.ArgumentException", "collections"));
                }
                break;
            }
            bc_check_token(vm, &options.token)?;
            if add {
                // Completion of any collection invalidates the whole
                // bounded AddAny wait before any free slot is committed.
                for &object in &owners {
                    if bc_complete(vm, object)? {
                        return Err(bc_parameter(vm, "System.ArgumentException", "collections"));
                    }
                }
            }
            for (index, &object) in owners.iter().enumerate() {
                if add {
                    if vm.cc_number(object, FREE)? > 0
                        && bc_try_add(vm, object, element, args[1].clone(), &no_cancel)?
                    {
                        return Ok(Some(Value::I32(index as i32)));
                    }
                } else {
                    if vm.cc_number(object, OCCUPIED)? > 0
                        && bc_try_take(vm, object, element, &args[1], &no_cancel)?
                    {
                        return Ok(Some(Value::I32(index as i32)));
                    }
                }
            }
            if options.milliseconds == 0 {
                break;
            }
            if waiter.is_none() {
                deadline = bc_deadline(options.milliseconds)?;
                let pending = bc_waiter(vm, &owners, &options.token)?;
                vm.transient_roots.push(Value::Object(pending));
                waiter = Some(pending);
                continue;
            }
            let remaining = bc_remaining(deadline)?;
            if remaining.is_some_and(|duration| duration.is_zero()) {
                break;
            }
            vm.thread_wait_park(remaining)?;
            bc_check_token(vm, &options.token)?;
        }
        if let Some(address) = &output {
            let empty = vm.default_value(element)?;
            vm.write_byref(address, empty)?;
        }
        Ok(Some(Value::I32(-1)))
    })();
    if let Some(waiter) = waiter {
        vm.complete_with_cleanup(
            outcome,
            &[args[0].clone(), args[1].clone(), Value::Object(waiter)],
            |vm| bc_unwait(vm, &owners, waiter),
        )
    } else {
        outcome
    }
}

fn bc_call_inner(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    ty: &TypeHandle,
) -> VmResult<Option<Value>> {
    let declared = vm.base_type_name(&e.owner)?;
    let own = e.owner == *ty;
    let collection = declared == "System.Collections.ICollection";
    let read_only = declared == "System.Collections.Generic.IReadOnlyCollection`1";
    let enumerable = matches!(
        declared.as_str(),
        "System.Collections.Generic.IEnumerable`1" | "System.Collections.IEnumerable"
    );
    let disposable = declared == "System.IDisposable";
    let element = &ty.generic_args[0];
    let array = vm.compound_type(element.clone(), CompoundTypeKind::Vector)?;
    let byref = vm.compound_type(element.clone(), CompoundTypeKind::ByRef)?;
    let token = vm.builtin_type("System.Threading.CancellationToken");
    let iterable = vm.cc_generic(
        "System.Collections.Generic.IEnumerable`1",
        std::slice::from_ref(element),
    );
    let producer = vm.cc_generic(PRODUCER, std::slice::from_ref(element));
    let void = TypeHandle::builtin(1);
    let boolean_ty = TypeHandle::builtin(2);
    let integer = TypeHandle::builtin(8);
    let valid = match e.name.as_str() {
        ".ctor" if own => [
            vec![],
            vec![integer.clone()],
            vec![producer.clone()],
            vec![producer, integer.clone()],
        ]
        .iter()
        .any(|params| bc_shape(vm, e, args, true, params, &void)),
        "get_Count" if own || collection || read_only => bc_shape(vm, e, args, true, &[], &integer),
        "get_BoundedCapacity" if own => bc_shape(vm, e, args, true, &[], &integer),
        "get_IsAddingCompleted" | "get_IsCompleted" if own => {
            bc_shape(vm, e, args, true, &[], &boolean_ty)
        }
        "get_IsSynchronized" if collection => bc_shape(vm, e, args, true, &[], &boolean_ty),
        "get_SyncRoot" if collection => bc_shape(vm, e, args, true, &[], &TypeHandle::builtin(28)),
        "CompleteAdding" if own => bc_shape(vm, e, args, true, &[], &void),
        "Dispose" if own || disposable => {
            bc_shape(vm, e, args, true, &[], &void)
                || own && bc_shape(vm, e, args, true, &[boolean_ty.clone()], &void)
        }
        "Add" if own => bc_timeout_shape(
            vm,
            e,
            args,
            true,
            std::slice::from_ref(element),
            false,
            &void,
        ),
        "TryAdd" if own => bc_timeout_shape(
            vm,
            e,
            args,
            true,
            std::slice::from_ref(element),
            true,
            &boolean_ty,
        ),
        "Take" if own => bc_timeout_shape(vm, e, args, true, &[], false, element),
        "TryTake" if own => {
            bc_timeout_shape(vm, e, args, true, &[byref.clone()], true, &boolean_ty)
        }
        "ToArray" if own => bc_shape(vm, e, args, true, &[], &array),
        "CopyTo" if own || collection => {
            let parameter = if collection {
                vm.builtin_type("System.Array")
            } else {
                array
            };
            bc_shape(vm, e, args, true, &[parameter, integer.clone()], &void)
        }
        "GetConsumingEnumerable" if own => {
            bc_shape(vm, e, args, true, &[], &iterable)
                || bc_shape(vm, e, args, true, &[token], &iterable)
        }
        "GetEnumerator" if enumerable => bc_enum_shape(vm, e, args, element),
        "AddToAny" | "TryAddToAny" | "TakeFromAny" | "TryTakeFromAny" if own => {
            let input = vm.compound_type(ty.clone(), CompoundTypeKind::Vector)?;
            let item = if e.name.contains("Take") {
                byref
            } else {
                element.clone()
            };
            bc_timeout_shape(
                vm,
                e,
                args,
                false,
                &[input, item],
                e.name.starts_with("Try"),
                &integer,
            )
        }
        _ => false,
    };
    if !valid {
        return Err(unsupported(e));
    }
    if !e.signature.has_this {
        return bc_any(
            vm,
            e,
            args,
            ty,
            e.name.contains("Add"),
            e.name.starts_with("Try"),
        );
    }
    let object = args[0].as_object()?;
    match e.name.as_str() {
        ".ctor" => {
            let has_source = if let Some(signature) = e.signature.params.first() {
                vm.resolve_sig(e.assembly, signature, &e.owner.generic_args, &[])? != integer
            } else {
                false
            };
            let source = has_source.then(|| args[1].clone());
            let capacity = args
                .get(if has_source { 2 } else { 1 })
                .map(Value::as_i32)
                .transpose()?;
            bc_initialize(vm, object, element, source, capacity)?;
            Ok(None)
        }
        "get_SyncRoot" => Err(not_supported().into()),
        "GetConsumingEnumerable" => {
            let token = vm.semaphore_token_value(args.get(1).unwrap_or(&Value::Null))?;
            bc_iterator_new(vm, object, element, token, -2)
                .map(Some)
                .map_err(Into::into)
        }
        "Add" | "TryAdd" => {
            let trying = e.name == "TryAdd";
            let options = bc_options(vm, e, args, 1, trying)?;
            let added = bc_try_add(vm, object, element, args[1].clone(), &options)?;
            Ok(trying.then_some(Value::I32(i32::from(added))))
        }
        "TryTake" => {
            let options = bc_options(vm, e, args, 1, true)?;
            bc_try_take(vm, object, element, &args[1], &options).map(|result| boolean(result))
        }
        "Take" => {
            let options = bc_options(vm, e, args, 0, false)?;
            bc_open(vm, object)?;
            let empty = vm.default_value(element)?;
            let cell = vm.make_array(element.clone(), vec![empty])?;
            let _root = vm.heap.root(cell)?;
            let output = Value::ByRef(ManagedByRef::ArrayElement {
                array: cell,
                index: 0,
            });
            if !bc_try_take(vm, object, element, &output, &options)? {
                return Err(state("BlockingCollection is empty and complete"));
            }
            Ok(Some(vm.read_byref(match &output {
                Value::ByRef(address) => address,
                _ => unreachable!(),
            })?))
        }
        "Dispose" => {
            if args.len() == 1 {
                let mut dispose = e.clone();
                dispose.owner = ty.clone();
                dispose.signature.params = vec![TypeSig::Bool];
                dispose.method_token = None;
                let target = vm.virtual_target(CallTarget::External(std::sync::Arc::new(dispose)), &args[0])?;
                vm.invoke_target(target, vec![args[0].clone(), Value::I32(1)])?;
                let suppress = ExternalMethod {
                    owner: vm.builtin_type("System.GC"),
                    name: "SuppressFinalize".into(),
                    assembly: usize::MAX,
                    method_args: vec![],
                    method_token: None,
                    signature: MethodSig {
                        has_this: false,
                        explicit_this: false,
                        generic_arity: 0,
                        params: vec![TypeSig::Object],
                        return_type: TypeSig::Void,
                        calling_convention: 0,
                        sentinel: None,
                    },
                };
                return vm.gc_call(&suppress, std::slice::from_ref(&args[0]));
            }
            if vm.cc_number(object, WAITERS)? != 0
                || vm.cc_number(object, ADDERS)? != 0
                || vm.cc_number(object, TAKERS)? != 0
            {
                return Err(Error::Unsupported("BlockingCollection.Dispose while operations are pending is outside its documented thread-safe contract; complete or cancel operations first".into()).into());
            }
            // CoreCLR's protected method disposes even when disposing=false.
            vm.cc_put(object, DISPOSED, Value::I32(1))?;
            Ok(None)
        }
        "CopyTo" => {
            bc_copy(vm, object, element, &args[1], args[2].as_i32()?)?;
            Ok(None)
        }
        _ => {
            bc_open(vm, object)?;
            match e.name.as_str() {
                "get_Count" => Ok(Some(Value::I32(vm.cc_number(object, OCCUPIED)?))),
                "get_BoundedCapacity" => Ok(Some(Value::I32(vm.cc_number(object, CAPACITY)?))),
                "get_IsAddingCompleted" => Ok(boolean(bc_complete(vm, object)?)),
                "get_IsCompleted" => Ok(boolean(bc_finished(vm, object)?)),
                "get_IsSynchronized" => Ok(boolean(false)),
                "CompleteAdding" => {
                    if vm.cc_number(object, ADDERS)? != 0 {
                        crate::platform::require_blocking_waits()?;
                    }
                    vm.cc_put(object, COMPLETING, Value::I32(1))?;
                    while vm.cc_number(object, ADDERS)? != 0 {
                        vm.cc_charge(1)?;
                        vm.thread_wait_park(None)?;
                    }
                    vm.thread_notify();
                    Ok(None)
                }
                "ToArray" => bc_storage_call(
                    vm,
                    object,
                    element,
                    "ToArray",
                    vec![],
                    TypeSig::SzArray(Box::new(TypeSig::Var(0))),
                    &[],
                ),
                "GetEnumerator" => {
                    let source = vm.cc_get(object, STORE)?;
                    vm.linq_enumerator(source, element).map(Some)
                }
                _ => unreachable!(),
            }
        }
    }
}

fn blocking_collection_call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let declared = vm.base_type_name(&e.owner).ok()?;
    let actual = if e.signature.has_this {
        args.first()
            .and_then(|value| vm.deref(value).ok())
            .and_then(|value| vm.value_type(&value).ok())
    } else {
        Some(e.owner.clone())
    };
    let consuming = actual
        .as_ref()
        .is_some_and(|ty| vm.base_type_name(ty).ok().as_deref() == Some(CONSUMING));
    let base = actual.clone().and_then(|ty| bc_base(vm, ty).ok().flatten());
    if declared != BLOCKING && !consuming && base.is_none() {
        return None;
    }
    if matches!(declared.as_str(), "System.Object" | "System.ValueType") {
        return None;
    }
    if matches!(
        declared.as_str(),
        BLOCKING
            | CONSUMING
            | "System.Collections.Generic.IEnumerable`1"
            | "System.Collections.Generic.IEnumerator`1"
            | "System.Collections.Generic.IReadOnlyCollection`1"
    ) && e.owner.generic_args.len() != 1
    {
        return Some(Err(unsupported(e)));
    }
    let ty = if consuming {
        actual.clone()?
    } else {
        base.unwrap_or_else(|| e.owner.clone())
    };
    if ty.generic_args.len() != 1 {
        return Some(Err(unsupported(e)));
    }
    if let Some(actual) = &actual {
        if e.signature.has_this && !vm.type_assignable(actual, &e.owner).unwrap_or(false) {
            return Some(Err(unsupported(e)));
        }
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = if consuming {
        bc_iterator_call(vm, e, args, &ty)
    } else {
        bc_call_inner(vm, e, args, &ty)
    };
    vm.transient_roots.truncate(mark);
    Some(result)
}

impl Runtime {
    pub(super) fn blocking_collection_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        blocking_collection_call(self, e, args)
    }
}
