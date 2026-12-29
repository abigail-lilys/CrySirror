use super::*;

fn shape(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    instance: bool,
    generics: usize,
    parameters: &[TypeHandle],
    returned: &TypeHandle,
) -> VmResult<()> {
    let internal = instance
        && generics == 0
        && vm.collection_internal_signature(e, args, parameters, returned);
    if !e.owner.generic_args.is_empty()
        || !(internal
            || vm.async_signature_shape(e, args, instance, generics, parameters, returned))
    {
        return Err(unsupported(e));
    }
    Ok(())
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin() {
        return None;
    }
    let name = vm.base_type_name(&e.owner).ok()?;
    if name == ENUM {
        return Some(if e.signature.has_this {
            instance(vm, e, args, &name)
        } else {
            static_call(vm, e, args)
        });
    }
    if name == "System.Type"
        && matches!(
            e.name.as_str(),
            "GetEnumName"
                | "GetEnumNames"
                | "GetEnumValues"
                | "GetEnumValuesAsUnderlyingType"
                | "GetEnumUnderlyingType"
                | "IsEnumDefined"
        )
    {
        return Some(type_call(vm, e, args));
    }
    if e.signature.has_this
        && !args.is_empty()
        && matches!(
            name.as_str(),
            "System.Object"
                | "System.ValueType"
                | "System.IFormattable"
                | "System.ISpanFormattable"
                | "System.IComparable"
                | "System.IConvertible"
        )
    {
        if name == "System.Object"
            && !matches!(e.name.as_str(), "ToString" | "Equals" | "GetHashCode")
        {
            return None;
        }
        let actual = boxed(vm, &args[0]).ok()?.0;
        if vm.enum_storage_type(&actual).ok()?.is_some() {
            return Some(instance(vm, e, args, &name));
        }
    }
    None
}

