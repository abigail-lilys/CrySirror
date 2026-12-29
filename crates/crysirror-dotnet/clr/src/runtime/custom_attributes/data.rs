use super::*;

impl Runtime {
    fn ca_canonical_value(&mut self, value: Value) -> Result<Value> {
        if let Value::Object(object) = &value {
            if let ObjectData::Boxed { ty, value: inner } = self.heap.get(*object)?.clone() {
                if let Some(storage) = self.enum_storage_type(&ty)? {
                    return self.box_for_type(inner, &storage);
                }
            }
        }
        Ok(value)
    }
    pub(super) fn ca_constructor(
        &mut self,
        assembly: usize,
        token: u32,
    ) -> Result<AttributeConstructor> {
        let target = self.resolve_method(assembly, token, &[], &[])?;
        let (owner, name, signature, context, type_args, method_args) = match &target {
            CallTarget::Managed(method) => {
                let definition = self
                    .assembly(method.assembly)?
                    .method(method.token)?
                    .clone();
                let owner = TypeHandle {
                    assembly: method.assembly,
                    token: definition.owner,
                    generic_args: (method.type_args.clone()).into(),
                };
                (
                    owner,
                    definition.name,
                    definition.signature,
                    method.assembly,
                    method.type_args.clone(),
                    method.method_args.clone(),
                )
            }
            CallTarget::External(external) => (
                external.owner.clone(),
                external.name.clone(),
                external.signature.clone(),
                external.assembly,
                external.owner.generic_args.clone(),
                external.method_args.clone().into(),
            ),
        };
        if name != ".ctor"
            || !signature.has_this
            || signature.explicit_this
            || signature.calling_convention != 0
            || signature.generic_arity != 0
            || signature.sentinel.is_some()
            || !signature.return_type.is_void()
        {
            return Err(format_error(
                "custom attribute constructor has an invalid signature",
            ));
        }
        let parameters = signature
            .params
            .iter()
            .map(|sig| self.resolve_sig(context, sig, &type_args, &method_args))
            .collect::<Result<Vec<_>>>()?;
        let shapes = parameters
            .iter()
            .map(|ty| self.ca_shape(ty))
            .collect::<Result<Vec<_>>>()?;
        Ok(AttributeConstructor {
            target,
            owner,
            parameters,
            shapes,
        })
    }

    pub(super) fn ca_decode(
        &mut self,
        assembly: usize,
        attribute: &CustomAttribute,
        ctor: &AttributeConstructor,
    ) -> Result<DecodedCustomAttribute> {
        let (fixed_arguments, mut offset) =
            crate::metadata::decode_attribute_fixed(&attribute.value, &ctor.shapes, |name| {
                let ty = self.ca_resolve_serialized(assembly, name)?;
                self.ca_shape(&ty)
            })
            .map_err(decode_error)?;
        // CoreCLR8 CustomAttributeData preserves Everett's absent/partial
        // named-count behavior and ignores trailing bytes. The public metadata
        // decoder remains strict and independently follows the ECMA encoding.
        let count = if attribute.value.len() - offset < 2 {
            0
        } else {
            let count = i16::from_le_bytes([attribute.value[offset], attribute.value[offset + 1]]);
            offset += 2;
            count.max(0) as usize
        };
        let mut named_arguments = Vec::new();
        for _ in 0..count {
            let (argument, next) =
                crate::metadata::decode_attribute_named(&attribute.value, offset, |name| {
                    let ty = self.ca_resolve_serialized(assembly, name)?;
                    self.ca_shape(&ty)
                })
                .map_err(decode_error)?;
            named_arguments.push(argument);
            offset = next;
        }
        Ok(DecodedCustomAttribute {
            fixed_arguments,
            named_arguments,
        })
    }

