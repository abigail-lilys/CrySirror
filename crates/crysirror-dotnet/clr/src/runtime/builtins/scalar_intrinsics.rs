//! A module-level intrinsic family keeps its constants separate from the
//! Runtime impl home code-generation unit. This avoids the PPC32 ELF small-GOT
//! overflow in unoptimized builds; the checked linker enforces the object limit.
use super::*;

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    key: &MethodKey,
) -> VmResult<Option<Value>> {
    let name = key.type_name.as_str();
    if e.name == "CompareTo"
        && e.signature.has_this
        && args.len() == 2
        && (key.parameter_types == [name] || key.parameter_types == ["System.Object"])
    {
        let unbox = |runtime: &Runtime, value: &Value| -> Result<Value> {
            let value = runtime.deref(value)?;
            if let Value::Object(object) = value {
                if let ObjectData::Boxed { value, .. } = runtime.heap.get(object)? {
                    return Ok(value.clone());
                }
            }
            Ok(value)
        };
        let left = unbox(vm, &args[0])?;
        if matches!(args[1], Value::Null) {
            return Ok(Some(Value::I32(1)));
        }
        if key.parameter_types == ["System.Object"] && vm.value_type(&args[1])? != e.owner {
            return Err(managed(
                "System.ArgumentException",
                "Object must be of the same primitive type.",
            )
            .into());
        }
        let right = unbox(vm, &args[1])?;
        let order =
            numeric::scalar_compare(e.owner.token, &left, &right)?.ok_or_else(|| unsupported(e))?;
        // The small integer and Char contracts return the exact difference.
        let value = if matches!(e.owner.token, 2..=7) {
            left.as_i32()? - right.as_i32()?
        } else {
            order as i32
        };
        return Ok(Some(Value::I32(value)));
    }
    if matches!(name, "System.IntPtr" | "System.UIntPtr") {
        let unsigned = name == "System.UIntPtr";
        let p = key
            .parameter_types
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let native = |value: &Value| -> Result<isize> {
            match value {
                Value::NativeInt(value) => Ok(*value),
                _ => Err(argument("expected a native integer")),
            }
        };
        let overflow = || {
            managed(
                "System.OverflowException",
                "native integer conversion overflow",
            )
        };
        if e.name == "ToPointer" && e.signature.has_this && p.is_empty()
            && matches!(&e.signature.return_type, TypeSig::Ptr(element) if **element == TypeSig::Void)
        {
            return Ok(Some(Value::NativeInt(native(&vm.deref(&args[0])?)?)));
        }
        if e.name == "get_Size"
            && !e.signature.has_this
            && p.is_empty()
            && e.signature.return_type == TypeSig::I4
        {
            return Ok(Some(Value::I32(std::mem::size_of::<isize>() as i32)));
        }
        if matches!(e.name.as_str(),"get_MaxValue"|"get_MinValue")
            && !e.signature.has_this && p.is_empty()
            && e.signature.return_type == if unsigned {TypeSig::U} else {TypeSig::I}
        {
            let value = match (unsigned,e.name.as_str()) {
                (true,"get_MaxValue") => usize::MAX as isize,
                (true,_) => 0,
                (false,"get_MaxValue") => isize::MAX,
                (false,_) => isize::MIN,
            };
            return Ok(Some(Value::NativeInt(value)));
        }
        if e.name == ".ctor"
            && e.signature.has_this
            && e.signature.return_type.is_void()
            && p.len() == 1
        {
            let value = match (unsigned, p[0]) {
                (false, "System.Int32") => args[1].as_i32()? as isize,
                (false, "System.Int64") => {
                    isize::try_from(args[1].as_i64()?).map_err(|_| overflow())?
                }
                (true, "System.UInt32") => args[1].as_i32()? as u32 as usize as isize,
                (_, "System.Void*") => native(&args[1])?,
                (true, "System.UInt64") => {
                    usize::try_from(args[1].as_i64()? as u64).map_err(|_| overflow())? as isize
                }
                _ => return Err(unsupported(e)),
            };
            let receiver = match &args[0] {
                Value::ByRef(receiver) => receiver,
                _ => {
                    return Err(
                        argument("native integer constructor requires a managed location").into(),
                    )
                }
            };
            vm.write_byref(receiver, Value::NativeInt(value))?;
            return Ok(None);
        }
        if e.signature.has_this && p.is_empty() {
            let value = vm.deref(&args[0])?;
            let raw = native(&value)?;
            match (unsigned, e.name.as_str(), &e.signature.return_type) {
                (false, "ToInt32", TypeSig::I4) => {
                    return Ok(Some(Value::I32(
                        i32::try_from(raw).map_err(|_| overflow())?,
                    )))
                }
                (false, "ToInt64", TypeSig::I8) => return Ok(Some(Value::I64(raw as i64))),
                (true, "ToUInt32", TypeSig::U4) => {
                    return Ok(Some(Value::I32(
                        u32::try_from(raw as usize).map_err(|_| overflow())? as i32,
                    )))
                }
                (true, "ToUInt64", TypeSig::U8) => {
                    return Ok(Some(Value::I64(raw as usize as u64 as i64)))
                }
                _ => {}
            }
        }
        if !e.signature.has_this && e.name == "op_Explicit" && p.len() == 1 {
            let value = match (unsigned, p[0], &e.signature.return_type) {
                (false, "System.Int32", TypeSig::I) => Value::NativeInt(args[0].as_i32()? as isize),
                (false, "System.Int64", TypeSig::I) => {
                    Value::NativeInt(isize::try_from(args[0].as_i64()?).map_err(|_| overflow())?)
                }
                (true, "System.UInt32", TypeSig::U) => {
                    Value::NativeInt(args[0].as_i32()? as u32 as usize as isize)
                }
                (true, "System.UInt64", TypeSig::U) => Value::NativeInt(
                    usize::try_from(args[0].as_i64()? as u64).map_err(|_| overflow())? as isize,
                ),
                (false, "System.IntPtr", TypeSig::I4) => {
                    Value::I32(i32::try_from(native(&args[0])?).map_err(|_| overflow())?)
                }
                (false, "System.IntPtr", TypeSig::I8) => Value::I64(native(&args[0])? as i64),
                (true, "System.UIntPtr", TypeSig::U4) => Value::I32(
                    u32::try_from(native(&args[0])? as usize).map_err(|_| overflow())? as i32,
                ),
                (true, "System.UIntPtr", TypeSig::U8) => {
                    Value::I64(native(&args[0])? as usize as u64 as i64)
                }
                // A managed interior reference can be passed as void* by CIL.
                // Materialize it through the CLR's frame/pin ownership rules.
                (_, _, TypeSig::I | TypeSig::U) if p[0].ends_with('*') => {
                    let address = match &args[0] {
                        Value::ByRef(reference) => vm.byref_to_native(reference)? as isize,
                        other => native(other)?,
                    };
                    Value::NativeInt(address)
                }
                (_, _, TypeSig::Ptr(_)) if p[0] == name => Value::NativeInt(native(&args[0])?),
                _ => return Err(unsupported(e)),
            };
            return Ok(Some(value));
        }
        if !e.signature.has_this
            && p == [name, "System.Int32"]
            && e.signature.return_type == if unsigned { TypeSig::U } else { TypeSig::I }
        {
            let value = native(&args[0])?;
            let offset = args[1].as_i32()? as isize;
            let result = match e.name.as_str() {
                "Add" | "op_Addition" => value.wrapping_add(offset),
                "Subtract" | "op_Subtraction" => value.wrapping_sub(offset),
                _ => return Err(unsupported(e)),
            };
            return Ok(Some(Value::NativeInt(result)));
        }
    }
    if matches!(name, "System.IntPtr" | "System.UIntPtr")
        && matches!(e.name.as_str(), "op_Equality" | "op_Inequality")
        && !e.signature.has_this
        && key.parameter_types == [name, name]
    {
        let equal = match (&args[0], &args[1]) {
            (Value::NativeInt(left), Value::NativeInt(right)) => left == right,
            _ => return Err(argument("native integer comparison requires native integers").into()),
        };
        return Ok(boolean(if e.name == "op_Equality" {
            equal
        } else {
            !equal
        }));
    }
    if e.name == "ToString" && e.signature.has_this && (args.len() == 1
        || args.len() == 2 && key.parameter_types == ["System.IFormatProvider"]) {
        if args.len()==2 && !matches!(name, "System.Boolean" | "System.Char") && !vm.time_invariant_provider(&args[1])? {
            return Err(Error::Unsupported("primitive formatting requires the supported invariant format provider".into()).into());
        }
        let value = vm.deref(&args[0])?;
        let text = if name == "System.Boolean" {
            if value.as_i32()? == 0 {
                "False".into()
            } else {
                "True".into()
            }
        } else if name == "System.Char" {
            return Ok(Some(Value::Object(
                vm.string_utf16(vec![value.as_i32()? as u16])?,
            )));
        } else if name == "System.UInt32" {
            (value.as_i32()? as u32).to_string()
        } else if name == "System.UInt64" {
            (value.as_i64()? as u64).to_string()
        } else if name == "System.UIntPtr" {
            match value {
                Value::NativeInt(value) => (value as usize).to_string(),
                _ => return Err(argument("expected a native integer").into()),
            }
        } else {
            String::from_utf16_lossy(&vm.intrinsic_text(&value, false)?)
        };
        return Ok(Some(Value::Object(vm.string(&text)?)));
    }
    let parse_provider = key.parameter_types.get(1).is_some_and(|p|p=="System.IFormatProvider");
    if (e.name == "Parse" && args.len() == 1 + usize::from(parse_provider)
        || e.name == "TryParse" && args.len() == 2 + usize::from(parse_provider))
        && !e.signature.has_this
        && key
            .parameter_types
            .first()
            .is_some_and(|p| p == "System.String")
    {
        if parse_provider && !vm.time_invariant_provider(&args[1])? {
            return Err(Error::Unsupported("primitive numeric parsing requires the supported invariant format provider".into()).into());
        }
        if e.name == "TryParse" {
            let Value::ByRef(reference)=args.last().unwrap() else {return Err(invalid("TryParse output is not a managed byref").into());};
            vm.validate_memory_view_output(reference,Some(&e.owner))?;
        }
        let parsed = if matches!(args[0], Value::Null) {
            Err(null_argument("s"))
        } else {
            let text = vm.string_value(&args[0])?;
            String::from_utf16(&text)
                .map_err(|_| managed("System.FormatException", "invalid numeric text"))
                .and_then(|text| parse_scalar(name, text.trim()))
        };
        if e.name == "Parse" {
            return parsed.map(Some).map_err(Trap::from);
        }
        let reference = match args.last().unwrap() {
            Value::ByRef(r) => r,
            _ => return Err(invalid("TryParse output is not a managed byref").into()),
        };
        let success = parsed.is_ok();
        let value = match parsed {
            Ok(value) => value,
            Err(error @ Error::Unsupported(_)) => return Err(error.into()),
            Err(_) => vm.default_value(&e.owner)?,
        };
        vm.write_byref(reference, value)?;
        return Ok(boolean(success));
    }
    let single = e.owner == TypeHandle::builtin(12);
    let sig = &e.signature;
    if (single || e.owner == TypeHandle::builtin(13))
        && !sig.has_this
        && !sig.explicit_this
        && sig.generic_arity == 0
        && sig.calling_convention == 0
        && sig.sentinel.is_none()
        && e.method_args.is_empty()
        && e.owner.generic_args.is_empty()
        && sig.params.len() == args.len()
    {
        let width = if single { TypeSig::R4 } else { TypeSig::R8 };
        // Only forward exact scalar overloads. In particular MathF and
        // Single spell the IEEE remainder entry point differently.
        match (e.name.as_str(), sig.params.as_slice(), &sig.return_type) {
            ("Sign", [a], TypeSig::I4) if *a == width => return vm.math_call(e, args, key),
            ("Abs", [a], r) if *a == width && a == r => return vm.math_call(e, args, key),
            ("Min" | "Max", [a, b], r) if *a == width && a == b && a == r => {
                return vm.math_call(e, args, key);
            }
            ("Clamp", [a, b, c], r) if *a == width && a == b && a == c && a == r => {
                return vm.math_call(e, args, key);
            }
            (_, [a], TypeSig::Bool) if *a == width => {}
            _ => {
                if let Some(value) = ieee_math::scalar(&e.name, sig, args, single)? {
                    return Ok(Some(value));
                }
                return Err(unsupported(e));
            }
        }
        macro_rules! classify {
            ($value:expr, $ty:ty) => {{
                let value = $value;
                match e.name.as_str() {
                    "IsNaN" => value.is_nan(),
                    "IsInfinity" => value.is_infinite(),
                    "IsPositiveInfinity" => value.is_infinite() && value.is_sign_positive(),
                    "IsNegativeInfinity" => value.is_infinite() && value.is_sign_negative(),
                    "IsFinite" => value.is_finite(),
                    "IsNegative" => value.is_sign_negative(),
                    "IsPositive" => value.is_sign_positive(),
                    "IsNormal" => value.is_normal(),
                    "IsSubnormal" => value.is_subnormal(),
                    "IsInteger" => value.is_finite() && value.trunc() == value,
                    "IsEvenInteger" => value % 2.0 == 0.0,
                    "IsOddInteger" => value.abs() % 2.0 == 1.0,
                    "IsRealNumber" => !value.is_nan(),
                    "IsPow2" => {
                        // A subnormal has no implicit leading bit.
                        value > 0.0 && value.is_finite() && if value.is_subnormal() {
                            value.to_bits().is_power_of_two()
                        } else {
                            value.to_bits() & ((1 << (<$ty>::MANTISSA_DIGITS - 1)) - 1) == 0
                        }
                    }
                    _ => return Err(unsupported(e)),
                }
            }};
        }
        let result = if single {
            classify!(number(&args[0])? as f32, f32)
        } else {
            classify!(number(&args[0])?, f64)
        };
        return Ok(boolean(result));
    }
    if e.name == "Equals" && e.signature.has_this && args.len() == 2 {
        return Ok(boolean(vm.intrinsic_equal(&vm.deref(&args[0])?, &args[1])?));
    }
    Err(unsupported(e))
}