fn instance(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
) -> VmResult<Option<Value>> {
    let object = TypeHandle::builtin(28);
    let string = TypeHandle::builtin(14);
    let int = TypeHandle::builtin(8);
    let boolean = TypeHandle::builtin(2);
    let provider = vm.builtin_type("System.IFormatProvider");
    let (ty, receiver) = boxed(
        vm,
        args.first()
            .ok_or_else(|| invalid("Enum missing receiver"))?,
    )?;
    let enum_type = vm.builtin_type(ENUM);
    if !vm.type_assignable(&ty, &e.owner)? {
        return Err(unsupported(e));
    }
    match e.name.as_str() {
        "ToString" => {
            let format = match (owner, e.signature.params.len()) {
                (ENUM | "System.Object" | "System.ValueType", 0) => {
                    shape(vm, e, args, true, 0, &[], &string)?;
                    Vec::new()
                }
                (ENUM, 1) if e.signature.params[0] == TypeSig::String => {
                    shape(vm, e, args, true, 0, &[string.clone()], &string)?;
                    if matches!(args[1], Value::Null) {
                        Vec::new()
                    } else {
                        vm.string_value(&args[1])?
                    }
                }
                (ENUM | "System.IConvertible", 1) => {
                    shape(vm, e, args, true, 0, &[provider.clone()], &string)?;
                    Vec::new()
                }
                (ENUM | "System.IFormattable", 2) => {
                    shape(
                        vm,
                        e,
                        args,
                        true,
                        0,
                        &[string.clone(), provider.clone()],
                        &string,
                    )?;
                    if matches!(args[1], Value::Null) {
                        Vec::new()
                    } else {
                        vm.string_value(&args[1])?
                    }
                }
                _ => return Err(unsupported(e)),
            };
            let info = info(vm, &ty, "enumType")?;
            let raw = bits(&info.storage, &receiver)?;
            let formatted = formatting::format(vm, &info, raw, &format)?;
            formatting::finish(vm, &info, formatted).map(Some)
        }
        "TryFormat" if owner == "System.ISpanFormattable" => {
            let destination = named_type(vm, "System.Span`1", &[TypeHandle::builtin(3)]);
            let format = named_type(vm, "System.ReadOnlySpan`1", &[TypeHandle::builtin(3)]);
            let written = vm.compound_type(int.clone(), CompoundTypeKind::ByRef)?;
            shape(
                vm,
                e,
                args,
                true,
                0,
                &[destination, written, format, provider],
                &boolean,
            )?;
            let info = info(vm, &ty, "enumType")?;
            let raw = bits(&info.storage, &receiver)?;
            formatting::try_format(vm, &info, raw, &args[1], &args[2], &args[3])
        }
        "HasFlag" if owner == ENUM => {
            shape(vm, e, args, true, 0, &[enum_type], &boolean)?;
            if matches!(args[1], Value::Null) {
                return Err(parameter(vm, "System.ArgumentNullException", "flag"));
            }
            let (right_ty, right) = boxed(vm, &args[1])?;
            if right_ty != ty {
                return Err(managed(
                    "System.ArgumentException",
                    "The argument type must be the same enum type.",
                )
                .into());
            }
            let storage = enumeration(vm, &ty, "enumType")?;
            let flags = bits(&storage, &right)?;
            Ok(Some(Value::I32(i32::from(
                bits(&storage, &receiver)? & flags == flags,
            ))))
        }
        "Equals" if matches!(owner, ENUM | "System.Object" | "System.ValueType") => {
            shape(vm, e, args, true, 0, &[object], &boolean)?;
            if matches!(args[1], Value::Null) || vm.value_type(&args[1])? != ty {
                return Ok(Some(Value::I32(0)));
            }
            let (_, right) = boxed(vm, &args[1])?;
            let storage = enumeration(vm, &ty, "enumType")?;
            Ok(Some(Value::I32(i32::from(
                bits(&storage, &receiver)? == bits(&storage, &right)?,
            ))))
        }
        "GetHashCode" if matches!(owner, ENUM | "System.Object" | "System.ValueType") => {
            shape(vm, e, args, true, 0, &[], &int)?;
            let storage = enumeration(vm, &ty, "enumType")?;
            let raw = value(&storage, bits(&storage, &receiver)?);
            Ok(Some(Value::I32(numeric::scalar_hash(storage.token, &raw)?)))
        }
        "CompareTo" if matches!(owner, ENUM | "System.IComparable") => {
            shape(vm, e, args, true, 0, &[object], &int)?;
            if matches!(args[1], Value::Null) {
                return Ok(Some(Value::I32(1)));
            }
            if vm.value_type(&args[1])? != ty {
                return Err(managed(
                    "System.ArgumentException",
                    "Object must be the same enum type.",
                )
                .into());
            }
            let (_, right) = boxed(vm, &args[1])?;
            let storage = enumeration(vm, &ty, "enumType")?;
            let left = value(&storage, bits(&storage, &receiver)?);
            let right = value(&storage, bits(&storage, &right)?);
            let result = if matches!(storage.token, 4..=7) {
                left.as_i32()? - right.as_i32()?
            } else {
                numeric::scalar_compare(storage.token, &left, &right)?
                    .ok_or_else(|| invalid("Enum scalar comparison"))? as i32
            };
            Ok(Some(Value::I32(result)))
        }
        "GetTypeCode" if matches!(owner, ENUM | "System.IConvertible") => {
            let result = vm.builtin_type("System.TypeCode");
            shape(vm, e, args, true, 0, &[], &result)?;
            let storage = enumeration(vm, &ty, "enumType")?;
            Ok(Some(Value::I32(storage.token as i32 + 1)))
        }
        "ToType" if owner == "System.IConvertible" => {
            let type_type = vm.builtin_type("System.Type");
            shape(vm, e, args, true, 0, &[type_type, provider], &object)?;
            if matches!(args[1], Value::Null) {
                return Err(parameter(vm, "System.ArgumentNullException", "targetType"));
            }
            let target = vm.reflected_type(&args[1])?;
            if target == ty || target == object || target == enum_type {
                return Ok(Some(box_identity(&args[0])));
            }
            if target == string {
                let info = info(vm, &ty, "enumType")?;
                let formatted =
                    formatting::format(vm, &info, bits(&info.storage, &receiver)?, &[])?;
                return formatting::finish(vm, &info, formatted).map(Some);
            }
            if target.is_builtin()
                && (matches!(target.token, 2..=13)
                    || vm.base_type_name(&target)? == "System.Decimal")
            {
                let converted = vm.formatter_convert_value(&box_identity(&args[0]), &target)?;
                return vm
                    .box_for_type(converted, &target)
                    .map(Some)
                    .map_err(Trap::from);
            }
            Err(managed(
                "System.InvalidCastException",
                "Invalid cast from enum to the requested type.",
            )
            .into())
        }
        _ if owner == "System.IConvertible" => {
            let token = match e.name.as_str() {
                "ToBoolean" => 2,
                "ToChar" => 3,
                "ToSByte" => 4,
                "ToByte" => 5,
                "ToInt16" => 6,
                "ToUInt16" => 7,
                "ToInt32" => 8,
                "ToUInt32" => 9,
                "ToInt64" => 10,
                "ToUInt64" => 11,
                "ToSingle" => 12,
                "ToDouble" => 13,
                _ => 0,
            };
            if token != 0 {
                let result = TypeHandle::builtin(token);
                shape(vm, e, args, true, 0, &[provider], &result)?;
                return vm
                    .formatter_convert_value(&box_identity(&args[0]), &result)
                    .map(Some);
            }
            let result = match e.name.as_str() {
                "ToDecimal" => vm.builtin_type("System.Decimal"),
                "ToDateTime" => vm.builtin_type("System.DateTime"),
                _ => return Err(unsupported(e)),
            };
            shape(vm, e, args, true, 0, &[provider], &result)?;
            if e.name == "ToDateTime" {
                return Err(managed(
                    "System.InvalidCastException",
                    "Invalid cast from 'Enum' to 'DateTime'.",
                )
                .into());
            }
            vm.formatter_convert_value(&box_identity(&args[0]), &result)
                .map(Some)
        }
        _ => Err(unsupported(e)),
    }
}