    pub(super) fn ca_argument_value(
        &mut self,
        assembly: usize,
        argument: &AttributeValue,
    ) -> VmResult<Value> {
        self.ca_work()?;
        Ok(match &argument.value {
            AttributeValueData::Scalar(value) => match value {
                Constant::Bool(v) => Value::I32(i32::from(*v)),
                Constant::Char(v) => Value::I32(i32::from(*v)),
                Constant::I1(v) => Value::I32(i32::from(*v)),
                Constant::U1(v) => Value::I32(i32::from(*v)),
                Constant::I2(v) => Value::I32(i32::from(*v)),
                Constant::U2(v) => Value::I32(i32::from(*v)),
                Constant::I4(v) => Value::I32(*v),
                Constant::U4(v) => Value::I32(*v as i32),
                Constant::I8(v) => Value::I64(*v),
                Constant::U8(v) => Value::I64(*v as i64),
                Constant::R4(v) => Value::F32(*v),
                Constant::R8(v) => Value::F64(*v),
                Constant::String(v) => Value::Object(self.string_utf16(v.clone())?),
                Constant::Null => Value::Null,
            },
            AttributeValueData::Type(None) | AttributeValueData::Array(None) => Value::Null,
            AttributeValueData::Type(Some(name)) => {
                if name.is_empty() {
                    return Err(format_error("empty serialized attribute Type name").into());
                }
                let ty = self
                    .ca_resolve_serialized(assembly, name)
                    .map_err(decode_error)?;
                Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?)
            }
            AttributeValueData::Boxed(value) => {
                let result = self.ca_argument_value(assembly, value)?;
                let ty = self
                    .ca_value_type(assembly, &value.ty)
                    .map_err(decode_error)?;
                self.box_for_type(result, &ty)?
            }
            AttributeValueData::Array(Some(values)) => {
                let AttributeType::Array(element) = &argument.ty else {
                    return Err(invalid("attribute array type missing").into());
                };
                let element = self
                    .ca_value_type(assembly, element)
                    .map_err(decode_error)?;
                let mark = self.transient_roots.len();
                let result = (|| {
                    let mut items = Vec::new();
                    for value in values {
                        let value = self.ca_argument_value(assembly, value)?;
                        self.transient_roots.push(value.clone());
                        items.push(value);
                    }
                    Ok(Value::Object(self.make_array(element, items)?))
                })();
                self.transient_roots.truncate(mark);
                return result;
            }
        })
    }

    pub(super) fn ca_typed_argument(
        &mut self,
        assembly: usize,
        argument: &AttributeValue,
    ) -> VmResult<Value> {
        if matches!(&argument.value,AttributeValueData::Type(Some(name)) if name.is_empty()) {
            return Err(
                managed("System.ArgumentException", "serialized Type name is empty").into(),
            );
        }
        if let AttributeValueData::Boxed(value) = &argument.value {
            return self.ca_typed_argument(assembly, value);
        }
        let ty = self
            .ca_value_type(assembly, &argument.ty)
            .map_err(decode_error)?;
        let value = if let AttributeValueData::Array(Some(values)) = &argument.value {
            let mark = self.transient_roots.len();
            let result = (|| {
                let mut items = Vec::new();
                for item in values {
                    let value = self.ca_typed_argument(assembly, item)?;
                    self.transient_roots.push(value.clone());
                    items.push(value);
                }
                let element = self.builtin_type(TYPED);
                self.ca_readonly(element, items)
            })();
            self.transient_roots.truncate(mark);
            result?
        } else {
            let value = self.ca_argument_value(assembly, argument)?;
            let boxed_type = if let Some(storage) = self.enum_storage_type(&ty)? {
                storage
            } else {
                ty.clone()
            };
            self.box_for_type(value, &boxed_type)?
        };
        let record_type = self.builtin_type(TYPED);
        Ok(Value::Struct(Box::new(StructValue {
            ty: record_type.clone(),
            fields: crate::value::FieldMap::from_iter([
                (
                    field(&record_type, ARG_TYPE),
                    Value::Token(RuntimeToken::Type(ty.into())),
                ),
                (field(&record_type, ARG_VALUE), value),
            ]),
        })))
    }

    pub(super) fn ca_constructor_object(&mut self, ctor: &AttributeConstructor) -> Result<Value> {
        let (assembly, token) = match &ctor.target {
            CallTarget::Managed(method) => (method.assembly, method.token),
            CallTarget::External(_) => {
                return self.ca_builtin_constructor_object(&ctor.owner, &ctor.parameters)
            }
        };
        self.ca_instance(
            "System.Reflection.ConstructorInfo",
            &[
                (META_ASSEMBLY, Value::I64(assembly as i64)),
                (META_TOKEN, Value::I32(token as i32)),
                (
                    DECLARING_TYPE,
                    Value::Token(RuntimeToken::Type(ctor.owner.clone().into())),
                ),
            ],
        )
    }

    pub(super) fn ca_named_object(&mut self, member: &NamedMember) -> Result<Value> {
        match member {
            NamedMember::Field(field, _) => Ok(Value::Object(
                self.reflection_object(RuntimeToken::Field(field.clone().into()))?,
            )),
            NamedMember::Property(owner, token, _) => {
                self.ca_member_object("System.Reflection.PropertyInfo", owner, *token)
            }
            NamedMember::Intrinsic(owner, name, ty, is_field) => {
                let name = Value::Object(self.string(name)?);
                self.ca_instance(
                    if *is_field {
                        "System.Reflection.FieldInfo"
                    } else {
                        "System.Reflection.PropertyInfo"
                    },
                    &[
                        (
                            DECLARING_TYPE,
                            Value::Token(RuntimeToken::Type(owner.clone().into())),
                        ),
                        (META_TOKEN, Value::I32(0)),
                        (ARG_TYPE, Value::Token(RuntimeToken::Type(ty.clone().into()))),
                        (ARG_VALUE, name),
                    ],
                )
            }
        }
    }

    pub(super) fn ca_data_object(
        &mut self,
        assembly: usize,
        attribute: &CustomAttribute,
    ) -> VmResult<Value> {
        let ctor = self.ca_constructor(assembly, attribute.constructor)?;
        let decoded = self.ca_decode(assembly, attribute, &ctor)?;
        let mark = self.transient_roots.len();
        let result = (|| {
            let constructor = self.ca_constructor_object(&ctor)?;
            self.transient_roots.push(constructor.clone());
            let mut fixed = Vec::new();
            for argument in &decoded.fixed_arguments {
                let value = self.ca_typed_argument(assembly, argument)?;
                self.transient_roots.push(value.clone());
                fixed.push(value);
            }
            let mut named = Vec::new();
            let mut keys = HashSet::default();
            for argument in &decoded.named_arguments {
                let member = self.ca_find_named(&ctor.owner, argument, true)?;
                let key = (
                    matches!(
                        member,
                        NamedMember::Field(..) | NamedMember::Intrinsic(_, _, _, true)
                    ),
                    argument.name.clone(),
                );
                if !keys.insert(key) {
                    return Err(format_error("duplicate named custom attribute argument").into());
                }
                let order = self.ca_named_order(&ctor.owner, &member)?;
                let info = self.ca_named_object(&member)?;
                self.transient_roots.push(info.clone());
                let typed = self.ca_typed_argument(assembly, &argument.value)?;
                self.transient_roots.push(typed.clone());
                let ty = self.builtin_type(NAMED);
                let value = Value::Struct(Box::new(StructValue {
                    ty: ty.clone(),
                    fields: crate::value::FieldMap::from_iter([
                        (field(&ty, NAMED_MEMBER), info),
                        (field(&ty, NAMED_VALUE), typed),
                    ]),
                }));
                self.transient_roots.push(value.clone());
                named.push((order, value));
            }
            named.sort_by_key(|(order, _)| *order);
            let typed = self.builtin_type(TYPED);
            let fixed = self.ca_readonly(typed, fixed)?;
            self.transient_roots.push(fixed.clone());
            let named_type = self.builtin_type(NAMED);
            let named =
                self.ca_readonly(named_type, named.into_iter().map(|(_, v)| v).collect())?;
            self.transient_roots.push(named.clone());
            self.ca_instance(
                CAD,
                &[
                    (CAD_CTOR, constructor),
                    (CAD_TYPE, Value::Token(RuntimeToken::Type(ctor.owner.into()))),
                    (CAD_FIXED, fixed),
                    (CAD_NAMED, named),
                ],
            )
            .map_err(Trap::from)
        })();
        self.transient_roots.truncate(mark);
        result
    }

    pub(super) fn ca_data_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
    ) -> VmResult<Option<Value>> {
        if owner == CAD && e.name == "GetCustomAttributes" {
            return self.ca_query_call(e, args, owner);
        }
        let void = TypeHandle::builtin(1);
        let object = TypeHandle::builtin(28);
        let boolean = TypeHandle::builtin(2);
        let type_type = self.builtin_type("System.Type");
        if owner == CAD {
            let expected = match e.name.as_str() {
                "get_AttributeType" => type_type,
                "get_Constructor" => self.builtin_type("System.Reflection.ConstructorInfo"),
                "get_ConstructorArguments" => {
                    let t = self.builtin_type(TYPED);
                    self.ca_type("System.Collections.Generic.IList`1", &[t])
                }
                "get_NamedArguments" => {
                    let t = self.builtin_type(NAMED);
                    self.ca_type("System.Collections.Generic.IList`1", &[t])
                }
                _ => return Err(unsupported(e)),
            };
            if !self.ca_match(e, args, true, &[], &expected, 0) {
                return Err(unsupported(e));
            }
            let token = match e.name.as_str() {
                "get_AttributeType" => CAD_TYPE,
                "get_Constructor" => CAD_CTOR,
                "get_ConstructorArguments" => CAD_FIXED,
                _ => CAD_NAMED,
            };
            let value = self.ca_get(&args[0], token)?;
            return Ok(Some(if let Value::Token(RuntimeToken::Type(ty)) = value {
                Value::Object(self.reflection_object(RuntimeToken::Type(ty))?)
            } else {
                value
            }));
        }
        let own_type = self.builtin_type(owner);
        if owner == TYPED {
            match e.name.as_str() {
                "get_ArgumentType" if self.ca_match(e, args, true, &[], &type_type, 0) => {
                    return Ok(Some(match self.ca_get(&args[0], ARG_TYPE)? {
                        Value::Token(RuntimeToken::Type(ty)) => {
                            Value::Object(self.reflection_object(RuntimeToken::Type(ty))?)
                        }
                        Value::Null => Value::Null,
                        _ => return Err(invalid("typed attribute argument Type storage").into()),
                    }));
                }
                "get_Value" if self.ca_match(e, args, true, &[], &object, 0) => {
                    return Ok(Some(self.ca_get(&args[0], ARG_VALUE)?))
                }
                ".ctor" => {
                    let (ty, value) = if self.ca_match(e, args, true, &[object.clone()], &void, 0) {
                        if matches!(args[1], Value::Null) {
                            return Err(null("value").into());
                        }
                        (self.value_type(&args[1])?, args[1].clone())
                    } else if self.ca_match(e, args, true, &[type_type, object.clone()], &void, 0) {
                        if matches!(args[1], Value::Null) {
                            return Err(null("argumentType").into());
                        }
                        (self.reflected_type(&args[1])?, args[2].clone())
                    } else {
                        return Err(unsupported(e));
                    };
                    let canonical = if let Value::Object(boxed) = &value {
                        match self.heap.get(*boxed)?.clone() {
                            ObjectData::Boxed {
                                ty: enum_type,
                                value: inner,
                            } => {
                                if let Some(storage) = self.enum_storage_type(&enum_type)? {
                                    self.box_for_type(inner, &storage)?
                                } else {
                                    value
                                }
                            }
                            _ => value,
                        }
                    } else {
                        value
                    };
                    self.ca_put(&args[0], ARG_TYPE, Value::Token(RuntimeToken::Type(ty.into())))?;
                    self.ca_put(&args[0], ARG_VALUE, canonical)?;
                    return Ok(None);
                }
                _ => (),
            }
        } else {
            let typed = self.builtin_type(TYPED);
            let member_type = self.builtin_type("System.Reflection.MemberInfo");
            match e.name.as_str() {
                "get_MemberInfo" if self.ca_match(e, args, true, &[], &member_type, 0) => {
                    return Ok(Some(self.ca_get(&args[0], NAMED_MEMBER)?))
                }
                "get_TypedValue" if self.ca_match(e, args, true, &[], &typed, 0) => {
                    return Ok(Some(self.ca_get(&args[0], NAMED_VALUE)?))
                }
                "get_IsField" if self.ca_match(e, args, true, &[], &boolean, 0) => {
                    let member = self.ca_get(&args[0], NAMED_MEMBER)?;
                    if matches!(member, Value::Null) {
                        return Ok(Some(Value::I32(0)));
                    }
                    let ty = self.value_type(&member)?;
                    return Ok(Some(Value::I32(i32::from(
                        self.base_type_name(&ty)? == "System.Reflection.FieldInfo",
                    ))));
                }
                "get_MemberName"
                    if self.ca_match(e, args, true, &[], &TypeHandle::builtin(14), 0) =>
                {
                    let member = self.ca_get(&args[0], NAMED_MEMBER)?;
                    return Ok(Some(Value::Object(
                        self.string(&self.ca_member_name(&member)?)?,
                    )));
                }
                ".ctor" => {
                    let typed_value = if self.ca_match(
                        e,
                        args,
                        true,
                        &[member_type.clone(), typed.clone()],
                        &void,
                        0,
                    ) {
                        args[2].clone()
                    } else if self.ca_match(e, args, true, &[member_type, object.clone()], &void, 0)
                    {
                        if matches!(args[1], Value::Null) {
                            return Err(null("memberInfo").into());
                        }
                        let ty = self.ca_member_value_type(&args[1])?;
                        let value = self.ca_canonical_value(args[2].clone())?;
                        Value::Struct(Box::new(StructValue {
                            ty: typed.clone(),
                            fields: crate::value::FieldMap::from_iter([
                                (
                                    field(&typed, ARG_TYPE),
                                    Value::Token(RuntimeToken::Type(ty.into())),
                                ),
                                (field(&typed, ARG_VALUE), value),
                            ]),
                        }))
                    } else {
                        return Err(unsupported(e));
                    };
                    if matches!(args[1], Value::Null) {
                        return Err(null("memberInfo").into());
                    }
                    self.ca_put(&args[0], NAMED_MEMBER, args[1].clone())?;
                    self.ca_put(&args[0], NAMED_VALUE, typed_value)?;
                    return Ok(None);
                }
                _ => (),
            }
        }
        let static_equality = matches!(e.name.as_str(), "op_Equality" | "op_Inequality")
            && self.ca_match(
                e,
                args,
                false,
                &[own_type.clone(), own_type.clone()],
                &boolean,
                0,
            );
        let instance_equality = e.name == "Equals"
            && (self.ca_match(e, args, true, &[own_type.clone()], &boolean, 0)
                || self.ca_match(e, args, true, &[object], &boolean, 0));
        if static_equality || instance_equality {
            let left = self.deref(&args[0])?;
            let right = self.deref(&args[1])?;
            let equal = if self.value_type(&right).ok().as_ref() != Some(&own_type) {
                false
            } else if owner == TYPED {
                self.ca_get(&left, ARG_TYPE)? == self.ca_get(&right, ARG_TYPE)?
                    && self.ca_get(&left, ARG_VALUE)? == self.ca_get(&right, ARG_VALUE)?
            } else {
                let lm = self.ca_get(&left, NAMED_MEMBER)?;
                let rm = self.ca_get(&right, NAMED_MEMBER)?;
                let lv = self.ca_get(&left, NAMED_VALUE)?;
                let rv = self.ca_get(&right, NAMED_VALUE)?;
                self.ca_member_identity_equal(&lm, &rm)?
                    && self.ca_get(&lv, ARG_TYPE)? == self.ca_get(&rv, ARG_TYPE)?
                    && self.ca_get(&lv, ARG_VALUE)? == self.ca_get(&rv, ARG_VALUE)?
            };
            return Ok(Some(Value::I32(i32::from(if e.name == "op_Inequality" {
                !equal
            } else {
                equal
            }))));
        }
        Err(unsupported(e))
    }
}
