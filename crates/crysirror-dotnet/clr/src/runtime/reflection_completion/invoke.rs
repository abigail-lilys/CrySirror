use super::*;

// The CoreCLR 8 widening table is deliberately distinct from Convert: it
// never parses a string, narrows a number or consults IConvertible.
const WIDEN: [u16; 14] = [
    0, 0, 0x0004, 0x3f88, 0x3550, 0x3fe8, 0x3540, 0x3f88, 0x3500, 0x3e00, 0x3400, 0x3800, 0x3000,
    0x2000,
];

fn widened(value: &Value, source: u32, target: u32) -> Result<Value> {
    let integer = match source {
        2 => i128::from(value.as_i32()? != 0),
        3 | 7 => i128::from(value.as_i32()? as u16),
        4 => i128::from(value.as_i32()? as i8),
        5 => i128::from(value.as_i32()? as u8),
        6 => i128::from(value.as_i32()? as i16),
        8 => i128::from(value.as_i32()?),
        9 => i128::from(value.as_i32()? as u32),
        10 => i128::from(value.as_i64()?),
        11 => i128::from(value.as_i64()? as u64),
        12 | 13 => 0,
        _ => return Err(argument("reflection primitive conversion is invalid")),
    };
    Ok(match target {
        2..=9 => Value::I32(integer as i32),
        10 | 11 => Value::I64(integer as i64),
        12 => Value::F32(match value {
            Value::F32(v) if source == 12 => *v,
            _ => integer as f32,
        }),
        13 => Value::F64(match value {
            Value::F32(v) if source == 12 => f64::from(*v),
            Value::F64(v) if source == 13 => *v,
            _ => integer as f64,
        }),
        _ => return Err(argument("reflection primitive conversion is invalid")),
    })
}

enum WriteBack {
    Direct(Value, TypeHandle),
    Reference(ObjectRef, TypeHandle),
}

impl Runtime {
    pub(super) fn reflection_invoke_api(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
        params: &[&str],
        returned: &str,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this || returned != "System.Object" {
            return Err(unsupported(e));
        }
        let (new_instance, target, flags, binder, parameters, culture) = match params {
            ["System.Object", "System.Object[]"] => (
                false,
                args[1].clone(),
                0,
                Value::Null,
                args[2].clone(),
                Value::Null,
            ),
            ["System.Object", "System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Object[]", "System.Globalization.CultureInfo"] => {
                (
                    false,
                    args[1].clone(),
                    args[2].as_i32()?,
                    args[3].clone(),
                    args[4].clone(),
                    args[5].clone(),
                )
            }
            ["System.Object[]"] if owner == "System.Reflection.ConstructorInfo" => (
                true,
                Value::Null,
                0,
                Value::Null,
                args[1].clone(),
                Value::Null,
            ),
            ["System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Object[]", "System.Globalization.CultureInfo"]
                if owner == "System.Reflection.ConstructorInfo" =>
            {
                (
                    true,
                    Value::Null,
                    args[1].as_i32()?,
                    args[2].clone(),
                    args[3].clone(),
                    args[4].clone(),
                )
            }
            _ => return Err(unsupported(e)),
        };
        let method = self.reflection_member_method(&args[0])?;
        let definition = self.reflection_method_definition(&method)?;
        if owner == "System.Reflection.ConstructorInfo"
            && !matches!(definition.name.as_str(), ".ctor" | ".cctor")
        {
            return Err(argument("expected ConstructorInfo").into());
        }
        if owner == "System.Reflection.MethodInfo"
            && matches!(definition.name.as_str(), ".ctor" | ".cctor")
        {
            return Err(argument("expected MethodInfo").into());
        }
        let values = if matches!(parameters, Value::Null) {
            vec![]
        } else {
            self.array_elements(&parameters)?
        };
        if new_instance {
            let declaring = self.reflection_method_owner(&method, &definition);
            if self.reflection_contains_generic_parameters(&declaring)? {
                return Err(managed(
                    "System.MemberAccessException",
                    "cannot construct an open generic type",
                )
                .into());
            }
            if self.generic_type_is_abstract(&declaring)? {
                return Err(managed(
                    "System.MemberAccessException",
                    "cannot construct an abstract type",
                )
                .into());
            }
            if !definition.signature.has_this {
                return Err(managed(
                    "System.MemberAccessException",
                    "cannot create an instance using a type initializer",
                )
                .into());
            }
            if self.generic_type_is_byref_like(&declaring)? {
                return Err(managed(
                    "System.NotSupportedException",
                    "byref-like types cannot be boxed",
                )
                .into());
            }
            self.reflection_construct_with_options(
                &method,
                &values,
                parameters.object_ref(),
                flags,
                &binder,
                &culture,
            ).map(Some)
        } else {
            self.reflection_invoke_with_options(
                &method,
                &target,
                &values,
                parameters.object_ref(),
                flags,
                &binder,
                &culture,
            )
            .map(Some)
        }
    }