fn array(vm: &mut Runtime, info: &Info, names_only: bool, underlying: bool) -> VmResult<Value> {
    let element = if names_only {
        TypeHandle::builtin(14)
    } else if underlying {
        info.storage.clone()
    } else {
        info.ty.clone()
    };
    if info.entries.is_empty() && (names_only || underlying) {
        return Ok(vm.arr_empty(&element)?);
    }
    vm.heap
        .check_array_allocation(info.entries.len(), 1, &Value::Null)?;
    let values = if names_only {
        let cached = names(vm, info)?;
        vm.array_elements(&cached)?
    } else {
        info.entries
            .iter()
            .map(|entry| value(&info.storage, entry.bits))
            .collect()
    };
    Ok(Value::Object(vm.make_array(element, values)?))
}

fn raw_u64(vm: &mut Runtime, input: &Value) -> VmResult<(TypeHandle, u64)> {
    if matches!(input, Value::Null) {
        return Err(parameter(vm, "System.ArgumentNullException", "value"));
    }
    let (ty, raw) =
        boxed(vm, input).map_err(|_| parameter(vm, "System.ArgumentException", "value"))?;
    let storage = vm.enum_storage_type(&ty)?.unwrap_or(ty.clone());
    let raw = match storage.token {
        3 if storage.is_builtin() => raw.as_i32()? as u16 as u64,
        4 | 6 | 8 | 10 if storage.is_builtin() => signed(&storage, bits(&storage, &raw)?) as u64,
        5 | 7 | 9 | 11 if storage.is_builtin() => bits(&storage, &raw)?,
        24 | 25 if storage.is_builtin() => match raw {
            Value::NativeInt(n) => n as usize as u64,
            _ => return Err(invalid("Enum native integer input").into()),
        },
        _ => return Err(parameter(vm, "System.ArgumentException", "value")),
    };
    Ok((ty, raw))
}

