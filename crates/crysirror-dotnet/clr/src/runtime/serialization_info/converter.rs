use super::*;

fn target_name(method: &str) -> Option<&'static str> {
    Some(match method {
        "ToBoolean" => "System.Boolean",
        "ToChar" => "System.Char",
        "ToSByte" => "System.SByte",
        "ToByte" => "System.Byte",
        "ToInt16" => "System.Int16",
        "ToUInt16" => "System.UInt16",
        "ToInt32" => "System.Int32",
        "ToUInt32" => "System.UInt32",
        "ToInt64" => "System.Int64",
        "ToUInt64" => "System.UInt64",
        "ToSingle" => "System.Single",
        "ToDouble" => "System.Double",
        "ToDecimal" => "System.Decimal",
        "ToDateTime" => "System.DateTime",
        "ToString" => "System.String",
        _ => return None,
    })
}
fn overflow() -> Error {
    managed(
        "System.OverflowException",
        "Value was either too large or too small for the requested type.",
    )
}
fn format_error() -> Error {
    managed(
        "System.FormatException",
        "Input string was not in a correct format.",
    )
}
fn integer(value: &Value, name: &str) -> Result<Option<i128>> {
    Ok(Some(match name {
        "System.Boolean" => i128::from(value.as_i32()? != 0),
        "System.Char" | "System.UInt16" => i128::from(value.as_i32()? as u16),
        "System.SByte" => i128::from(value.as_i32()? as i8),
        "System.Byte" => i128::from(value.as_i32()? as u8),
        "System.Int16" => i128::from(value.as_i32()? as i16),
        "System.Int32" => i128::from(value.as_i32()?),
        "System.UInt32" => i128::from(value.as_i32()? as u32),
        "System.Int64" => i128::from(value.as_i64()?),
        "System.UInt64" => i128::from(value.as_i64()? as u64),
        _ => return Ok(None),
    }))
}
fn integer_result(number: i128, name: &str) -> Result<Value> {
    let (min, max, wide) = match name {
        "System.Char" | "System.UInt16" => (0, i128::from(u16::MAX), false),
        "System.SByte" => (i128::from(i8::MIN), i128::from(i8::MAX), false),
        "System.Byte" => (0, i128::from(u8::MAX), false),
        "System.Int16" => (i128::from(i16::MIN), i128::from(i16::MAX), false),
        "System.Int32" => (i128::from(i32::MIN), i128::from(i32::MAX), false),
        "System.UInt32" => (0, i128::from(u32::MAX), false),
        "System.Int64" => (i128::from(i64::MIN), i128::from(i64::MAX), true),
        "System.UInt64" => (0, i128::from(u64::MAX), true),
        _ => return Err(invalid_cast()),
    };
    if number < min || number > max {
        return Err(overflow());
    }
    Ok(if wide {
        Value::I64(number as i64)
    } else {
        Value::I32(number as i32)
    })
}