    fn reflection_try_argument(
        &mut self,
        value: &Value,
        signature: &TypeHandle,
    ) -> VmResult<Option<(Value, Option<bool>)>> {
        let (ty, byref) = match self.compound_elements.get(signature).cloned() {
            Some((element, CompoundTypeKind::ByRef)) => (element, true),
            Some((_, CompoundTypeKind::Pointer)) => {
                return Err(Error::Unsupported(
                    "reflection pointer arguments require the native pointer boxing contract"
                        .into(),
                )
                .into())
            }
            _ => (signature.clone(), false),
        };
        if self.generic_type_is_byref_like(&ty)? {
            return Err(managed(
                "System.NotSupportedException",
                "byref-like reflection argument",
            )
            .into());
        }
        if matches!(value, Value::Null) {
            let raw = self.default_value(&ty)?;
            return Ok(Some((
                raw,
                if byref {
                    Some(true)
                } else if self.is_value_type(&ty)? {
                    Some(false)
                } else {
                    None
                },
            )));
        }
        let actual = self.value_type(value)?;
        if actual == ty || self.assignable(value, &ty)? {
            let raw = self.unbox_for_type(value.clone(), &ty)?;
            let copy_back = if byref || self.nullable_inner(&ty)?.is_some() {
                Some(true)
            } else if actual == ty {
                None
            } else {
                Some(false)
            };
            return Ok(Some((raw, copy_back)));
        }
        if byref {
            return Ok(None);
        }
        let from = self
            .enum_storage_type(&actual)?
            .unwrap_or_else(|| actual.clone());
        let to = self.enum_storage_type(&ty)?.unwrap_or_else(|| ty.clone());
        if from.is_builtin()
            && to.is_builtin()
            && (2..=13).contains(&from.token)
            && (2..=13).contains(&to.token)
            && WIDEN[from.token as usize] & (1u16 << to.token) != 0
        {
            let raw = self.unbox_for_type(value.clone(), &actual)?;
            return Ok(Some((widened(&raw, from.token, to.token)?, Some(false))));
        }
        Ok(None)
    }

    pub(super) fn reflection_convert_argument(
        &mut self,
        value: Value,
        ty: &TypeHandle,
        binder: &Value,
        culture: &Value,
        flags: i32,
    ) -> VmResult<(Value, Option<bool>)> {
        if let Some(converted) = self.reflection_try_argument(&value, ty)? {
            return Ok(converted);
        }
        let custom = !matches!(binder, Value::Null)
            && !self.reflection_is_sentinel(binder, "System.DefaultBinder")?;
        if flags & EXACT_BINDING == 0 && custom {
            let type_type = self.builtin_type("System.Type");
            let culture_type = self.builtin_type("System.Globalization.CultureInfo");
            let reflected = Value::Object(self.reflection_object(RuntimeToken::Type(ty.clone().into()))?);
            self.transient_roots.push(reflected.clone());
            let converted = self.reflection_private_callback(
                binder.clone(),
                "System.Reflection.Binder",
                "ChangeType",
                vec![TypeHandle::builtin(28), type_type, culture_type],
                TypeHandle::builtin(28),
                &[value, reflected, culture.clone()],
            )?;
            self.transient_roots.push(converted.clone());
            // CheckValue marks a direct binder assignment for copyback. A
            // subsequent primitive widening retains TryChangeType's result.
            let direct = !matches!(converted, Value::Null) && self.assignable(&converted, ty)?;
            if let Some((raw, copied)) = self.reflection_try_argument(&converted, ty)? {
                return Ok((raw, if direct { Some(true) } else { copied }));
            }
        }
        Err(argument("object cannot be converted to the parameter type").into())
    }