fn lookup(vm: &mut Runtime, ty: &TypeHandle, input: &Value, defined: bool) -> VmResult<Value> {
    if matches!(input, Value::Null) {
        return Err(parameter(vm, "System.ArgumentNullException", "value"));
    }
    let actual_type = vm.value_type(input)?;
    if !defined {
        // RuntimeType.GetEnumName validates the value before the enum type.
        raw_u64(vm, input)?;
    }
    let info = info(vm, ty, "enumType")?;
    if defined && actual_type == TypeHandle::builtin(14) {
        let units = vm.string_value(input)?;
        return Ok(Value::I32(i32::from(info.entries.iter().any(|entry| {
            entry.name.encode_utf16().eq(units.iter().copied())
        }))));
    }
    if defined
        && vm.enum_storage_type(&actual_type)?.is_none()
        && !(actual_type.is_builtin() && matches!(actual_type.token, 3..=11 | 24 | 25))
    {
        return Err(managed("System.InvalidOperationException", "Unknown enum type.").into());
    }
    let (actual, raw) = raw_u64(vm, input)?;
    if defined && actual != info.storage && actual != info.ty {
        return Err(managed(
            "System.ArgumentException",
            "Enum underlying type and object must be the same type.",
        )
        .into());
    }
    let in_range = match info.storage.token {
        4 => (raw as i64) == raw as i8 as i64,
        6 => (raw as i64) == raw as i16 as i64,
        8 => (raw as i64) == raw as i32 as i64,
        5 | 7 | 9 => raw <= mask(&info.storage),
        _ => true,
    };
    let index = if in_range {
        named_index(&info, raw & mask(&info.storage))
    } else {
        None
    };
    if defined {
        Ok(Value::I32(i32::from(index.is_some())))
    } else {
        index
            .map(|index| name_value(vm, &info, index))
            .transpose()
            .map(|value| value.unwrap_or(Value::Null))
            .map_err(Trap::from)
    }
}

fn static_call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let type_type = vm.builtin_type("System.Type");
    let object = TypeHandle::builtin(28);
    let string = TypeHandle::builtin(14);
    let boolean = TypeHandle::builtin(2);
    let generic = e.method_args.len() == 1;
    match e.name.as_str() {
        "GetNames" | "GetValues" | "GetValuesAsUnderlyingType" | "GetUnderlyingType" => {
            let names_only = e.name == "GetNames";
            let underlying = e.name == "GetValuesAsUnderlyingType";
            let ty = if generic {
                e.method_args[0].clone()
            } else {
                TypeHandle::builtin(1)
            };
            let returned = if names_only {
                vm.compound_type(string.clone(), CompoundTypeKind::Vector)?
            } else if e.name == "GetUnderlyingType" {
                type_type.clone()
            } else if generic && !underlying {
                vm.compound_type(ty.clone(), CompoundTypeKind::Vector)?
            } else {
                vm.builtin_type("System.Array")
            };
            if generic && e.name == "GetUnderlyingType" {
                return Err(unsupported(e));
            }
            shape(
                vm,
                e,
                args,
                false,
                usize::from(generic),
                if generic {
                    &[]
                } else {
                    std::slice::from_ref(&type_type)
                },
                &returned,
            )?;
            let ty = if generic {
                ty
            } else {
                reflected(vm, &args[0])?
            };
            let info = info(vm, &ty, if generic { "TEnum" } else { "enumType" })?;
            if e.name == "GetUnderlyingType" {
                return Ok(Some(Value::Object(
                    vm.reflection_object(RuntimeToken::Type(info.storage.into()))?,
                )));
            }
            array(vm, &info, names_only, underlying).map(Some)
        }
        "GetName" | "IsDefined" => {
            let returned = if e.name == "GetName" { string } else { boolean };
            if generic {
                let ty = e.method_args[0].clone();
                shape(vm, e, args, false, 1, std::slice::from_ref(&ty), &returned)?;
                let info = info(vm, &ty, "TEnum")?;
                let index = named_index(&info, bits(&info.storage, &args[0])?);
                Ok(Some(if e.name == "IsDefined" {
                    Value::I32(i32::from(index.is_some()))
                } else {
                    index
                        .map(|i| name_value(vm, &info, i))
                        .transpose()?
                        .unwrap_or(Value::Null)
                }))
            } else {
                shape(vm, e, args, false, 0, &[type_type, object], &returned)?;
                let ty = reflected_unvalidated(vm, &args[0])?;
                lookup(vm, &ty, &args[1], e.name == "IsDefined").map(Some)
            }
        }
        "Format" => {
            shape(
                vm,
                e,
                args,
                false,
                0,
                &[type_type, object, string.clone()],
                &string,
            )?;
            if matches!(args[1], Value::Null) {
                return Err(parameter(vm, "System.ArgumentNullException", "value"));
            }
            if matches!(args[2], Value::Null) {
                return Err(parameter(vm, "System.ArgumentNullException", "format"));
            }
            let ty = reflected(vm, &args[0])?;
            let info = info(vm, &ty, "enumType")?;
            let (actual, raw) = boxed(vm, &args[1]).map_err(|_| {
                managed(
                    "System.ArgumentException",
                    "Enum format requires an enum or its underlying type",
                )
            })?;
            if actual != ty && actual != info.storage {
                return Err(
                    managed("System.ArgumentException", "Enum format value type differs").into(),
                );
            }
            let format = vm.string_value(&args[2])?;
            if format.len() != 1 {
                return Err(invalid_format());
            }
            let formatted = formatting::format(vm, &info, bits(&info.storage, &raw)?, &format)?;
            formatting::finish(vm, &info, formatted).map(Some)
        }
        "TryFormat" if generic => {
            let ty = e.method_args[0].clone();
            let destination = named_type(vm, "System.Span`1", &[TypeHandle::builtin(3)]);
            let format = named_type(vm, "System.ReadOnlySpan`1", &[TypeHandle::builtin(3)]);
            let written = vm.compound_type(TypeHandle::builtin(8), CompoundTypeKind::ByRef)?;
            shape(
                vm,
                e,
                args,
                false,
                1,
                &[ty.clone(), destination, written, format],
                &boolean,
            )?;
            let info = info(vm, &ty, "TEnum")?;
            formatting::try_format(
                vm,
                &info,
                bits(&info.storage, &args[0])?,
                &args[1],
                &args[2],
                &args[3],
            )
        }
        "Parse" | "TryParse" => parse_call(vm, e, args),
        "ToObject" => to_object(vm, e, args),
        _ => Err(unsupported(e)),
    }
}

