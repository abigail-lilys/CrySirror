//! SpanHelpers callback semantics need live owners, local value copies, and
//! selected byref receivers. A snapshot of a whole span changes observable IL.
use super::*;

fn length(vm: &Runtime, span: &Value, element: &TypeHandle) -> Result<usize> {
    vm.span_validate(span)?;
    let (ty, _, _, length) = vm.span_parts(span)?;
    if !span_type(vm, &ty, element) {
        return Err(invalid("span search element identity"));
    }
    Ok(length as usize)
}

fn at(vm: &Runtime, span: &Value, index: usize) -> Result<Value> {
    range_element(vm, span, index)
}

fn subspan(vm: &Runtime, span: &Value, offset: usize, length: usize) -> Result<Value> {
    let (ty, owner, start, count) = vm.span_parts(span)?;
    if offset > count as usize || length > count as usize - offset {
        return Err(invalid("search subspan exceeds owner"));
    }
    let start =
        i32::try_from(start as usize + offset).map_err(|_| invalid("search subspan start"))?;
    Ok(vm.span_view(&ty, owner, start, length as i32))
}

fn local_receiver(vm: &mut Runtime, element: &TypeHandle, value: &Value) -> Result<Value> {
    let value = vm.deref(value)?;
    let receiver = if !element.is_builtin() && vm.is_value_type(element)? {
        vm.box_for_type(value, element)?
    } else {
        value
    };
    vm.transient_roots.push(receiver.clone());
    Ok(receiver)
}