    pub(crate) fn reflection_invoke_with_options(
        &mut self,
        method: &MethodHandle,
        target: &Value,
        parameters: &[Value],
        parameter_array: Option<ObjectRef>,
        flags: i32,
        binder: &Value,
        culture: &Value,
    ) -> VmResult<Value> {
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(parameters);
        self.transient_roots
            .extend([target.clone(), binder.clone(), culture.clone()]);
        if let Some(array) = parameter_array {
            self.transient_roots.push(Value::Object(array));
        }
        let result = self.reflection_invoke_prepared(
            method,
            target,
            parameters,
            parameter_array,
            flags,
            binder,
            culture,
            false,
        );
        self.transient_roots.truncate(mark);
        result
    }

    pub(crate) fn reflection_construct_with_options(
        &mut self,
        method: &MethodHandle,
        parameters: &[Value],
        parameter_array: Option<ObjectRef>,
        flags: i32,
        binder: &Value,
        culture: &Value,
    ) -> VmResult<Value> {
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(parameters);
        self.transient_roots.extend([
            Value::MethodPtr(method.clone().into()), binder.clone(), culture.clone(),
        ]);
        if let Some(array) = parameter_array {
            self.transient_roots.push(Value::Object(array));
        }
        let result = self.reflection_invoke_prepared(
            method, &Value::Null, parameters, parameter_array, flags, binder, culture, true,
        );
        self.transient_roots.truncate(mark);
        result
    }

