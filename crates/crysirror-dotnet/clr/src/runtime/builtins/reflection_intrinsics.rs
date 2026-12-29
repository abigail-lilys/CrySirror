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
    if e.owner.is_builtin() && key.type_name == "System.Type" && e.name == "GetType" && !e.signature.has_this {
        let result = vm.builtin_type("System.Type");
        let string = TypeHandle::builtin(14);
        let boolean = TypeHandle::builtin(2);
        let ordinary = vm.async_signature_shape(e, args, false, 0, &[string.clone()], &result)
            || vm.async_signature_shape(e, args, false, 0, &[string, boolean], &result);
        if ordinary {
            if args[0].is_null() {
                return Err(vm.completion_parameter_error("System.ArgumentNullException", "typeName"));
            }
            let name = String::from_utf16_lossy(&vm.string_value(&args[0])?);
            let throw_on_error = args.get(1).map(Value::as_i32).transpose()?.is_some_and(|v| v != 0);
            return match vm.ca_resolve_serialized(e.assembly, &name) {
                Ok(ty) => Ok(Some(Value::Object(vm.type_object(&ty)?))),
                Err(Error::TypeLoad(message)) if throw_on_error => Err(managed("System.TypeLoadException", &message).into()),
                Err(Error::TypeLoad(_)) => Ok(Some(Value::Null)),
                Err(error) => Err(error.into()),
            };
        }
    }
    if let Some(result) = vm.intrinsic_literal_field_call(e, args) {
        return result;
    }
    if let Some(result) = vm.generic_reflection_call(e, args, key) {
        return result;
    }
    if let Some(result) = vm.reflection_type_details_call(e, args, key) {
        return result;
    }
    if key.type_name == "System.Reflection.ParameterInfo" {
        return vm.reflection_parameter_call(e, args);
    }
    if key.type_name == "System.Type" && matches!(e.name.as_str(), "get_TypeHandle" | "GetTypeFromHandle") {
        let handle = vm.builtin_type("System.RuntimeTypeHandle");
        let type_type = vm.builtin_type("System.Type");
        let valid = if e.name == "get_TypeHandle" {
            vm.async_signature_shape(e, args, true, 0, &[], &handle)
        } else {
            vm.async_signature_shape(e, args, false, 0, &[handle], &type_type)
        };
        if !e.owner.is_builtin() || !e.owner.generic_args.is_empty() || !valid {
            return Err(unsupported(e));
        }
    }
    if key.type_name == "System.Activator" { return vm.activator_call(e, args); }
    if e.name == "GetTypeFromHandle" && !e.signature.has_this && args.len() == 1 {
        let handle_type = vm.builtin_type("System.RuntimeTypeHandle");
        let type_type = vm.builtin_type("System.Type");
        if !vm.async_signature_shape(e, args, false, 0, &[handle_type], &type_type) {
            return Err(unsupported(e));
        }
        let Some(ty) = vm.runtime_type_handle_value(&args[0])? else { return Ok(Some(Value::Null)); };
        return Ok(Some(Value::Object(
            vm.reflection_object(RuntimeToken::Type(ty.into()))?,
        )));
    }
    if e.name == "GetMethodFromHandle" && !e.signature.has_this && args.len() == 1 {
        let method = match &args[0] {
            Value::Token(RuntimeToken::Method(method)) => method.clone(),
            _ => return Err(argument("expected RuntimeMethodHandle").into()),
        };
        return Ok(Some(Value::Object(
            vm.reflection_object(RuntimeToken::Method(method))?,
        )));
    }
    if matches!(e.name.as_str(), "op_Equality" | "op_Inequality")
        && !e.signature.has_this
        && args.len() == 2
    {
        let equal = if matches!(args[0], Value::Null) || matches!(args[1], Value::Null) {
            args[0] == args[1]
        } else {
            vm.reflected_token(&args[0])? == vm.reflected_token(&args[1])?
        };
        return Ok(boolean(if e.name == "op_Equality" {
            equal
        } else {
            !equal
        }));
    }
    if !e.signature.has_this {
        return Err(unsupported(e));
    }
    let reflected = vm.reflected_token(&args[0])?;
    if e.name == "IsDefined" && args.len() == 3 {
        if args[2].as_i32()? != 0 {
            return Err(Error::Unsupported(
                "reflection IsDefined(inherit: true) requires AttributeUsage inheritance semantics"
                    .into(),
            )
            .into());
        }
        let attribute_type = vm.reflected_type(&args[1])?;
        let attribute_name = vm.base_type_name(&attribute_type)?;
        return Ok(boolean(
            vm.reflection_is_defined(&reflected, &attribute_name)?,
        ));
    }
    match reflected {
        RuntimeToken::Type(ty) => match e.name.as_str() {
            "get_TypeHandle" => {
                let handle = vm.builtin_type("System.RuntimeTypeHandle");
                if !vm.async_signature_shape(e, args, true, 0, &[], &handle) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::Token(RuntimeToken::Type(ty))))
            }
            "get_Name" | "get_FullName" | "get_Namespace" | "ToString" if args.len() == 1 => {
                let base = vm.base_type_name(&ty)?;
                let text = match e.name.as_str() {
                    "get_Name" => base.rsplit(['.', '+']).next().unwrap_or(&base).to_owned(),
                    "get_Namespace" => base
                        .split('+')
                        .next()
                        .unwrap_or(&base)
                        .rsplit_once('.')
                        .map(|p| p.0)
                        .unwrap_or("")
                        .to_owned(),
                    _ => vm.type_name(&ty)?,
                };
                if e.name == "get_Namespace" && text.is_empty() {
                    Ok(Some(Value::Null))
                } else {
                    Ok(Some(Value::Object(vm.string(&text)?)))
                }
            }
            "get_IsValueType" if args.len() == 1 => Ok(boolean(vm.is_value_type(&ty)?)),
            "get_BaseType" if args.len() == 1 => Ok(Some(match vm.reflection_base_type(&ty)? {
                Some(parent) => Value::Object(vm.reflection_object(RuntimeToken::Type(parent.into()))?),
                None => Value::Null,
            })),
            "get_IsEnum" if args.len() == 1 => {
                let is_enum = if ty.is_builtin() {
                    false
                } else {
                    match vm.reflection_base_type(&ty)? {
                        Some(parent) => {
                            parent.is_builtin() && vm.base_type_name(&parent)? == "System.Enum"
                        }
                        None => false,
                    }
                };
                Ok(boolean(is_enum))
            }
            "get_IsGenericType" if args.len() == 1 => {
                Ok(boolean(vm.reflection_generic_arity(&ty)? > 0))
            }
            "get_IsGenericTypeDefinition" if args.len() == 1 => Ok(boolean(
                vm.reflection_generic_arity(&ty)? > 0 && ty.generic_args.is_empty(),
            )),
            "get_ContainsGenericParameters" if args.len() == 1 => {
                Ok(boolean(vm.reflection_contains_generic_parameters(&ty)?))
            }
            "GetGenericTypeDefinition" if args.len() == 1 => {
                if vm.reflection_generic_arity(&ty)? == 0 {
                    return Err(
                        managed("System.InvalidOperationException", "type is not generic").into(),
                    );
                }
                let mut definition = TypeHandle::clone(&ty);
                definition.generic_args.clear();
                Ok(Some(Value::Object(
                    vm.reflection_object(RuntimeToken::Type(definition.into()))?,
                )))
            }
            "GetGenericArguments" if args.len() == 1 => {
                if vm.reflection_generic_arity(&ty)? > 0 && ty.generic_args.is_empty() {
                    return Err(Error::Unsupported(
                        "reflection of open generic parameter descriptors".into(),
                    )
                    .into());
                }
                let mut values = Vec::with_capacity(ty.generic_args.len());
                for argument in ty.generic_args.clone() {
                    values.push(Value::Object(
                        vm.reflection_object(RuntimeToken::Type(argument.into()))?,
                    ));
                }
                let element = vm.builtin_type("System.Type");
                Ok(Some(Value::Object(vm.make_array(element, values)?)))
            }
            "get_IsByRef" if args.len() == 1 => Ok(boolean(matches!(
                vm.compound_elements.get(&ty),
                Some((_, CompoundTypeKind::ByRef))
            ))),
            "get_IsPointer" if args.len() == 1 => Ok(boolean(matches!(
                vm.compound_elements.get(&ty),
                Some((_, CompoundTypeKind::Pointer))
            ))),
            "MakeByRefType" if args.len() == 1 => {
                if matches!(
                    vm.compound_elements.get(&ty),
                    Some((_, CompoundTypeKind::ByRef))
                ) {
                    return Err(managed(
                        "System.TypeLoadException",
                        "cannot create a byref of a byref type",
                    )
                    .into());
                }
                let byref = vm.compound_type(std::sync::Arc::unwrap_or_clone(ty), CompoundTypeKind::ByRef)?;
                Ok(Some(Value::Object(
                    vm.reflection_object(RuntimeToken::Type(byref.into()))?,
                )))
            }
            "IsAssignableFrom" if args.len() == 2 => {
                if matches!(args[1], Value::Null) {
                    return Ok(boolean(false));
                }
                let actual = vm.reflected_type(&args[1])?;
                Ok(boolean(vm.type_assignable(&actual, &ty)?))
            }
            "IsInstanceOfType" if args.len() == 2 => {
                if matches!(args[1], Value::Null) {
                    return Ok(boolean(false));
                }
                Ok(boolean(vm.assignable(&args[1], &ty)?))
            }
            "get_IsArray" if args.len() == 1 => Ok(boolean(vm.array_types.contains_key(&ty))),
            "GetElementType" if args.len() == 1 => {
                if let Some((element, _)) = vm.compound_elements.get(&ty).cloned() {
                    Ok(Some(Value::Object(
                        vm.reflection_object(RuntimeToken::Type(element.into()))?,
                    )))
                } else {
                    Ok(Some(Value::Null))
                }
            }
            "GetMethod" => {
                let p = key
                    .parameter_types
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>();
                let (flags, types) = match p.as_slice() {
                    ["System.String"] => (ReflectionFlags::DEFAULT, None),
                    ["System.String", "System.Type[]"] => {
                        (ReflectionFlags::DEFAULT, Some(&args[2]))
                    }
                    ["System.String", "System.Reflection.BindingFlags"] => {
                        (ReflectionFlags::parse(&args[2])?, None)
                    }
                    ["System.String", "System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Type[]", "System.Reflection.ParameterModifier[]"]
                        if matches!(args[3], Value::Null) && matches!(args[5], Value::Null) =>
                    {
                        (ReflectionFlags::parse(&args[2])?, Some(&args[4]))
                    }
                    _ => return Err(unsupported(e)),
                };
                let name = vm.reflection_name(&args[1])?;
                let parameters = types
                    .map(|types| {
                        if matches!(types, Value::Null) {
                            return Err(null_argument("types"));
                        }
                        vm.array_elements(types)?
                            .iter()
                            .map(|v| vm.reflected_type(v))
                            .collect::<Result<Vec<_>>>()
                    })
                    .transpose()?;
                let method =
                    vm.reflect_find_method_flags(&ty, &name, parameters.as_deref(), flags)?;
                Ok(Some(match method {
                    Some(method) => {
                        Value::Object(vm.reflection_object(RuntimeToken::Method(method.into()))?)
                    }
                    None => Value::Null,
                }))
            }
            "GetMethods"
                if args.len() == 1 || key.parameter_types == ["System.Reflection.BindingFlags"] =>
            {
                let flags = if args.len() == 1 {
                    ReflectionFlags::DEFAULT
                } else {
                    ReflectionFlags::parse(&args[1])?
                };
                let methods = vm.reflect_methods(&ty, flags, None)?;
                let mut values = Vec::with_capacity(methods.len());
                for method in methods {
                    values.push(Value::Object(
                        vm.reflection_object(RuntimeToken::Method(method.into()))?,
                    ));
                }
                let element_type = vm.builtin_type("System.Reflection.MethodInfo");
                Ok(Some(Value::Object(vm.make_array(element_type, values)?)))
            }
            "GetField"
                if key.parameter_types == ["System.String"]
                    || key.parameter_types
                        == ["System.String", "System.Reflection.BindingFlags"] =>
            {
                let name = vm.reflection_name(&args[1])?;
                let flags = if args.len() == 2 {
                    ReflectionFlags::DEFAULT
                } else {
                    ReflectionFlags::parse(&args[2])?
                };
                Ok(Some(
                    match vm.reflect_find_field_flags(&ty, &name, flags)? {
                        Some(field) => {
                            Value::Object(vm.reflection_object(RuntimeToken::Field(field.into()))?)
                        }
                        None => Value::Null,
                    },
                ))
            }
            "GetFields"
                if args.len() == 1 || key.parameter_types == ["System.Reflection.BindingFlags"] =>
            {
                let flags = if args.len() == 1 {
                    ReflectionFlags::DEFAULT
                } else {
                    ReflectionFlags::parse(&args[1])?
                };
                let fields = vm.reflect_fields_flags(&ty, flags)?;
                let mut values = Vec::with_capacity(fields.len());
                for field in fields {
                    values.push(Value::Object(
                        vm.reflection_object(RuntimeToken::Field(field.into()))?,
                    ));
                }
                let element_type = vm.builtin_type("System.Reflection.FieldInfo");
                Ok(Some(Value::Object(vm.make_array(element_type, values)?)))
            }
            "Equals" if args.len() == 2 => Ok(boolean(
                vm.reflected_type(&args[1]).is_ok_and(|other| other == std::sync::Arc::unwrap_or_clone(ty)),
            )),
            // RuntimeType.GetMembers concatenates methods, constructors,
            // properties, events, fields and nested types, each filtered by
            // the same binding flags (the no-argument defaults coincide).
            "GetMembers"
                if args.len() == 1 || key.parameter_types == ["System.Reflection.BindingFlags"] =>
            {
                let flags = if args.len() == 1 {
                    ReflectionFlags::DEFAULT
                } else {
                    ReflectionFlags::parse(&args[1])?
                };
                let mark = vm.transient_roots.len();
                let members = (|| -> VmResult<Vec<Value>> {
                let mut members = Vec::new();
                for method in vm.reflect_methods(&ty, flags, None)? {
                    members.push(Value::Object(vm.reflection_object(RuntimeToken::Method(method.into()))?));
                    vm.transient_roots.push(members[members.len() - 1].clone());
                }
                let mut constructors = e.clone();
                constructors.name = "GetConstructors".into();
                let ctor_flags = [args[0].clone(), Value::I32(flags.0 as i32)];
                // Intrinsic types record no constructor metadata; their member
                // list holds the methods, properties, events and fields only.
                let found = match vm.reflection_constructor_discovery(
                    &constructors,
                    &ctor_flags,
                    &["System.Reflection.BindingFlags"],
                    "System.Reflection.ConstructorInfo[]",
                ) {
                    Err(Trap::Error(Error::Unsupported(_))) if ty.is_builtin() => None,
                    other => other?,
                };
                if let Some(array) = found {
                    vm.transient_roots.push(array.clone());
                    members.extend(vm.array_elements(&array)?);
                }
                for event in [false, true] {
                    let found = vm.reflection_property_or_event_objects(&ty, event, flags.0)?;
                    vm.transient_roots.extend(found.iter().cloned());
                    members.extend(found);
                }
                // A natively implemented type has no managed field storage to list.
                let fields = match vm.reflect_fields_flags(&ty, flags) {
                    Err(Trap::Error(Error::Unsupported(_))) if ty.is_builtin() => Vec::new(),
                    other => other?,
                };
                for field in fields {
                    members.push(Value::Object(vm.reflection_object(RuntimeToken::Field(field.into()))?));
                    vm.transient_roots.push(members[members.len() - 1].clone());
                }
                members.extend(vm.reflection_nested_types(&ty, flags.0)?);
                Ok(members)
                })();
                vm.transient_roots.truncate(mark);
                let members = members?;
                let element_type = vm.builtin_type("System.Reflection.MemberInfo");
                Ok(Some(Value::Object(vm.make_array(element_type, members)?)))
            }
            _ => Err(unsupported(e)),
        },
        RuntimeToken::Method(method) => {
            let definition = vm.reflection_method_definition(&method)?;
            match (e.name.as_str(), args.len()) {
                ("get_Name", 1) => Ok(Some(Value::Object(vm.string(&definition.name)?))),
                ("get_IsStatic", 1) => Ok(boolean(!definition.signature.has_this)),
                ("get_IsPublic", 1) => Ok(boolean(definition.flags & 7 == 6)),
                ("get_IsPrivate", 1) => Ok(boolean(definition.flags & 7 == 1)),
                ("get_IsFamily", 1) => Ok(boolean(definition.flags & 7 == 4)),
                ("get_IsAssembly", 1) => Ok(boolean(definition.flags & 7 == 3)),
                ("get_IsVirtual", 1) => Ok(boolean(definition.flags & 0x40 != 0)),
                ("get_IsAbstract", 1) => Ok(boolean(definition.flags & 0x400 != 0)),
                ("get_IsFinal", 1) => Ok(boolean(definition.flags & 0x20 != 0)),
                ("get_Attributes", 1) => Ok(Some(Value::I32(definition.flags as i32))),
                ("GetMethodImplementationFlags", 1) if key.parameter_types.is_empty() && e.signature.has_this && vm.resolve_sig(e.assembly, &e.signature.return_type, &e.owner.generic_args, &e.method_args).is_ok_and(|ty| vm.base_type_name(&ty).is_ok_and(|name| name == "System.Reflection.MethodImplAttributes")) => {
                    Ok(Some(Value::I32(definition.impl_flags as i32)))
                }
                ("get_MemberType", 1) if vm.intrinsic_member_metadata_token(&method).is_some() => Ok(Some(Value::I32(8))),
                ("get_MetadataToken", 1) if method.assembly != usize::MAX || vm.intrinsic_member_metadata_token(&method).is_some() => {
                    Ok(Some(Value::I32(vm.intrinsic_member_metadata_token(&method).unwrap_or(method.token) as i32)))
                }
                ("get_IsGenericMethod", 1) => Ok(boolean(definition.signature.generic_arity > 0)),
                ("get_IsGenericMethodDefinition", 1) => Ok(boolean(
                    definition.signature.generic_arity > 0 && method.method_args.is_empty(),
                )),
                ("get_DeclaringType" | "get_ReflectedType", 1) => {
                    let ty = vm.reflection_method_owner(&method, &definition);
                    Ok(Some(Value::Object(
                        vm.reflection_object(RuntimeToken::Type(ty.into()))?,
                    )))
                }
                ("get_ReturnType", 1) => {
                    let (type_args, method_args) = vm.reflection_method_context(&method)?;
                    let ty = if method.assembly == usize::MAX && definition.name == "GetType" {
                        vm.builtin_type("System.Type")
                    } else {
                        vm.resolve_sig(
                            method.assembly,
                            &definition.signature.return_type,
                            &type_args,
                            &method_args,
                        )?
                    };
                    Ok(Some(Value::Object(
                        vm.reflection_object(RuntimeToken::Type(ty.into()))?,
                    )))
                }
                ("GetParameters", 1) => {
                    let parameter_type = vm.builtin_type("System.Reflection.ParameterInfo");
                    let mut values = Vec::with_capacity(definition.signature.params.len());
                    for (index, sig) in definition.signature.params.iter().enumerate() {
                        let ty = vm.resolve_sig(
                            method.assembly,
                            sig,
                            &method.type_args,
                            &method.method_args,
                        )?;
                        let metadata = if method.assembly == usize::MAX {
                            None
                        } else {
                            vm.assembly(method.assembly)?
                                .params
                                .iter()
                                .find(|parameter| {
                                    parameter.method == method.token
                                        && parameter.sequence as usize == index + 1
                                })
                                .cloned()
                        };
                        let (name, attributes) = match metadata {
                            Some(parameter) => {
                                (Value::Object(vm.string(&parameter.name)?), parameter.flags)
                            }
                            None => match vm.intrinsic_parameter_metadata(&method, index as u16 + 1) {
                                Some((_, name, attributes)) => (match name {
                                    Some(name) => Value::Object(vm.string(name)?), None => Value::Null,
                                }, attributes),
                                None => (Value::Null, 0),
                            },
                        };
                        values.push(Value::Object(vm.heap.allocate(ObjectData::Instance {
                            ty: parameter_type.clone(),
                            fields: crate::value::FieldMap::from_iter([
                                (
                                    synthetic(&parameter_type, PARAMETER_POSITION),
                                    Value::I32(index as i32),
                                ),
                                (
                                    synthetic(&parameter_type, PARAMETER_TYPE),
                                    Value::Token(RuntimeToken::Type(ty.into())),
                                ),
                                (synthetic(&parameter_type, PARAMETER_NAME), name),
                                (
                                    synthetic(&parameter_type, PARAMETER_ATTRIBUTES),
                                    Value::I32(attributes as i32),
                                ),
                            ]),
                        })?));
                    }
                    Ok(Some(Value::Object(vm.make_array(parameter_type, values)?)))
                }
                ("Invoke", 3) => {
                    let parameters = if matches!(args[2], Value::Null) {
                        vec![]
                    } else {
                        vm.array_elements(&args[2])?
                    };
                    let parameter_array = args[2].object_ref();
                    vm.reflection_invoke(&method, &args[1], &parameters, parameter_array)
                        .map(Some)
                }
                _ => Err(unsupported(e)),
            }
        }
        RuntimeToken::Field(field) => {
            let definition = vm.assembly(field.assembly)?.field(field.token)?.clone();
            let is_static = definition.flags & 0x10 != 0;
            match (e.name.as_str(), args.len()) {
                ("get_Name", 1) => Ok(Some(Value::Object(vm.string(&definition.name)?))),
                ("get_IsStatic", 1) => Ok(boolean(is_static)),
                ("get_IsPublic", 1) => Ok(boolean(definition.flags & 7 == 6)),
                ("get_IsPrivate", 1) => Ok(boolean(definition.flags & 7 == 1)),
                ("get_IsFamily", 1) => Ok(boolean(definition.flags & 7 == 4)),
                ("get_IsAssembly", 1) => Ok(boolean(definition.flags & 7 == 3)),
                ("get_IsInitOnly", 1) => Ok(boolean(definition.flags & 0x20 != 0)),
                ("get_IsLiteral", 1) => Ok(boolean(definition.flags & 0x40 != 0)),
                ("get_Attributes", 1) => Ok(Some(Value::I32(definition.flags as i32))),
                ("get_MetadataToken", 1) => Ok(Some(Value::I32(field.token as i32))),
                // Field objects do not record the type they were obtained
                // through; ReflectedType reports the declaring type.
                ("get_DeclaringType" | "get_ReflectedType", 1) => Ok(Some(Value::Object(
                    vm.reflection_object(RuntimeToken::Type(field.owner.clone().into()))?,
                ))),
                ("get_FieldType", 1) if vm.emit_declared_field_type(&field).is_some() => {
                    let ty = vm.emit_declared_field_type(&field).unwrap();
                    Ok(Some(Value::Object(vm.reflection_object(RuntimeToken::Type(ty.into()))?)))
                }
                ("get_FieldType", 1) => {
                    let ty = vm.resolve_sig(
                        field.assembly,
                        &definition.ty,
                        &field.owner.generic_args,
                        &[],
                    )?;
                    Ok(Some(Value::Object(
                        vm.reflection_object(RuntimeToken::Type(ty.into()))?,
                    )))
                }
                ("GetValue", 2) => {
                    let value = vm.reflection_get_field_value(&field, &args[1])?;
                    let ty = vm.resolve_sig(
                        field.assembly,
                        &definition.ty,
                        &field.owner.generic_args,
                        &[],
                    )?;
                    Ok(Some(vm.box_for_type(value, &ty)?))
                }
                ("SetValue", 3) => {
                    let ty = vm.resolve_sig(
                        field.assembly,
                        &definition.ty,
                        &field.owner.generic_args,
                        &[],
                    )?;
                    let value = if matches!(args[2], Value::Null) {
                        vm.default_value(&ty)?
                    } else {
                        vm.unbox_for_type(args[2].clone(), &ty)?
                    };
                    vm.reflection_set_field_value(&field, &args[1], value)?;
                    Ok(None)
                }
                _ => Err(unsupported(e)),
            }
        }
    }
}