fn parse_call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let generic = e.method_args.len() == 1;
    let trying = e.name == "TryParse";
    let offset = usize::from(!generic);
    let text_sig = e
        .signature
        .params
        .get(offset)
        .ok_or_else(|| unsupported(e))?;
    let span = *text_sig != TypeSig::String;
    let text_type = if span {
        named_type(vm, "System.ReadOnlySpan`1", &[TypeHandle::builtin(3)])
    } else {
        TypeHandle::builtin(14)
    };
    let ty = if generic {
        e.method_args[0].clone()
    } else {
        TypeHandle::builtin(28)
    };
    let mut parameters = if generic {
        vec![]
    } else {
        vec![vm.builtin_type("System.Type")]
    };
    parameters.push(text_type);
    let with_case = e.signature.params.get(offset + 1) == Some(&TypeSig::Bool);
    if with_case {
        parameters.push(TypeHandle::builtin(2));
    }
    if trying {
        parameters.push(vm.compound_type(ty.clone(), CompoundTypeKind::ByRef)?);
    }
    let returned = if trying {
        TypeHandle::builtin(2)
    } else {
        ty.clone()
    };
    shape(
        vm,
        e,
        args,
        false,
        usize::from(generic),
        &parameters,
        &returned,
    )?;
    let out = if trying {
        Some(out_ref(vm, args.last().unwrap(), &ty)?)
    } else {
        None
    };
    // String-null wrappers return false before enum-type validation, including TryParse<int>.
    if !span && matches!(args[offset], Value::Null) {
        if trying {
            let initial = if generic {
                vm.default_value(&ty)?
            } else {
                Value::Null
            };
            vm.write_byref(out.as_ref().unwrap(), initial)?;
            return Ok(Some(Value::I32(0)));
        }
        return Err(parameter(vm, "System.ArgumentNullException", "value"));
    }
    let ty = if generic {
        ty
    } else {
        reflected(vm, &args[0])?
    };
    let info = info(vm, &ty, if generic { "TEnum" } else { "enumType" })?;
    let text = if span {
        vm.span_char_text(&args[offset])?
    } else {
        vm.string_value(&args[offset])?
    };
    let ignore_case = with_case && args[offset + 1].as_i32()? != 0;
    let parsed = parsing::parse(vm, &info, &text, ignore_case, !trying)?;
    let result = match parsed {
        Some(raw) => {
            let v = value(&info.storage, raw);
            if generic {
                v
            } else {
                vm.box_for_type(v, &ty)?
            }
        }
        None if generic => value(&info.storage, 0),
        None => Value::Null,
    };
    if trying {
        vm.write_byref(out.as_ref().unwrap(), result)?;
        Ok(Some(Value::I32(i32::from(parsed.is_some()))))
    } else {
        Ok(Some(result))
    }
}