    fn reflection_invoke_prepared(
        &mut self,
        method: &MethodHandle,
        target: &Value,
        parameters: &[Value],
        parameter_array: Option<ObjectRef>,
        flags: i32,
        binder: &Value,
        culture: &Value,
        construct: bool,
    ) -> VmResult<Value> {
        let definition = self.reflection_method_definition(method)?;
        let signature = definition.signature.clone();
        let owner = self.reflection_method_owner(method, &definition);
        if signature.generic_arity as usize != method.method_args.len()
            || self.reflection_contains_generic_parameters(&owner)?
            || method
                .method_args
                .iter()
                .map(|ty| self.reflection_contains_generic_parameters(ty))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .any(|open| open)
        {
            return Err(managed(
                "System.InvalidOperationException",
                "cannot invoke a method with unbound generic parameters",
            )
            .into());
        }
        if signature.calling_convention != 0 || signature.sentinel.is_some() {
            return Err(managed(
                "System.NotSupportedException",
                "vararg reflection invocation",
            )
            .into());
        }
        let returned = self.resolve_sig(
            method.assembly,
            &signature.return_type,
            &method.type_args,
            &method.method_args,
        )?;
        let return_element = match self.compound_elements.get(&returned).cloned() {
            Some((element, CompoundTypeKind::ByRef)) => Some(element),
            _ => None,
        };
        if self.generic_type_is_byref_like(return_element.as_ref().unwrap_or(&returned))? {
            return Err(managed(
                "System.NotSupportedException",
                "byref-like reflection result",
            )
            .into());
        }
        let mut args = Vec::new();
        if signature.has_this && !construct {
            if matches!(target, Value::Null) {
                return Err(managed(
                    "System.Reflection.TargetException",
                    "instance method requires a target",
                )
                .into());
            }
            if !self.assignable(target, &owner)? {
                return Err(managed(
                    "System.Reflection.TargetException",
                    "target is not an instance of the declaring type",
                )
                .into());
            }
            args.push(if self.is_value_type(&owner)? {
                Value::ByRef(ManagedByRef::Boxed(target.as_object()?))
            } else {
                target.clone()
            });
        }
        if signature.params.len() != parameters.len() {
            return Err(managed(
                "System.Reflection.TargetParameterCountException",
                "parameter count mismatch",
            )
            .into());
        }
        let mut writebacks = Vec::new();
        for (index, (sig, original)) in signature.params.iter().zip(parameters).enumerate() {
            let ty =
                self.resolve_sig(method.assembly, sig, &method.type_args, &method.method_args)?;
            let mut copy_back = false;
            let value = if self.reflection_is_sentinel(original, MISSING)? {
                copy_back = true;
                self.reflection_argument_default(method, index)?
            } else {
                original.clone()
            };
            self.transient_roots.push(value.clone());
            let (raw, changed) =
                self.reflection_convert_argument(value, &ty, binder, culture, flags)?;
            if let Some(changed) = changed {
                copy_back = changed;
            }
            self.transient_roots.push(raw.clone());
            if let Some((element, CompoundTypeKind::ByRef)) =
                self.compound_elements.get(&ty).cloned()
            {
                let storage = self.heap.allocate(ObjectData::Array {
                    element_type: element.clone(),
                    lengths: vec![1],
                    lower_bounds: vec![0],
                    elements: vec![raw].into(),
                })?;
                self.transient_roots.push(Value::Object(storage));
                args.push(Value::ByRef(ManagedByRef::ArrayElement {
                    array: storage,
                    index: 0,
                }));
                writebacks.push((index, WriteBack::Reference(storage, element)));
            } else {
                if copy_back {
                    writebacks.push((index, WriteBack::Direct(raw.clone(), ty)));
                }
                args.push(raw);
            }
        }
        let mut call = self.reflection_call_target(method, &definition);
        if signature.has_this && definition.flags & 0x40 != 0 && !construct {
            call = self.virtual_target(call, target)?;
        }
        let mut constructed = None;
        let result = self.with_exception_boundary(|runtime| {
            if construct {
                // Bind and validate first. A failed type initializer must not
                // publish an instance or register a finalizer for that instance.
                runtime.ensure_method_initialized(&owner, &definition)?;
                let value_type = runtime.is_value_type(&owner)?;
                let instance = if value_type {
                    let value = runtime.default_value(&owner)?;
                    runtime.box_for_type(value, &owner)?
                } else {
                    Value::Object(runtime.new_object(&owner)?)
                };
                runtime.transient_roots.push(instance.clone());
                args.insert(0, if value_type {
                    Value::ByRef(ManagedByRef::Boxed(instance.as_object()?))
                } else { instance.clone() });
                constructed = Some(instance);
            }
            runtime.invoke_target(call, args)
        });
        let result = match result {
            Ok(value) => value,
            Err(error) => {
                let error = self.normalize_trap(error);
                if flags & DO_NOT_WRAP != 0 {
                    return Err(error);
                }
                return match error {
                    Trap::Exception(inner) => {
                        let _root = self.heap.root(inner)?;
                        let ty = self.builtin_type("System.Reflection.TargetInvocationException");
                        let wrapped = self.heap.allocate(ObjectData::Exception {
                            ty,
                            message: "Exception has been thrown by the target of an invocation."
                                .into(),
                            inner: Some(inner),
                            stack_trace: vec![],
                        })?;
                        Err(Trap::Exception(wrapped))
                    }
                    other => Err(other),
                };
            }
        };
        if let Some(value) = &result {
            self.transient_roots.push(value.clone());
        }
        // CoreCLR does not copy ref/out or converted/defaulted arguments back
        // when the target throws. Ordinary mutation of referenced objects is
        // of course still observable, because the references were preserved.
        if let Some(array) = parameter_array {
            for (index, writeback) in writebacks {
                let (raw, ty) = match writeback {
                    WriteBack::Direct(value, ty) => (value, ty),
                    WriteBack::Reference(storage, ty) => match self.heap.get(storage)? {
                        ObjectData::Array { elements, .. } => (elements.at(0), ty),
                        _ => return Err(invalid("reflection byref storage is not an array").into()),
                    },
                };
                let value = self.box_for_type(raw, &ty)?;
                self.transient_roots.push(value.clone());
                let element = match self.heap.get(array)? {
                    ObjectData::Array { element_type, .. } => element_type.clone(),
                    _ => return Err(invalid("reflection parameter list is not an array").into()),
                };
                if !self.assignable(&value, &element)? {
                    return Err(managed(
                        "System.ArrayTypeMismatchException",
                        "ref/out value cannot be stored in parameter array",
                    )
                    .into());
                }
                match self.heap.get_mut(array)? {
                    ObjectData::Array { elements, .. } => {
                        elements
                            .set(index, value)
                            .map_err(|_| invalid("reflection parameter array changed shape"))?
                    }
                    _ => return Err(invalid("reflection parameter list is not an array").into()),
                }
            }
        }
        if let Some(instance) = constructed { return Ok(instance); }
        match result {
            None => Ok(Value::Null),
            Some(Value::ByRef(reference)) if return_element.is_some() => {
                let value = self.read_byref(&reference)?;
                self.box_for_type(value, &return_element.unwrap())
                    .map_err(Into::into)
            }
            Some(value) => self.box_for_type(value, &returned).map_err(Into::into),
        }
    }
}
