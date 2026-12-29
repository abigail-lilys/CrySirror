//! Selected MemoryMarshal contracts over existing managed owners.
//! Byte access uses checked slices and native-endian codecs, never host pointers.
use super::*;
use crate::heap::{decode_native_value, encode_native_value};

mod char_enumerator;
mod enumerable;
mod references;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_dev23;
const MARSHAL: &str = "System.Runtime.InteropServices.MemoryMarshal";

pub(super) fn parents(name: &str, ty: &TypeHandle) -> Vec<(&'static str, Vec<TypeHandle>)> {
    let mut parents = enumerable::parents(name, ty);
    parents.extend(char_enumerator::parents(name));
    parents
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> Option<VmResult<Option<Value>>> {
    if let Some(result) = char_enumerator::call(vm, e, args, name) {
        return Some(result);
    }
    if name == MARSHAL {
        return match e.name.as_str() {
            "Read" | "TryRead" | "Write" | "TryWrite" => Some(binary(vm, e, args)),
            "AsBytes" | "Cast" => Some(byte_view(vm, e, args)),
            "ToEnumerable" => Some(enumerable::create(vm, e, args)),
            "GetReference" | "GetArrayDataReference" | "CreateSpan" | "CreateReadOnlySpan" | "AsRef" => Some(references::call(vm,e,args)),
            _ => None,
        };
    }
    enumerable::call(vm, e, args, name)
}

fn byte_view(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let arity = if e.name == "Cast" { 2 } else { 1 };
    if !e.owner.is_builtin()
        || !e.owner.generic_args.is_empty()
        || e.method_args.len() != arity
        || args.len() != 1
        || e.signature.params.len() != 1
    {
        return Err(unsupported(e));
    }
    let from = e.method_args[0].clone();
    let to = if arity == 2 {
        e.method_args[1].clone()
    } else {
        TypeHandle::builtin(5)
    };
    let input = vm.resolve_sig(e.assembly, &e.signature.params[0], &[], &e.method_args)?;
    let family = vm.base_type_name(&input)?;
    if !input.is_builtin()
        || input.generic_args != [from.clone()]
        || !matches!(family.as_str(), "System.Span`1" | "System.ReadOnlySpan`1")
    {
        return Err(unsupported(e));
    }
    let output = vm.async_named_type(&family, std::slice::from_ref(&to));
    if !shape(
        vm,
        e,
        args,
        false,
        arity,
        std::slice::from_ref(&input),
        &output,
    ) || vm.span_parts(&args[0])?.0 != input
    {
        return Err(unsupported(e));
    }
    Ok(Some(vm.memory_view_cast(&args[0], &from, &to, &output)?))
}

fn charge(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(count as u64)
        .ok_or_else(|| Error::ResourceLimit("MemoryMarshal byte work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit(
            "maximum instruction count exceeded".into(),
        ));
    }
    vm.thread_safepoint()
}

fn output_address(vm: &mut Runtime, input: &Value, element: &TypeHandle) -> Result<ManagedByRef> {
    let Value::ByRef(address) = input else {
        return Err(invalid(
            "MemoryMarshal.TryRead output requires a managed byref",
        ));
    };
    let mut root = address;
    while let ManagedByRef::StructField { parent, .. } = root {
        root = parent;
    }
    if matches!(root, ManagedByRef::StringElement { .. })
        || matches!(
            root,
            ManagedByRef::MemoryView(view) if view.read_only
        )
        || matches!(root, ManagedByRef::Static(field) if field.owner.is_builtin())
    {
        return Err(invalid("MemoryMarshal.TryRead output is readonly"));
    }
    let actual = match address {
        ManagedByRef::ArrayElement { array, .. } => match vm.heap.get(*array)? {
            ObjectData::Array { element_type, .. } => Some(element_type),
            _ => return Err(invalid("MemoryMarshal.TryRead output array")),
        },
        ManagedByRef::Boxed(object) => match vm.heap.get(*object)? {
            ObjectData::Boxed { ty, .. } => Some(ty),
            _ => return Err(invalid("MemoryMarshal.TryRead output box")),
        },
        ManagedByRef::MemoryView(view) => { let MemoryView { target_element, .. } = &**view; Some(target_element) },
        _ => None,
    };
    if actual.is_some_and(|actual| actual != element) {
        return Err(invalid("MemoryMarshal.TryRead output type identity"));
    }
    let current = vm.read_byref(address)?;
    if !vm.value_fits(&current, element)? {
        return Err(invalid("MemoryMarshal.TryRead output value type"));
    }
    Ok(address.clone())
}