fn equals_receiver(
    vm: &mut Runtime,
    element: &TypeHandle,
    receiver: &Value,
    other: &Value,
) -> VmResult<bool> {
    work(vm)?;
    if element.is_builtin() {
        return vm.linq_equal(element, &vm.deref(receiver)?, other, &Value::Null);
    }
    if matches!(vm.deref(receiver)?, Value::Null) {
        return Ok(matches!(other, Value::Null));
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend([receiver.clone(), other.clone()]);
    let result = (|| {
        vm.linq_interface(
            receiver.clone(),
            "System.IEquatable`1",
            vec![element.clone()],
            "Equals",
            vec![TypeSig::Var(0)],
            TypeSig::Bool,
            std::slice::from_ref(other),
        )?
        .ok_or_else(|| invalid("span Equals returned void"))?
        .as_i32()
        .map(|value| value != 0)
        .map_err(Into::into)
    })();
    vm.transient_roots.truncate(mark);
    result
}

fn equals_copy(
    vm: &mut Runtime,
    element: &TypeHandle,
    left: &Value,
    right: &Value,
) -> VmResult<bool> {
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend([left.clone(), right.clone()]);
    let result = (|| {
        let receiver = local_receiver(vm, element, left)?;
        equals_receiver(vm, element, &receiver, right)
    })();
    vm.transient_roots.truncate(mark);
    result
}

fn receiver_address(vm: &Runtime, span: &Value, index: usize) -> Result<Value> {
    let mut address = vm.span_element_address(span, index as i32)?;
    // These two internal SpanHelpers slots use MemoryMarshal.GetReference,
    // whose ref T intentionally permits a mutable value-type receiver even
    // for ReadOnlySpan<T>. No writable address is returned by the public API.
    if let ManagedByRef::MemoryView(view) = &mut address
    {
        let MemoryView { owner, read_only, .. } = &mut **view;
        if !matches!(vm.heap.get(*owner)?, ObjectData::Array { .. }) {
            return Err(invalid("span callback receiver requires array storage"));
        }
        *read_only = false;
    }
    Ok(Value::ByRef(address))
}

fn sequence_equal(
    vm: &mut Runtime,
    element: &TypeHandle,
    left: &Value,
    start: usize,
    right: &Value,
    right_start: usize,
    count: usize,
) -> VmResult<bool> {
    if count == 0 {
        return Ok(true);
    }
    if vm.span_storage_equal(
        &subspan(vm, left, start, count)?,
        &subspan(vm, right, right_start, count)?,
    )? {
        return Ok(true);
    }
    for index in 0..count {
        let a = at(vm, left, start + index)?;
        let b = at(vm, right, right_start + index)?;
        // SequenceEqual uses fresh local copies at each iteration, not a ref
        // receiver into the first span. A callback may change the next slots.
        if !equals_copy(vm, element, &a, &b)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn sequence_compare(
    vm: &mut Runtime,
    element: &TypeHandle,
    left: &Value,
    left_len: usize,
    right: &Value,
    right_len: usize,
) -> VmResult<i32> {
    for index in 0..left_len.min(right_len) {
        let b = at(vm, right, index)?;
        let mark = vm.transient_roots.len();
        vm.transient_roots.push(b.clone());
        let result = (|| {
            if element.is_builtin() {
                return vm.linq_compare(element, &at(vm, left, index)?, &b, &Value::Null);
            }
            work(vm)?;
            let receiver = if vm.is_value_type(element)? {
                receiver_address(vm, left, index)?
            } else {
                at(vm, left, index)?
            };
            if matches!(vm.deref(&receiver)?, Value::Null) {
                return Ok(if matches!(b, Value::Null) { 0 } else { -1 });
            }
            vm.transient_roots.push(receiver.clone());
            vm.linq_interface(
                receiver,
                "System.IComparable`1",
                vec![element.clone()],
                "CompareTo",
                vec![TypeSig::Var(0)],
                TypeSig::I4,
                std::slice::from_ref(&b),
            )?
            .ok_or_else(|| invalid("span CompareTo returned void"))?
            .as_i32()
            .map_err(Into::into)
        })();
        vm.transient_roots.truncate(mark);
        let order = result?;
        if order != 0 {
            return Ok(order);
        }
    }
    Ok(
        if element.is_builtin() && element.generic_args.is_empty() && matches!(element.token, 3 | 5)
        {
            (left_len as i32).wrapping_sub(right_len as i32)
        } else {
            left_len.cmp(&right_len) as i32
        },
    )
}

fn find_value(
    vm: &mut Runtime,
    element: &TypeHandle,
    source: &Value,
    start: usize,
    count: usize,
    needle: &Value,
    last: bool,
) -> VmResult<Option<usize>> {
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(needle.clone());
    let result = (|| {
        // The argument is passed by value to SpanHelpers. Mutation of this
        // local persists across comparisons, but never changes the caller.
        let receiver = local_receiver(vm, element, needle)?;
        for offset in 0..count {
            let index = start + if last { count - offset - 1 } else { offset };
            let current = at(vm, source, index)?;
            if equals_receiver(vm, element, &receiver, &current)? {
                return Ok(Some(index));
            }
        }
        Ok(None)
    })();
    vm.transient_roots.truncate(mark);
    result
}

fn subsequence(
    vm: &mut Runtime,
    element: &TypeHandle,
    source: &Value,
    source_len: usize,
    pattern: &Value,
    pattern_len: usize,
    last: bool,
) -> VmResult<i32> {
    if pattern_len == 0 {
        return Ok(if last { source_len as i32 } else { 0 });
    }
    if pattern_len > source_len {
        return Ok(-1);
    }
    let head = at(vm, pattern, 0)?;
    vm.transient_roots.push(head.clone());
    let tail = pattern_len - 1;
    let mut start = 0;
    let mut limit = source_len - tail;
    while start < limit {
        let Some(index) = find_value(vm, element, source, start, limit - start, &head, last)?
        else {
            break;
        };
        if sequence_equal(vm, element, source, index + 1, pattern, 1, tail)? {
            return Ok(index as i32);
        }
        if last {
            limit = index;
        } else {
            start = index + 1;
        }
    }
    Ok(-1)
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    element: &TypeHandle,
    parameters: &[TypeHandle],
    boolean: bool,
) -> VmResult<Option<Value>> {
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend(args.iter().cloned());
    let result = execute(vm, e, args, element, parameters, boolean);
    vm.transient_roots.truncate(mark);
    result
}

fn execute(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    element: &TypeHandle,
    parameters: &[TypeHandle],
    boolean: bool,
) -> VmResult<Option<Value>> {
    let source_len = length(vm, &args[0], element)?;
    let method = e.name.as_str();
    let is_sequence = parameters.len() == 2 && readonly(vm, &parameters[1], element);
    let sequence_len = if is_sequence {
        length(vm, &args[1], element)?
    } else {
        0
    };
    if matches!(
        method,
        "SequenceEqual" | "SequenceCompareTo" | "StartsWith" | "EndsWith"
    ) {
        if !is_sequence {
            return Err(unsupported(e));
        }
        if method == "SequenceCompareTo" {
            return sequence_compare(vm, element, &args[0], source_len, &args[1], sequence_len)
                .map(|n| Some(Value::I32(n)));
        }
        if (method == "SequenceEqual" && source_len != sequence_len) || sequence_len > source_len {
            return Ok(Some(Value::I32(0)));
        }
        let start = if method == "EndsWith" {
            source_len - sequence_len
        } else {
            0
        };
        return sequence_equal(vm, element, &args[0], start, &args[1], 0, sequence_len)
            .map(|yes| Some(Value::I32(i32::from(yes))));
    }
    let last = method.starts_with("Last");
    if matches!(method, "IndexOf" | "LastIndexOf") && is_sequence {
        return subsequence(
            vm,
            element,
            &args[0],
            source_len,
            &args[1],
            sequence_len,
            last,
        )
        .map(|n| Some(Value::I32(n)));
    }
    let search = parameters.len() == 2
        && parameters[1].is_builtin()
        && vm.base_type_name(&parameters[1])? == SEARCH
        && parameters[1].generic_args == [element.clone()];
    let ordinary = if matches!(method, "IndexOf" | "LastIndexOf" | "Contains") {
        parameters.len() == 2 && parameters[1] == *element
    } else {
        (2..=4).contains(&parameters.len()) && parameters[1..].iter().all(|p| p == element)
            || is_sequence
            || search
    };
    if !ordinary {
        return Err(unsupported(e));
    }
    if search && matches!(args[1], Value::Null) {
        return Err(vm.reflection_instantiation_error(
            "System.ArgumentNullException",
            "Value cannot be null.",
            Some("values"),
        ));
    }
    if matches!(method, "IndexOf" | "LastIndexOf" | "Contains") {
        let found = find_value(vm, element, &args[0], 0, source_len, &args[1], last)?;
        return Ok(Some(Value::I32(if boolean {
            i32::from(found.is_some())
        } else {
            found.map(|i| i as i32).unwrap_or(-1)
        })));
    }
    let except = method.contains("Except");
    let search_set = if search {
        Some(search_data(vm, &args[1], element)?)
    } else {
        None
    };
    let value_type = vm.is_value_type(element)?;
    // AnyExcept's 1..4 needle span overloads capture scalar arguments once.
    // Its larger overload instead calls Contains on the live needle span.
    let fixed = if is_sequence && except && sequence_len <= 4 {
        (0..sequence_len)
            .map(|i| at(vm, &args[1], i))
            .collect::<Result<Vec<_>>>()?
    } else if !is_sequence && !search {
        args[1..]
            .iter()
            .map(|v| vm.deref(v))
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    vm.transient_roots.extend(fixed.iter().cloned());
    let needle_receivers = if !except && !is_sequence && !search {
        fixed
            .iter()
            .map(|value| local_receiver(vm, element, value))
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let null_scalar = !value_type && fixed.iter().any(|v| matches!(v, Value::Null));
    for offset in 0..source_len {
        work(vm)?;
        let index = if last {
            source_len - offset - 1
        } else {
            offset
        };
        let mut found = false;
        if let Some(set) = &search_set {
            found = set
                .binary_search(&at(vm, &args[0], index)?.as_i32()?)
                .is_ok();
        } else if except && (!is_sequence || sequence_len <= 4) {
            for needle in &fixed {
                // SpanHelpers retains a ref current: a callback may replace
                // this same element before the next scalar comparison.
                if equals_copy(vm, element, &at(vm, &args[0], index)?, needle)? {
                    found = true;
                    break;
                }
            }
        } else if except {
            let candidate = at(vm, &args[0], index)?;
            found =
                find_value(vm, element, &args[1], 0, sequence_len, &candidate, false)?.is_some();
        } else if is_sequence {
            let candidate = at(vm, &args[0], index)?;
            let iteration_mark = vm.transient_roots.len();
            vm.transient_roots.push(candidate.clone());
            let iteration: VmResult<bool> = (|| {
                for j in 0..sequence_len {
                    let equal = if value_type && !element.is_builtin() {
                        equals_receiver(
                            vm,
                            element,
                            &receiver_address(vm, &args[1], j)?,
                            &candidate,
                        )?
                    } else if value_type {
                        equals_copy(vm, element, &at(vm, &args[1], j)?, &candidate)?
                    } else {
                        equals_copy(vm, element, &candidate, &at(vm, &args[1], j)?)?
                    };
                    if equal {
                        return Ok(true);
                    }
                }
                Ok(false)
            })();
            vm.transient_roots.truncate(iteration_mark);
            found = iteration?;
        } else {
            // The two/three scalar overloads copy current once, then reuse
            // that value for all needle comparisons at this index.
            let candidate = at(vm, &args[0], index)?;
            if null_scalar && matches!(candidate, Value::Null) {
                found = true;
            } else {
                for (needle, receiver) in fixed.iter().zip(&needle_receivers) {
                    let equal = if null_scalar {
                        equals_copy(vm, element, &candidate, needle)?
                    } else {
                        equals_receiver(vm, element, receiver, &candidate)?
                    };
                    if equal {
                        found = true;
                        break;
                    }
                }
            }
        }
        if found != except {
            return Ok(Some(Value::I32(if boolean { 1 } else { index as i32 })));
        }
    }
    Ok(Some(Value::I32(if boolean { 0 } else { -1 })))
}
