//! A module-level intrinsic family keeps its constants separate from the
//! Runtime impl home code-generation unit. This avoids the PPC32 ELF small-GOT
//! overflow in unoptimized builds; the checked linker enforces the object limit.
use super::*;

mod join;
mod mono;
mod utf16_ptr;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    key: &MethodKey,
) -> VmResult<Option<Value>> {
    if matches!(e.name.as_str(), "FastAllocateString" | "wstrcpy" | "CompareOrdinalHelper") {
        return mono::call(vm, e, args);
    }
    if e.name == "op_Implicit" {
        let valid = e.owner == TypeHandle::builtin(14)
            && !e.signature.has_this
            && !e.signature.explicit_this
            && e.signature.calling_convention == 0
            && e.signature.sentinel.is_none()
            && e.signature.generic_arity == 0
            && e.method_args.is_empty()
            && e.signature.params == [TypeSig::String]
            && args.len() == 1
            && matches!(
                e.signature.return_type,
                TypeSig::GenericInst {
                    is_value_type: true,
                    ..
                }
            );
        if !valid {
            return Err(unsupported(e));
        }
        let returned = vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
        if !returned.is_builtin()
            || vm.base_type_name(&returned)? != "System.ReadOnlySpan`1"
            || returned.generic_args != [TypeHandle::builtin(3)]
        {
            return Err(unsupported(e));
        }
        return Ok(Some(vm.span_from_array(
            &returned,
            args[0].clone(),
            0,
            None,
        )?));
    }
    if e.name == "Join" {
        return join::call(vm, e, args);
    }
    if e.name == "GetHashCode" && e.signature.has_this && e.signature.params.is_empty() {
        if e.owner != TypeHandle::builtin(14)
            || e.signature.explicit_this || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some() || e.signature.generic_arity != 0
            || !e.method_args.is_empty() || e.signature.return_type != TypeSig::I4
            || args.len() != 1
        {
            return Err(unsupported(e));
        }
        vm.string_value(&args[0])?;
        return Ok(Some(Value::I32(vm.modern_hash(&args[0], &TypeHandle::builtin(14))?)));
    }
    let p = &key.parameter_types;
    let offset = usize::from(e.signature.has_this);
    let parameters = &args[offset..];
    match e.name.as_str() {
        ".ctor" if offset == 1 => {
            let chars = match p.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
                _ if matches!(e.signature.params.first(),Some(TypeSig::Ptr(t)) if **t==TypeSig::Char) =>
                    utf16_ptr::read(vm,e,args)?,
                ["System.ReadOnlySpan`1[System.Char]"]
                    if e.signature.return_type == TypeSig::Void
                        && e.signature.generic_arity == 0 && e.method_args.is_empty()
                        && !e.signature.explicit_this && e.signature.calling_convention == 0
                        && e.signature.sentinel.is_none()
                        && matches!(&e.signature.params[..],
                            [TypeSig::GenericInst { is_value_type: true, args, .. }]
                            if args == &[TypeSig::Char]) =>
                {
                    let span = vm.deref(&parameters[0])?;
                    vm.span_validate(&span)?;
                    let (ty, _, _, length) = vm.span_parts(&span)?;
                    if vm.base_type_name(&ty)? != "System.ReadOnlySpan`1"
                        || ty.generic_args != [TypeHandle::builtin(3)] || length < 0 {
                        return Err(argument("expected ReadOnlySpan<Char>").into());
                    }
                    vm.steps = vm.steps.checked_add(length as u64)
                        .ok_or_else(|| Error::ResourceLimit("string constructor work overflow".into()))?;
                    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
                        return Err(Error::ResourceLimit("string constructor execution budget".into()).into());
                    }
                    vm.heap.check_string_replacement(args[0].as_object()?, length as usize)?;
                    vm.span_char_text(&span)?
                }
                ["System.Char", "System.Int32"] => {
                    let length = parameters[1].as_i32()?;
                    if length < 0 {
                        return Err(managed("System.ArgumentOutOfRangeException", "count").into());
                    }
                    vm.heap
                        .check_string_replacement(args[0].as_object()?, length as usize)?;
                    let mut chars = Vec::new();
                    chars.try_reserve_exact(length as usize).map_err(|_| {
                        managed("System.OutOfMemoryException", "string allocation failed")
                    })?;
                    chars.resize(length as usize, parameters[0].as_i32()? as u16);
                    chars
                }
                ["System.Char[]"] if matches!(parameters[0], Value::Null) => vec![],
                ["System.Char[]"] | ["System.Char[]", "System.Int32", "System.Int32"] => {
                    if matches!(parameters[0], Value::Null) {
                        return Err(null_argument("value").into());
                    }
                    let elements = match vm.heap.get(parameters[0].as_object()?)? {
                        ObjectData::Array {
                            element_type,
                            elements,
                            lengths,
                            lower_bounds,
                        } if *element_type == TypeHandle::builtin(3)
                            && lengths.len() == 1
                            && lower_bounds == &[0] =>
                        {
                            elements
                        }
                        _ => return Err(argument("expected char[]").into()),
                    };
                    let (start, length) = if parameters.len() == 1 {
                        (0, elements.len())
                    } else {
                        let start = parameters[1].as_i32()?;
                        let length = parameters[2].as_i32()?;
                        if start < 0 || length < 0 {
                            return Err(managed(
                                "System.ArgumentOutOfRangeException",
                                "startIndex/count",
                            )
                            .into());
                        }
                        (start as usize, length as usize)
                    };
                    let end = start
                        .checked_add(length)
                        .filter(|end| *end <= elements.len())
                        .ok_or_else(|| {
                            managed("System.ArgumentOutOfRangeException", "startIndex/count")
                        })?;
                    vm.heap
                        .check_string_replacement(args[0].as_object()?, length)?;
                    let mut chars = Vec::new();
                    chars
                        .try_reserve_exact(length)
                        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
                    for value in elements.range_to_vec(start, end - start)? {
                        chars.push(value.as_i32()? as u16);
                    }
                    chars
                }
                _ => return Err(unsupported(e)),
            };
            vm.heap
                .replace_data(args[0].as_object()?, ObjectData::String(chars))?;
            Ok(None)
        }
        "get_Length" if offset == 1 && parameters.is_empty() => Ok(Some(Value::I32(count_i32(
            vm.string_value(&args[0])?.len(),
        )?))),
        "get_Chars" if offset == 1 && p == &["System.Int32"] => {
            let text = vm.string_value(&args[0])?;
            let i = index(&parameters[0]).map_err(|_| {
                managed(
                    "System.IndexOutOfRangeException",
                    "string index is outside its bounds",
                )
            })?;
            let c = text.get(i).copied().ok_or_else(|| {
                managed(
                    "System.IndexOutOfRangeException",
                    "string index is outside its bounds",
                )
            })?;
            Ok(Some(Value::I32(c as i32)))
        }
        "ToString" if offset == 1 && parameters.is_empty() => Ok(Some(args[0].clone())),
        "Concat" if offset == 0 => {
            let mut text = Vec::new();
            let mut append = |vm: &mut Runtime, value: &Value| -> VmResult<()> {
                let units = vm.intrinsic_text(value, true)?;
                let total = text.len().checked_add(units.len()).ok_or_else(|| managed("System.OutOfMemoryException", "concatenated string length"))?;
                vm.heap.check_string_allocation(total)?;
                text.try_reserve(units.len()).map_err(|_| managed("System.OutOfMemoryException", "concatenated string allocation"))?;
                text.extend(units);
                Ok(())
            };
            if p.len() == 1 && (p[0] == "System.String[]" || p[0] == "System.Object[]") {
                if parameters[0] == Value::Null { return Err(vm.completion_parameter_error("System.ArgumentNullException", "values")); }
                let array = parameters[0].as_object()?;
                let ObjectData::Array { elements, .. } = vm.heap.get(array)? else { return Err(invalid("Concat requires an array").into()); };
                for i in 0..elements.len() {
                    let ObjectData::Array { elements, .. } = vm.heap.get(array)? else { return Err(invalid("Concat lost its array").into()); };
                    let value = elements.get(i).ok_or_else(|| invalid("Concat lost its array"))?;
                    append(vm, &value)?;
                }
            } else if p
                .iter()
                .all(|x| x == "System.String" || x == "System.Object")
                && (1..=4).contains(&p.len())
            {
                for v in parameters {
                    append(vm, v)?;
                }
            } else {
                return Err(unsupported(e));
            }
            Ok(Some(Value::Object(vm.string_utf16(text)?)))
        }
        "op_Equality" | "op_Inequality"
            if offset == 0 && p == &["System.String", "System.String"] =>
        {
            let equal = vm.string_equal(&parameters[0], &parameters[1])?;
            Ok(boolean(if e.name == "op_Equality" {
                equal
            } else {
                !equal
            }))
        }
        "Equals" => {
            let (a, b, comparison) = match (offset, parameters.len()) {
                (1, 1) => (&args[0], &parameters[0], None),
                (1, 2) if p[1] == "System.StringComparison" => {
                    (&args[0], &parameters[0], Some(parameters[1].as_i32()?))
                }
                (0, 2) => (&parameters[0], &parameters[1], None),
                (0, 3) if p[2] == "System.StringComparison" => (
                    &parameters[0],
                    &parameters[1],
                    Some(parameters[2].as_i32()?),
                ),
                _ => return Err(unsupported(e)),
            };
            if let Some(mode) = comparison {
                if mode != 4 {
                    return Err(Error::Unsupported(
                        "only StringComparison.Ordinal is implemented".into(),
                    )
                    .into());
                }
            }
            if let Value::Object(object) = b {
                if !matches!(vm.heap.get(*object)?, ObjectData::String(_)) {
                    return Ok(boolean(false));
                }
            }
            Ok(boolean(vm.string_equal(a, b)?))
        }
        "IsNullOrEmpty" if offset == 0 && p == &["System.String"] => Ok(boolean(
            matches!(parameters[0], Value::Null) || vm.string_value(&parameters[0])?.is_empty(),
        )),
        "Substring"
            if offset == 1
                && (p == &["System.Int32"] || p == &["System.Int32", "System.Int32"]) =>
        {
            let text = vm.string_value(&args[0])?;
            let start = index(&parameters[0])?;
            if start > text.len() {
                return Err(range("startIndex is outside the string").into());
            }
            let count = if parameters.len() == 2 {
                index(&parameters[1])?
            } else {
                text.len() - start
            };
            let end = start
                .checked_add(count)
                .filter(|end| *end <= text.len())
                .ok_or_else(|| range("substring is outside the string"))?;
            Ok(Some(Value::Object(
                vm.string_utf16(text[start..end].to_vec())?,
            )))
        }
        "Copy" | "Clone" | "ToCharArray" | "CompareOrdinal" | "nativeCompareOrdinalEx" => {
            let sig = &e.signature;
            if e.owner != TypeHandle::builtin(14)
                || sig.explicit_this || sig.calling_convention != 0
                || sig.sentinel.is_some() || sig.generic_arity != 0
                || !e.method_args.is_empty() || parameters.len() != sig.params.len()
            {
                return Err(unsupported(e));
            }
            use TypeSig::{Char, I4, Object, String, SzArray};
            match (e.name.as_str(), sig.has_this, sig.params.as_slice(), &sig.return_type) {
                ("Clone", true, [], Object) => {
                    vm.text_units(args[0].as_object()?)?;
                    Ok(Some(args[0].clone()))
                }
                ("Copy", false, [String], String) => {
                    if args[0].is_null() {
                        return Err(vm.completion_parameter_error("System.ArgumentNullException", "str"));
                    }
                    let units = vm.text_units(args[0].as_object()?)?;
                    vm.heap.check_string_allocation(units.len())?;
                    Ok(Some(Value::Object(vm.string_utf16(units.to_vec())?)))
                }
                ("ToCharArray", true, [] | [I4, I4], SzArray(t)) if **t == Char => {
                    let text = vm.text_units(args[0].as_object()?)?;
                    let (start, len) = if parameters.is_empty() {
                        (0, text.len())
                    } else {
                        let (start, len) = (parameters[0].as_i32()?, parameters[1].as_i32()?);
                        // The managed check uses unchecked Int32 subtraction,
                        // then validates a negative length separately.
                        if start < 0 || start as usize > text.len() || start > (text.len() as i32).wrapping_sub(len) {
                            return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "startIndex"));
                        }
                        if len < 0 {
                            return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "length"));
                        }
                        (start as usize, len as usize)
                    };
                    let values = text[start..start + len].iter().map(|&c| Value::I32(i32::from(c))).collect();
                    Ok(Some(Value::Object(vm.make_array(TypeHandle::builtin(3), values)?)))
                }
                ("CompareOrdinal", false, [String, String], I4) => {
                    Ok(Some(Value::I32(vm.ordinal_compare(&args[0], &args[1])?)))
                }
                ("CompareOrdinal", false, [String, I4, String, I4, I4], I4) => {
                    Ok(Some(Value::I32(vm.ordinal_compare_range(args, true)?)))
                }
                // The original Mono public wrapper has already handled null
                // operands when it calls this private, non-null helper.
                ("nativeCompareOrdinalEx", false, [String, I4, String, I4, I4], I4)
                    if vm.corlib_il == Some(e.assembly) && vm.has_legacy_ordinal_helper()?
                        && !args[0].is_null() && !args[2].is_null() =>
                {
                    Ok(Some(Value::I32(vm.ordinal_compare_range(args, true)?)))
                }
                _ => Err(unsupported(e)),
            }
        }
        "Compare"
            if offset == 0
                && p == &["System.String", "System.String", "System.StringComparison"] =>
        {
            if parameters[2].as_i32()? != 4 {
                return Err(unsupported(e));
            }
            Ok(Some(Value::I32(
                vm.ordinal_compare(&parameters[0], &parameters[1])?,
            )))
        }
        "IndexOf" | "LastIndexOf" | "Contains" if offset == 1 => {
            let text = vm.string_value(&args[0])?;
            if p.is_empty() {
                return Err(unsupported(e));
            }
            let needle = if p[0] == "System.Char" {
                vec![parameters[0].as_i32()? as u16]
            } else if p[0] == "System.String" {
                vm.string_value(&parameters[0])
                    .map_err(|_| null_argument("value"))?
            } else {
                return Err(unsupported(e));
            };
            let mut ints = Vec::new();
            let mut ordinal = p[0] == "System.Char" || e.name == "Contains";
            for (kind, value) in p.iter().skip(1).zip(parameters.iter().skip(1)) {
                if kind == "System.Int32" {
                    ints.push(index(value)?);
                } else if kind == "System.StringComparison" && value.as_i32()? == 4 {
                    ordinal = true;
                } else {
                    return Err(unsupported(e));
                }
            }
            if !ordinal || ints.len() > 2 {
                return Err(unsupported(e));
            }
            let (start, end) = if e.name == "LastIndexOf" {
                let last = ints
                    .first()
                    .copied()
                    .unwrap_or(text.len().saturating_sub(1));
                if text.is_empty() {
                    (0, 0)
                } else {
                    if last >= text.len() {
                        return Err(range("startIndex").into());
                    }
                    let count = ints.get(1).copied().unwrap_or(last + 1);
                    if count > last + 1 {
                        return Err(range("count").into());
                    }
                    (last + 1 - count, last + 1)
                }
            } else {
                let start = ints.first().copied().unwrap_or(0);
                if start > text.len() {
                    return Err(range("startIndex").into());
                }
                let count = ints.get(1).copied().unwrap_or(text.len() - start);
                let end = start
                    .checked_add(count)
                    .filter(|end| *end <= text.len())
                    .ok_or_else(|| range("count"))?;
                (start, end)
            };
            let found = if needle.is_empty() {
                Some(if e.name == "LastIndexOf" { end } else { start })
            } else if needle.len() > end - start {
                None
            } else if e.name == "LastIndexOf" {
                text[start..end]
                    .windows(needle.len())
                    .rposition(|v| v == needle)
                    .map(|i| i + start)
            } else {
                text[start..end]
                    .windows(needle.len())
                    .position(|v| v == needle)
                    .map(|i| i + start)
            };
            if e.name == "Contains" {
                Ok(boolean(found.is_some()))
            } else {
                Ok(Some(Value::I32(found.map(|i| i as i32).unwrap_or(-1))))
            }
        }
        "Replace" if offset == 1 && p == &["System.Char", "System.Char"] => {
            let old = parameters[0].as_i32()? as u16;
            let new = parameters[1].as_i32()? as u16;
            let mut text = vm.string_value(&args[0])?;
            if old == new || !text.contains(&old) {
                return Ok(Some(args[0].clone()));
            }
            vm.text_work(text.len())?;
            for unit in &mut text {
                if *unit == old {
                    *unit = new;
                }
            }
            Ok(Some(Value::Object(vm.string_utf16(text)?)))
        }
        "Replace" if offset == 1 && p == &["System.String", "System.String"] => {
            if matches!(parameters[0], Value::Null) {
                return Err(null_argument("oldValue").into());
            }
            let old = vm.string_value(&parameters[0])?;
            if old.is_empty() {
                return Err(argument("oldValue cannot be empty").into());
            }
            let new = if matches!(parameters[1], Value::Null) {
                vec![]
            } else {
                vm.string_value(&parameters[1])?
            };
            let text = vm.string_value(&args[0])?;
            // Unity Mono delegates one-code-unit replacements to Replace(char,char).
            if old.len() > text.len() || vm.game_host && old.len() == 1 && old == new {
                return Ok(Some(args[0].clone()));
            }
            vm.text_work(text.len().saturating_mul(old.len()))?;
            let text = text.as_slice();
            let old = old.as_slice();
            let matches = || {
                let mut remaining = text;
                std::iter::from_fn(move || {
                    let offset = remaining.windows(old.len()).position(|part| part == old)?;
                    let start = text.len() - remaining.len() + offset;
                    remaining = &remaining[offset + old.len()..];
                    Some(start)
                })
            };
            let count = matches().count();
            if count == 0 {
                return Ok(Some(args[0].clone()));
            }
            let output_len = count.checked_mul(new.len())
                .and_then(|added| (text.len() - count * old.len()).checked_add(added))
                .ok_or_else(|| Error::ResourceLimit("string replacement length overflow".into()))?;
            vm.heap.check_string_allocation(output_len)?;
            vm.text_work(output_len)?;
            let mut result = Vec::new();
            result.try_reserve_exact(output_len)
                .map_err(|_| managed("System.OutOfMemoryException", "string replacement"))?;
            let mut at = 0;
            for start in matches() {
                result.extend_from_slice(&text[at..start]);
                result.extend_from_slice(&new);
                at = start + old.len();
            }
            result.extend_from_slice(&text[at..]);
            Ok(Some(Value::Object(vm.string_utf16(result)?)))
        }
        "Intern" | "IsInterned" if offset == 0 && p == &["System.String"] => {
            if matches!(parameters[0], Value::Null) {
                return Err(null_argument("str").into());
            }
            let text = vm.string_value(&parameters[0])?;
            if let Some(&object) = vm.interned.get(&text) {
                return Ok(Some(Value::Object(object)));
            }
            if e.name == "IsInterned" {
                return Ok(Some(Value::Null));
            }
            let object = parameters[0].as_object()?;
            vm.interned.insert(text, object);
            Ok(Some(Value::Object(object)))
        }
        _ => Err(unsupported(e)),
    }
}