impl Runtime {
    pub(crate) fn formatter_convert_value(
        &mut self,
        value: &Value,
        target: &TypeHandle,
    ) -> VmResult<Value> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(value.clone());
        let result = self.ser_builtin_convert(value, target, false);
        self.transient_roots.truncate(mark);
        result
    }
    fn ser_internal_method(
        &mut self,
        owner: &str,
        name: &str,
        instance: bool,
        parameters: Vec<TypeHandle>,
        result: TypeHandle,
    ) -> ExternalMethod {
        let length = parameters.len();
        let mut types = parameters;
        types.push(result);
        ExternalMethod {
            owner: self.builtin_type(owner),
            name: name.into(),
            assembly: usize::MAX,
            method_args: types,
            method_token: None,
            signature: MethodSig {
                has_this: instance,
                explicit_this: false,
                generic_arity: 0,
                params: (0..length).map(|i| TypeSig::MVar(i as u32)).collect(),
                return_type: TypeSig::MVar(length as u32),
                calling_convention: 0,
                sentinel: None,
            },
        }
    }
    fn ser_callback(
        &mut self,
        method: ExternalMethod,
        receiver: Value,
        args: Vec<Value>,
    ) -> VmResult<Value> {
        // Only this private constructor supplies the resolved-type payload.
        // It must not become generic arguments of a real arity-zero method.
        if method.assembly != usize::MAX
            || method.method_token.is_some()
            || method.signature.generic_arity != 0
        {
            return Err(
                invalid("serialization converter bridge requires a private descriptor").into(),
            );
        }
        let mut target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), &receiver)?;
        if let CallTarget::Managed(managed) = &mut target {
            if self
                .assembly(managed.assembly)?
                .method(managed.token)?
                .signature
                .generic_arity
                != 0
            {
                return Err(
                    invalid("serialization converter bridge resolved a generic method").into(),
                );
            }
            managed.method_args.clear();
        }
        let receiver = if let CallTarget::Managed(_) = &target {
            let ty = self.target_owner(&target)?;
            if self.is_value_type(&ty)? {
                match receiver {
                    Value::Object(object) if matches!(self.heap.get(object)?, ObjectData::Boxed { ty: actual, .. } if actual == &ty) => {
                        Value::ByRef(ManagedByRef::Boxed(object))
                    }
                    value => value,
                }
            } else {
                receiver
            }
        } else {
            receiver
        };
        let mut values = vec![receiver];
        values.extend(args);
        self.invoke_target(target, values)?
            .ok_or_else(|| invalid("serialization converter returned void").into())
    }
    pub(super) fn ser_converter_invoke(
        &mut self,
        converter: Value,
        value: Value,
        target: &TypeHandle,
        boxed: bool,
    ) -> VmResult<Value> {
        let actual = self.value_type(&converter)?;
        if actual.is_builtin() && self.base_type_name(&actual)? == CONVERTER {
            let result = self.ser_builtin_convert(&value, target, boxed)?;
            return if boxed {
                self.box_for_type(result, target).map_err(Into::into)
            } else {
                Ok(result)
            };
        }
        let name = if boxed {
            "Convert".to_owned()
        } else {
            format!(
                "To{}",
                self.base_type_name(target)?.trim_start_matches("System.")
            )
        };
        let (parameters, args, result) = if boxed {
            let type_type = self.builtin_type("System.Type");
            let reflected =
                Value::Object(self.reflection_object(RuntimeToken::Type(target.clone().into()))?);
            (
                vec![TypeHandle::builtin(28), type_type],
                vec![value, reflected],
                TypeHandle::builtin(28),
            )
        } else {
            (vec![TypeHandle::builtin(28)], vec![value], target.clone())
        };
        let method = self.ser_internal_method(CONVERTER_INTERFACE, &name, true, parameters, result);
        let dispatched = self.virtual_target(CallTarget::External(std::sync::Arc::new(method.clone())), &converter)?;
        if matches!(&dispatched, CallTarget::External(e) if self.base_type_name(&e.owner).ok().as_deref()==Some(CONVERTER))
        {
            let result = self.ser_builtin_convert(&args[0], target, boxed)?;
            return if boxed {
                self.box_for_type(result, target).map_err(Into::into)
            } else {
                Ok(result)
            };
        }
        self.ser_callback(method, converter, args)
    }
    fn ser_primitive_dependency(
        &mut self,
        owner: &str,
        method: &str,
        instance: bool,
        params: Vec<TypeHandle>,
        target: &TypeHandle,
        args: &[Value],
    ) -> VmResult<Value> {
        let e = self.ser_internal_method(owner, method, instance, params, target.clone());
        let result = if owner == "System.DateTime" {
            self.time_call(&e, args)
        } else {
            self.decimal_call(&e, args)
        };
        result
            .ok_or_else(|| invalid("serialization scalar dependency was not routed"))??
            .ok_or_else(|| invalid("serialization scalar dependency returned void").into())
    }
    fn ser_builtin_convert(
        &mut self,
        value: &Value,
        target: &TypeHandle,
        change_type: bool,
    ) -> VmResult<Value> {
        if matches!(value, Value::Null) {
            return Err(null("value").into());
        }
        let actual = self.value_type(value)?;
        if actual == *target {
            return self
                .unbox_for_type(value.clone(), target)
                .map_err(Into::into);
        }
        let target_name = self.base_type_name(target)?;
        let actual_name = self.base_type_name(&actual)?;
        let convertible = self.builtin_type("System.IConvertible");
        let implements = self.type_assignable(&actual, &convertible)?;
        if target_name == "System.Object" && implements {
            return Ok(value.clone());
        }
        if !actual.is_builtin() && self.enum_storage_type(&actual)?.is_none() {
            if implements {
                let provider_type = self.builtin_type("System.IFormatProvider");
                let provider = self.resource_invariant_culture()?;
                let method = if let Some(suffix) = target_name.strip_prefix("System.") {
                    let name = format!("To{suffix}");
                    if target_name_is_scalar(&name) {
                        Some(name)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let (name, params, args, result) = if let Some(name) = method {
                    (name, vec![provider_type], vec![provider], target.clone())
                } else {
                    let type_type = self.builtin_type("System.Type");
                    let reflected =
                        Value::Object(self.reflection_object(RuntimeToken::Type(target.clone().into()))?);
                    (
                        "ToType".into(),
                        vec![type_type, provider_type],
                        vec![reflected, provider],
                        TypeHandle::builtin(28),
                    )
                };
                let method =
                    self.ser_internal_method("System.IConvertible", &name, true, params, result);
                let converted = self.ser_callback(method, value.clone(), args)?;
                return if name == "ToType" {
                    self.unbox_for_type(converted, target).map_err(Into::into)
                } else {
                    Ok(converted)
                };
            }
            if !change_type && target_name == "System.String" {
                return self
                    .linq_interface(
                        value.clone(),
                        "System.Object",
                        vec![],
                        "ToString",
                        vec![],
                        TypeSig::String,
                        &[],
                    )?
                    .ok_or_else(|| invalid("Object.ToString returned void").into());
            }
            return Err(invalid_cast().into());
        }
        let storage = self
            .enum_storage_type(&actual)?
            .unwrap_or_else(|| actual.clone());
        let source_name = self.base_type_name(&storage)?;
        let raw = self.unbox_for_type(value.clone(), &actual)?;
        if actual_name == "System.Decimal" {
            let method = format!("To{}", target_name.trim_start_matches("System."));
            return self.ser_primitive_dependency(
                "System.Convert",
                &method,
                false,
                vec![actual],
                target,
                &[raw],
            );
        }
        if target_name == "System.Decimal" {
            return self.ser_primitive_dependency(
                "System.Convert",
                "ToDecimal",
                false,
                vec![storage],
                target,
                &[raw],
            );
        }
        if actual_name == "System.DateTime" || target_name == "System.DateTime" {
            let provider_type = self.builtin_type("System.IFormatProvider");
            let provider = self.resource_invariant_culture()?;
            if actual_name == "System.DateTime" && target_name == "System.String" {
                return self.ser_primitive_dependency(
                    "System.DateTime",
                    "ToString",
                    true,
                    vec![provider_type],
                    target,
                    &[raw, provider],
                );
            }
            if actual_name == "System.String" && target_name == "System.DateTime" {
                return self.ser_primitive_dependency(
                    "System.DateTime",
                    "Parse",
                    false,
                    vec![TypeHandle::builtin(14), provider_type],
                    target,
                    &[raw, provider],
                );
            }
            return Err(invalid_cast().into());
        }
        if target_name == "System.String" {
            let text = if let Some(number) = integer(&raw, &source_name)? {
                if source_name == "System.Boolean" {
                    if number == 0 {
                        "False".into()
                    } else {
                        "True".into()
                    }
                } else if source_name == "System.Char" {
                    return Ok(Value::Object(
                        self.heap
                            .allocate(ObjectData::String(vec![number as u16]))?,
                    ));
                } else {
                    number.to_string()
                }
            } else {
                match &raw {
                    Value::F32(n) => n.to_string(),
                    Value::F64(n) => n.to_string(),
                    _ => return Err(invalid_cast().into()),
                }
            };
            return Ok(Value::Object(self.string(&text)?));
        }
        let string = if source_name == "System.String" {
            Some(self.get_string(raw.as_object()?)?)
        } else {
            None
        };
        if target_name == "System.Boolean" {
            let value = if let Some(text) = string {
                let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\0');
                if text.eq_ignore_ascii_case("true") {
                    true
                } else if text.eq_ignore_ascii_case("false") {
                    false
                } else {
                    return Err(format_error().into());
                }
            } else if source_name == "System.Char" {
                return Err(invalid_cast().into());
            } else if let Some(number) = integer(&raw, &source_name)? {
                number != 0
            } else {
                match raw {
                    Value::F32(n) => n != 0.0,
                    Value::F64(n) => n != 0.0,
                    _ => return Err(invalid_cast().into()),
                }
            };
            return Ok(Value::I32(i32::from(value)));
        }
        if matches!(target_name.as_str(), "System.Single" | "System.Double") {
            if source_name == "System.Char" {
                return Err(invalid_cast().into());
            }
            let number = if let Some(text) = string {
                let text = text
                    .trim_matches(|c: char| c.is_ascii_whitespace())
                    .replace(',', "");
                if text.eq_ignore_ascii_case("NaN") {
                    f64::NAN
                } else if text.eq_ignore_ascii_case("Infinity")
                    || text.eq_ignore_ascii_case("+Infinity")
                {
                    f64::INFINITY
                } else if text.eq_ignore_ascii_case("-Infinity") {
                    f64::NEG_INFINITY
                } else {
                    text.parse::<f64>().map_err(|_| format_error())?
                }
            } else if let Some(number) = integer(&raw, &source_name)? {
                number as f64
            } else {
                match raw {
                    Value::F32(n) => f64::from(n),
                    Value::F64(n) => n,
                    _ => return Err(invalid_cast().into()),
                }
            };
            return Ok(if target_name == "System.Single" {
                Value::F32(number as f32)
            } else {
                Value::F64(number)
            });
        }
        if !matches!(
            target_name.as_str(),
            "System.Char"
                | "System.SByte"
                | "System.Byte"
                | "System.Int16"
                | "System.UInt16"
                | "System.Int32"
                | "System.UInt32"
                | "System.Int64"
                | "System.UInt64"
        ) {
            return Err(invalid_cast().into());
        }
        let number = if let Some(text) = string {
            if target_name == "System.Char" {
                let chars: Vec<_> = text.encode_utf16().collect();
                if chars.len() != 1 {
                    return Err(format_error().into());
                }
                i128::from(chars[0])
            } else {
                let text = text
                    .trim_end_matches('\0')
                    .trim_matches(|c: char| c.is_ascii_whitespace());
                text.parse::<i128>().map_err(|error| {
                    if matches!(
                        error.kind(),
                        std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow
                    ) {
                        overflow()
                    } else {
                        format_error()
                    }
                })?
            }
        } else if let Some(number) = integer(&raw, &source_name)? {
            if target_name == "System.Char" && source_name == "System.Boolean" {
                return Err(invalid_cast().into());
            }
            number
        } else {
            if target_name == "System.Char" {
                return Err(invalid_cast().into());
            }
            let value = match raw {
                Value::F32(n) => f64::from(n),
                Value::F64(n) => n,
                _ => return Err(invalid_cast().into()),
            };
            if !value.is_finite() {
                return Err(overflow().into());
            }
            value.round_ties_even() as i128
        };
        integer_result(number, &target_name).map_err(Into::into)
    }
    pub(super) fn ser_formatter_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        result: &str,
        concrete: bool,
    ) -> VmResult<Option<Value>> {
        if e.name == ".ctor" && concrete && params.is_empty() && result == "System.Void" {
            return Ok(None);
        }
        let boxed = e.name == "Convert";
        let target = if boxed {
            if result != "System.Object"
                || !matches!(
                    params,
                    ["System.Object", "System.Type"] | ["System.Object", "System.TypeCode"]
                )
            {
                return Err(unsupported(e));
            }
            if matches!(args[1], Value::Null) {
                return Err(null("value").into());
            }
            if params[1] == "System.Type" {
                if matches!(args[2], Value::Null) {
                    return Err(null("conversionType").into());
                }
                self.reflected_type(&args[2])?
            } else {
                let name = match args[2].as_i32()? {
                    0 => return Err(invalid_cast().into()),
                    1 => "System.Object",
                    2 => return Err(invalid_cast().into()),
                    3 => "System.Boolean",
                    4 => "System.Char",
                    5 => "System.SByte",
                    6 => "System.Byte",
                    7 => "System.Int16",
                    8 => "System.UInt16",
                    9 => "System.Int32",
                    10 => "System.UInt32",
                    11 => "System.Int64",
                    12 => "System.UInt64",
                    13 => "System.Single",
                    14 => "System.Double",
                    15 => "System.Decimal",
                    16 => "System.DateTime",
                    18 => "System.String",
                    _ => {
                        return Err(
                            managed("System.ArgumentException", "Unknown TypeCode value.").into(),
                        )
                    }
                };
                self.builtin_type(name)
            }
        } else {
            let name = target_name(&e.name).ok_or_else(|| unsupported(e))?;
            if params != ["System.Object"] || result != name {
                return Err(unsupported(e));
            }
            self.builtin_type(name)
        };
        let value = self.ser_builtin_convert(&args[1], &target, boxed)?;
        if boxed {
            self.box_for_type(value, &target)
                .map(Some)
                .map_err(Into::into)
        } else {
            Ok(Some(value))
        }
    }
}
fn target_name_is_scalar(method: &str) -> bool {
    target_name(method).is_some()
}