fn to_object(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let type_type = vm.builtin_type("System.Type");
    let object = TypeHandle::builtin(28);
    let input_type = match e.signature.params.get(1) {
        Some(TypeSig::I1) => TypeHandle::builtin(4),
        Some(TypeSig::U1) => TypeHandle::builtin(5),
        Some(TypeSig::I2) => TypeHandle::builtin(6),
        Some(TypeSig::U2) => TypeHandle::builtin(7),
        Some(TypeSig::I4) => TypeHandle::builtin(8),
        Some(TypeSig::U4) => TypeHandle::builtin(9),
        Some(TypeSig::I8) => TypeHandle::builtin(10),
        Some(TypeSig::U8) => TypeHandle::builtin(11),
        Some(TypeSig::Object) => object.clone(),
        _ => return Err(unsupported(e)),
    };
    shape(
        vm,
        e,
        args,
        false,
        0,
        &[type_type, input_type.clone()],
        &object,
    )?;
    let (storage, input) = if input_type == object {
        if matches!(args[1], Value::Null) {
            return Err(parameter(vm, "System.ArgumentNullException", "value"));
        }
        let (actual, input) =
            boxed(vm, &args[1]).map_err(|_| parameter(vm, "System.ArgumentException", "value"))?;
        (vm.enum_storage_type(&actual)?.unwrap_or(actual), input)
    } else {
        (input_type, args[1].clone())
    };
    let raw = match storage.token {
        2 if storage.is_builtin() => u64::from(input.as_i32()? != 0),
        3 if storage.is_builtin() => input.as_i32()? as u16 as u64,
        4 | 6 | 8 | 10 if storage.is_builtin() => signed(&storage, bits(&storage, &input)?) as u64,
        5 | 7 | 9 | 11 if storage.is_builtin() => bits(&storage, &input)?,
        12 if storage.is_builtin() => match input {
            Value::F32(f) => f.to_bits() as i32 as i64 as u64,
            _ => return Err(invalid("Enum float source").into()),
        },
        13 if storage.is_builtin() => match input {
            Value::F64(f) => f.to_bits(),
            _ => return Err(invalid("Enum double source").into()),
        },
        _ => return Err(parameter(vm, "System.ArgumentException", "value")),
    };
    let ty = reflected(vm, &args[0])?;
    let underlying = enumeration(vm, &ty, "enumType")?;
    vm.box_for_type(value(&underlying, raw), &ty)
        .map(Some)
        .map_err(Trap::from)
}

fn type_call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
    let (parameters, returned) = match e.name.as_str() {
        "GetEnumName" => (vec![TypeHandle::builtin(28)], TypeHandle::builtin(14)),
        "IsEnumDefined" => (vec![TypeHandle::builtin(28)], TypeHandle::builtin(2)),
        "GetEnumUnderlyingType" => (vec![], vm.builtin_type("System.Type")),
        "GetEnumNames" => (
            vec![],
            vm.compound_type(TypeHandle::builtin(14), CompoundTypeKind::Vector)?,
        ),
        "GetEnumValues" | "GetEnumValuesAsUnderlyingType" => {
            (vec![], vm.builtin_type("System.Array"))
        }
        _ => return Err(unsupported(e)),
    };
    shape(vm, e, args, true, 0, &parameters, &returned)?;
    let ty = vm.reflected_type(&args[0])?;
    if matches!(e.name.as_str(), "GetEnumName" | "IsEnumDefined") {
        return lookup(vm, &ty, &args[1], e.name == "IsEnumDefined").map(Some);
    }
    let info = info(vm, &ty, "enumType")?;
    if e.name == "GetEnumUnderlyingType" {
        return Ok(Some(Value::Object(
            vm.reflection_object(RuntimeToken::Type(info.storage.into()))?,
        )));
    }
    array(
        vm,
        &info,
        e.name == "GetEnumNames",
        e.name == "GetEnumValuesAsUnderlyingType",
    )
    .map(Some)
}