fn binary(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    if !e.owner.is_builtin() || !e.owner.generic_args.is_empty() || e.method_args.len() != 1 {
        return Err(unsupported(e));
    }
    let element = e.method_args[0].clone();
    let reading = matches!(e.name.as_str(), "Read" | "TryRead");
    let trying = matches!(e.name.as_str(), "TryRead" | "TryWrite");
    let span = vm.async_named_type(
        if reading {
            "System.ReadOnlySpan`1"
        } else {
            "System.Span`1"
        },
        &[TypeHandle::builtin(5)],
    );
    let element_ref = vm.compound_type(element.clone(), CompoundTypeKind::ByRef)?;
    let mut parameters = vec![span.clone()];
    if !reading || trying {
        parameters.push(element_ref);
    }
    let returned = if trying {
        TypeHandle::builtin(2)
    } else if reading {
        element.clone()
    } else {
        TypeHandle::builtin(1)
    };
    if !shape(vm, e, args, false, 1, &parameters, &returned) {
        return Err(unsupported(e));
    }
    let (actual, owner, start, length) = vm.span_parts(&args[0])?;
    if actual != span {
        return Err(unsupported(e));
    }
    // The type check precedes short-buffer handling, as in the fixed CLR.
    let layout = vm.reference_free_value_layout(&element)?;
    let destination = if reading && trying {
        Some(output_address(vm, &args[1], &element)?)
    } else {
        None
    };
    if layout.size > length as usize {
        return if trying {
            if reading {
                let default = vm.default_value(&element)?;
                vm.write_byref(
                    destination.as_ref().expect("validated TryRead output"),
                    default,
                )?;
            }
            Ok(Some(Value::I32(0)))
        } else {
            Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "length"))
        };
    }
    let _owner = vm.span_root(&args[0])?;
    charge(vm, layout.size)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(layout.size)
        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
    bytes.resize(layout.size, 0);
    if reading {
        let requested = vm.span_view(
            &span,
            owner,
            start,
            i32::try_from(layout.size).map_err(|_| invalid("MemoryMarshal byte count overflow"))?,
        );
        let (element_type, source) = vm.span_elements(&requested)?;
        if element_type != TypeHandle::builtin(5) {
            return Err(unsupported(e));
        }
        for (byte, value) in bytes.iter_mut().zip(&source) {
            *byte = value.as_i32()? as u8;
        }
        let mut value = vm.default_value(&element)?;
        decode_native_value(&layout, &bytes, &mut value)?;
        if trying {
            vm.write_byref(
                destination.as_ref().expect("validated TryRead output"),
                value,
            )?;
            Ok(Some(Value::I32(1)))
        } else {
            Ok(Some(value))
        }
    } else {
        let Value::ByRef(source) = &args[1] else {
            return Err(unsupported(e));
        };
        let value = vm.read_byref(source)?;
        encode_native_value(&layout, &value, &mut bytes)?;
        // Encoding and the whole target interval are validated before the
        // first store. Only fixed-width byte values change: shape and owned
        // payload size stay constant. In-place stores also keep active native
        // mirrors valid; array replacement would reject a pinned destination.
        let values: Vec<Value> = bytes
            .into_iter()
            .map(|byte| Value::I32(byte as i32))
            .collect();
        vm.span_write_values(&args[0], 0, &values)?;
        Ok(trying.then_some(Value::I32(1)))
    }
}
