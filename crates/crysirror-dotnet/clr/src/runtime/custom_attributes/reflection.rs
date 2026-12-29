use super::*;

const PARAM_TYPE: u32 = 0xff00_0031;
const PARAM_POSITION: u32 = 0xff00_0032;
const PARAM_NAME: u32 = 0xff00_0033;
const PARAM_FLAGS: u32 = 0xff00_0034;
const REFLECTED_TYPE: u32 = 0xfbd1_0006;
const PARAM_MEMBER: u32 = 0xfbd1_0007;
const PROPERTY_PARAMETERS: u32 = 0xfbd1_0008;

impl Runtime {
    pub(crate) fn gc_or_metadata_property(&self, assembly: usize, token: u32) -> Result<PropertyDef> {
        if assembly == usize::MAX {
            if let Some(definition) = self.bcl_reflection_property_definition(token) { return definition; }
            if let Some(definition) = self.gc_reflection_property_definition(token) { return definition; }
        }
        self.assembly(assembly)?.property(token).cloned()
    }
    pub(super) fn ca_reflection_applies(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        owner: &str,
    ) -> bool {
        if matches!(
            owner,
            "System.Type" | "System.RuntimeType" | "System.Reflection.TypeInfo"
        ) && matches!(
            e.name.as_str(),
            "GetProperty"
                | "GetProperties"
                | "GetEvent"
                | "GetEvents"
                | "GetConstructor"
                | "GetConstructors"
                | "get_Module"
        ) {
            return true;
        }
        if matches!(
            owner,
            "System.Reflection.Assembly" | "System.Reflection.RuntimeAssembly"
        ) && e.name == "get_ManifestModule"
        {
            return true;
        }
        if matches!(
            owner,
            "System.Reflection.MethodInfo"
                | "System.Reflection.MethodBase"
                | "System.Reflection.ConstructorInfo"
        ) && matches!(
            e.name.as_str(),
            "GetParameters"
                | "get_ReturnParameter"
                | "get_ReturnTypeCustomAttributes"
                | "get_Module"
        ) {
            return true;
        }
        if matches!(
            owner,
            "System.Reflection.FieldInfo" | "System.Reflection.MemberInfo"
        ) && e.name == "get_Module"
        {
            return true;
        }
        if matches!(
            owner,
            "System.Reflection.PropertyInfo"
                | "System.Reflection.EventInfo"
                | "System.Reflection.ConstructorInfo"
                | "System.Reflection.ParameterInfo"
                | "System.Reflection.Module"
        ) {
            return true;
        }
        matches!(
            owner,
            "System.Reflection.MemberInfo"
                | "System.Reflection.FieldInfo"
                | "System.Reflection.MethodBase"
        ) && args
            .iter()
            .any(|value| self.ca_get(value, META_TOKEN).is_ok())
    }

    pub(crate) fn ca_member_object(
        &mut self,
        name: &str,
        owner: &TypeHandle,
        token: u32,
    ) -> Result<Value> {
        self.reflection_member_object_context(name, owner, token, owner)
    }

    pub(crate) fn reflection_member_object_context(
        &mut self,
        name: &str,
        owner: &TypeHandle,
        token: u32,
        reflected: &TypeHandle,
    ) -> Result<Value> {
        let mut identity = self.builtin_type(name);
        identity.generic_args = (vec![owner.clone(), reflected.clone()]).into();
        let key = FieldHandle::new(owner.assembly, token, identity);
        if let Some(value) = self.statics.get(&key) {
            return Ok(value.clone());
        }
        let value = self.ca_instance(
            name,
            &[
                (META_ASSEMBLY, Value::I64(owner.assembly as i64)),
                (META_TOKEN, Value::I32(token as i32)),
                (
                    DECLARING_TYPE,
                    Value::Token(RuntimeToken::Type(owner.clone().into())),
                ),
                (
                    REFLECTED_TYPE,
                    Value::Token(RuntimeToken::Type(reflected.clone().into())),
                ),
            ],
        )?;
        self.statics.insert(key, value.clone());
        Ok(value)
    }

    pub(crate) fn reflection_property_descriptor(
        &mut self,
        value: &Value,
    ) -> Result<(TypeHandle, PropertyDef)> {
        let target = self.ca_target(value)?;
        if target.token >> 24 != 23 {
            return Err(argument("member is not a property"));
        }
        let owner = target
            .owner
            .ok_or_else(|| invalid("property has no declaring type"))?;
        Ok((
            owner,
            self.gc_or_metadata_property(target.assembly, target.token)?,
        ))
    }

    pub(crate) fn reflection_event_accessor(
        &mut self,
        value: &Value,
        add: bool,
    ) -> Result<MethodHandle> {
        let target = self.ca_target(value)?;
        if target.token >> 24 != 20 {
            return Err(argument("reflection target is not an event"));
        }
        let event = self.assembly(target.assembly)?.event(target.token)?;
        let accessor = if add { event.add } else { event.remove };
        let token = accessor.ok_or_else(|| {
            managed(
                "System.InvalidOperationException",
                "event has no public accessor",
            )
        })?;
        if self.assembly(target.assembly)?.method(token)?.flags & 7 != 6 {
            return Err(managed(
                "System.InvalidOperationException",
                "event has no public accessor",
            ));
        }
        let owner = target
            .owner
            .ok_or_else(|| invalid("event metadata has no declaring type"))?;
        Ok(MethodHandle {
            assembly: owner.assembly,
            token,
            type_args: (self.reflection_type_context(&owner)?).into(),
            method_args: (vec![]).into(),
        })
    }

    pub(crate) fn reflection_parameter_has_attribute(
        &mut self,
        assembly: usize,
        parameter: u32,
        name: &str,
    ) -> Result<bool> {
        let rows: Vec<_> = self
            .assembly(assembly)?
            .custom_attributes
            .iter()
            .filter(|row| row.parent == parameter)
            .map(|row| row.constructor)
            .collect();
        for token in rows {
            let constructor = self.ca_constructor(assembly, token)?;
            if constructor.owner.is_builtin() && self.base_type_name(&constructor.owner)? == name {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn ca_module_object(&mut self, assembly: usize) -> Result<Value> {
        self.ca_instance(
            "System.Reflection.Module",
            &[
                (META_ASSEMBLY, Value::I64(assembly as i64)),
                (META_TOKEN, Value::I32(1)),
            ],
        )
    }

    pub(super) fn ca_target(&mut self, value: &Value) -> Result<AttributeTarget> {
        if matches!(value, Value::Null) {
            return Err(null("element"));
        }
        if let Ok(token) = self.reflected_token(value) {
            return Ok(match token {
                RuntimeToken::Type(ty) => {
                    // An intrinsic type carries its core-library definition's attributes.
                    let (assembly, token) = if ty.is_builtin() && !self.compound_elements.contains_key(&ty) {
                        self.corlib_reflection_type_origin(&ty).unwrap_or((ty.assembly, ty.token))
                    } else {
                        (ty.assembly, ty.token)
                    };
                    AttributeTarget { assembly, token, owner: Some(std::sync::Arc::unwrap_or_clone(ty)), method: None, sequence: None }
                }
                RuntimeToken::Method(method) => {
                    let definition = self.reflection_method_definition(&method)?;
                    let owner = self.reflection_method_owner(&method, &definition);
                    // A core-library descriptor carries its original row's attributes.
                    let (assembly, token) = if method.assembly == usize::MAX {
                        self.corlib_reflection_origin(method.token)
                            .or_else(|| self.corlib_reflection_method_origin(&owner, &definition))
                            .unwrap_or((method.assembly, method.token))
                    } else {
                        (method.assembly, method.token)
                    };
                    AttributeTarget {
                        assembly,
                        token,
                        owner: Some(owner),
                        method: Some(std::sync::Arc::unwrap_or_clone(method)),
                        sequence: None,
                    }
                }
                RuntimeToken::Field(field) => AttributeTarget {
                    assembly: field.assembly,
                    token: field.token,
                    owner: Some(field.owner.clone()),
                    method: None,
                    sequence: None,
                },
            });
        }
        if let Ok(assembly) = self.reflected_resource_assembly(value) {
            return Ok(AttributeTarget {
                assembly,
                token: 0x2000_0001,
                owner: None,
                method: None,
                sequence: None,
            });
        }
        let ty = self.value_type(value)?;
        let name = self.base_type_name(&ty)?;
        if !ty.is_builtin()
            || !matches!(
                name.as_str(),
                "System.Reflection.PropertyInfo"
                    | "System.Reflection.EventInfo"
                    | "System.Reflection.ConstructorInfo"
                    | "System.Reflection.ParameterInfo"
                    | "System.Reflection.Module"
                    | "System.Reflection.FieldInfo"
            )
        {
            return Err(argument("expected a runtime reflection element"));
        }
        let owner = match self.ca_get(value, DECLARING_TYPE) {
            Ok(Value::Token(RuntimeToken::Type(t))) => Some(Arc::unwrap_or_clone(t)),
            _ => None,
        };
        let assembly = match self.ca_get(value, META_ASSEMBLY) {
            Ok(Value::I64(id)) => id as usize,
            _ => owner.as_ref().map(|t| t.assembly).unwrap_or(usize::MAX),
        };
        let token = self.ca_get(value, META_TOKEN)?.as_i32()? as u32;
        let method = match self.ca_get(value, TARGET_METHOD) {
            Ok(Value::Token(RuntimeToken::Method(m))) => Some(Arc::unwrap_or_clone(m)),
            _ => None,
        };
        let sequence = match self.ca_get(value, PARAM_SEQUENCE) {
            Ok(v) => Some(v.as_i32()? as u16),
            _ => None,
        };
        Ok(AttributeTarget {
            assembly,
            token,
            owner,
            method,
            sequence,
        })
    }

    pub(super) fn ca_member_name(&self, value: &Value) -> Result<String> {
        if matches!(value, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "null named argument member",
            ));
        }
        if let Ok(token) = self.reflected_token(value) {
            return match token {
                RuntimeToken::Type(ty) => self.base_type_name(&ty).map(Into::into),
                RuntimeToken::Method(method) => {
                    Ok(self.reflection_method_definition(&method)?.name)
                }
                RuntimeToken::Field(field) => Ok(self
                    .assembly(field.assembly)?
                    .field(field.token)?
                    .name
                    .clone()),
            };
        }
        let token = self.ca_get(value, META_TOKEN)?.as_i32()? as u32;
        if token == 0 {
            return Ok(String::from_utf16_lossy(
                &self.string_value(&self.ca_get(value, ARG_VALUE)?)?,
            ));
        }
        let assembly = self.ca_get(value, META_ASSEMBLY)?.as_i64()? as usize;
        Ok(match token >> 24 {
            23 => self.gc_or_metadata_property(assembly, token)?.name,
            20 => self.assembly(assembly)?.event(token)?.name.clone(),
            6 if assembly == usize::MAX => self.reflection_method_definition(&MethodHandle::new(assembly, token))?.name,
            6 => self.assembly(assembly)?.method(token)?.name.clone(),
            10 => self.assembly(assembly)?.member_ref(token)?.name.clone(),
            _ => return Err(argument("reflection element has no member name")),
        })
    }

    pub(super) fn ca_member_identity_equal(&mut self, left: &Value, right: &Value) -> Result<bool> {
        if matches!(left, Value::Null) || matches!(right, Value::Null) {
            return Ok(left == right);
        }
        if let (Ok(a), Ok(b)) = (self.reflected_token(left), self.reflected_token(right)) {
            return Ok(a == b);
        }
        let (Ok(a), Ok(b)) = (self.ca_target(left), self.ca_target(right)) else {
            return Ok(false);
        };
        if a.token == 0 && b.token == 0 {
            return Ok(
                a.owner == b.owner && self.ca_member_name(left)? == self.ca_member_name(right)?
            );
        }
        Ok(a == b
            && self.ca_get(left, REFLECTED_TYPE).ok() == self.ca_get(right, REFLECTED_TYPE).ok())
    }

    pub(super) fn ca_member_value_type(&mut self, value: &Value) -> Result<TypeHandle> {
        if let Ok(RuntimeToken::Field(field)) = self.reflected_token(value) {
            let definition = self.assembly(field.assembly)?.field(field.token)?.clone();
            let context = self.reflection_type_context(&field.owner)?;
            return self.resolve_sig(field.assembly, &definition.ty, &context, &[]);
        }
        let target = self.ca_target(value)?;
        let owner = target
            .owner
            .ok_or_else(|| argument("member is not a field or property"))?;
        if target.token == 0 {
            let name = self.ca_member_name(value)?;
            let owner_name = self.base_type_name(&owner)?;
            let properties = intrinsic::properties(&owner_name);
            let (_, type_name, _, _) = properties
                .iter()
                .find(|(n, _, _, _)| *n == name)
                .ok_or_else(|| argument("unknown intrinsic attribute member"))?;
            return Ok(self.builtin_type(type_name));
        }
        if target.token >> 24 != 23 {
            return Err(argument("member is not a field or property"));
        }
        let definition = self.gc_or_metadata_property(target.assembly, target.token)?;
        let context = self.reflection_type_context(&owner)?;
        self.resolve_sig(
            target.assembly,
            &definition.signature.return_type,
            &context,
            &[],
        )
    }

    pub(super) fn ca_find_named(
        &mut self,
        attribute: &TypeHandle,
        argument: &NamedAttributeArgument,
        data: bool,
    ) -> Result<NamedMember> {
        let mut current = Some(attribute.clone());
        let mut seen = HashSet::default();
        while let Some(owner) = current {
            if seen.len() >= 128 || !seen.insert(owner.clone()) {
                return Err(format_error("cyclic attribute member hierarchy"));
            }
            if owner.is_builtin() {
                let owner_name = self.base_type_name(&owner)?;
                for (name, type_name, writable, is_field) in intrinsic::properties(&owner_name) {
                    if name == argument.name && is_field == argument.is_field && (data || writable)
                    {
                        let ty = self.builtin_type(type_name);
                        if self.ca_shape(&ty)? != argument.value.ty {
                            return Err(format_error("named attribute argument type mismatch"));
                        }
                        return Ok(NamedMember::Intrinsic(owner, name.into(), ty, is_field));
                    }
                }
                break;
            }
            let context = self.reflection_type_context(&owner)?;
            if argument.is_field || data {
                let fields = self
                    .assembly(owner.assembly)?
                    .type_def(owner.token)?
                    .fields
                    .clone();
                for token in fields {
                    let definition = self.assembly(owner.assembly)?.field(token)?.clone();
                    if definition.name != argument.name
                        || data && definition.flags & 0x10 != 0
                        || !data && definition.flags & 7 != 6
                        || data && owner != *attribute && definition.flags & 7 == 1
                    {
                        continue;
                    }
                    let ty = self.resolve_sig(owner.assembly, &definition.ty, &context, &[])?;
                    if ty != TypeHandle::builtin(28) && self.ca_shape(&ty)? != argument.value.ty {
                        return Err(format_error("named attribute field type mismatch"));
                    }
                    return Ok(NamedMember::Field(
                        FieldHandle::new(owner.assembly, token, owner),
                        ty,
                    ));
                }
            }
            if !argument.is_field || data {
                let properties = self
                    .assembly(owner.assembly)?
                    .properties
                    .iter()
                    .filter(|p| p.owner == owner.token)
                    .cloned()
                    .collect::<Vec<_>>();
                for property in properties {
                    if property.name != argument.name
                        || !property.signature.params.is_empty()
                        || data && !property.signature.has_this
                    {
                        continue;
                    }
                    if !data {
                        let mut public = false;
                        for method in [property.getter, property.setter].into_iter().flatten() {
                            public |= self.assembly(owner.assembly)?.method(method)?.flags & 7 == 6;
                        }
                        if !public {
                            continue;
                        }
                    }
                    let ty = self.resolve_sig(
                        owner.assembly,
                        &property.signature.return_type,
                        &context,
                        &[],
                    )?;
                    if !(data && ty == TypeHandle::builtin(28))
                        && self.ca_shape(&ty)? != argument.value.ty
                    {
                        return Err(format_error("named attribute property type mismatch"));
                    }
                    return Ok(NamedMember::Property(owner, property.token, ty));
                }
            }
            current = self.reflection_base_type(&owner)?;
        }
        Err(format_error("named attribute member was not found"))
    }

    pub(super) fn ca_named_order(
        &mut self,
        attribute: &TypeHandle,
        member: &NamedMember,
    ) -> Result<(u8, usize, u32)> {
        let (field_member, owner, token) = match member {
            NamedMember::Field(field, _) => (true, &field.owner, field.token),
            NamedMember::Property(owner, token, _) => (false, owner, *token),
            NamedMember::Intrinsic(owner, name, _, is_field) => {
                let n = self.base_type_name(owner)?;
                let index = intrinsic::properties(&n)
                    .iter()
                    .position(|(n, _, _, _)| *n == name)
                    .unwrap_or(0);
                return Ok((u8::from(!is_field), 0, index as u32));
            }
        };
        let mut current = Some(attribute.clone());
        let mut depth = 0;
        while let Some(ty) = current {
            if &ty == owner {
                break;
            }
            depth += 1;
            if depth >= 128 {
                return Err(format_error("attribute hierarchy exceeds 128"));
            }
            current = self.reflection_base_type(&ty)?;
        }
        Ok((u8::from(!field_member), depth, token))
    }

    pub(crate) fn reflection_parameter_objects(
        &mut self,
        method: &MethodHandle,
        returns: bool,
    ) -> VmResult<Value> {
        self.ca_parameter_objects(method, returns)
    }

    pub(crate) fn reflection_member_method(&mut self, value: &Value) -> Result<MethodHandle> {
        let target = self.ca_target(value)?;
        if let Some(method) = target.method {
            return Ok(method);
        }
        if target.token >> 24 != 6 {
            return Err(argument("expected a method or constructor"));
        }
        let owner = target
            .owner
            .ok_or_else(|| argument("reflection method has no declaring type"))?;
        Ok(MethodHandle {
            assembly: owner.assembly,
            token: target.token,
            type_args: (self.reflection_type_context(&owner)?).into(),
            method_args: (vec![]).into(),
        })
    }

    pub(crate) fn reflection_parameter_metadata(
        &mut self,
        value: &Value,
    ) -> Result<(MethodHandle, u32, TypeHandle, u16, Option<Constant>)> {
        let target = self.ca_target(value)?;
        let method = target
            .method
            .ok_or_else(|| argument("expected a runtime ParameterInfo"))?;
        let ty = match self.ca_get(value, PARAM_TYPE)? {
            Value::Token(RuntimeToken::Type(ty)) => ty,
            _ => return Err(invalid("ParameterInfo is missing its parameter type")),
        };
        let flags = self.ca_get(value, PARAM_FLAGS)?.as_i32()? as u16;
        let constant = if target.assembly == usize::MAX {
            self.gc_reflection_parameter_constant(&method, target.token)
                .or_else(|| self.bcl_reflection_parameter_constant(&method, target.token))
        } else if target.token == 0 {
            None
        } else {
            self.assembly(target.assembly)?
                .params
                .iter()
                .find(|p| p.token == target.token)
                .and_then(|p| p.constant.clone())
        };
        Ok((method, target.token, std::sync::Arc::unwrap_or_clone(ty), flags, constant))
    }

    pub(crate) fn reflection_attribute_constant(
        &mut self,
        assembly: usize,
        token: u32,
        raw: bool,
    ) -> VmResult<Option<Value>> {
        if token == 0 || assembly == usize::MAX {
            return Ok(None);
        }
        let attributes: Vec<_> = self
            .assembly(assembly)?
            .custom_attributes_for(token)
            .cloned()
            .collect();
        let custom = self.builtin_type("System.Runtime.CompilerServices.CustomConstantAttribute");
        let mut selected = None;
        let mut decimal = None;
        for attribute in attributes {
            let ctor = self.ca_constructor(assembly, attribute.constructor)?;
            let name = self.base_type_name(&ctor.owner)?;
            let is_decimal = ctor.owner.is_builtin()
                && name == "System.Runtime.CompilerServices.DecimalConstantAttribute";
            let is_custom = ctor.owner != custom && self.type_assignable(&ctor.owner, &custom)?;
            if !is_decimal && !is_custom {
                continue;
            }
            if raw || is_custom {
                selected = Some((attribute, ctor, name));
                break;
            }
            if decimal.is_none() {
                decimal = Some((attribute, ctor, name));
            }
        }
        let Some((attribute, ctor, name)) = selected.or(decimal) else {
            return Ok(None);
        };
        let mark = self.transient_roots.len();
        let result = (|| {
            if raw || ctor.owner.is_builtin() {
                let decoded = self.ca_decode(assembly, &attribute, &ctor)?;
                let value = if name == "System.Runtime.CompilerServices.DecimalConstantAttribute" {
                    if decoded.fixed_arguments.len() != 5 {
                        return Err(format_error("decimal constant constructor shape").into());
                    }
                    let mut parts = Vec::new();
                    for argument in &decoded.fixed_arguments {
                        parts.push(self.ca_argument_value(assembly, argument)?.as_i32()?);
                    }
                    let scale = parts[0] as u8;
                    if scale > 28 {
                        return Err(managed("System.ArgumentOutOfRangeException", "scale").into());
                    }
                    let flags = (u32::from(scale) << 16)
                        | if parts[1] as u8 != 0 { 0x8000_0000 } else { 0 };
                    let value = self.decimal_from_resource_bits([
                        parts[4] as u32,
                        parts[3] as u32,
                        parts[2] as u32,
                        flags,
                    ])?;
                    let ty = self.builtin_type("System.Decimal");
                    self.box_for_type(value, &ty)?
                } else if name == "System.Runtime.CompilerServices.DateTimeConstantAttribute" {
                    if decoded.fixed_arguments.len() != 1 {
                        return Err(format_error("DateTime constant constructor shape").into());
                    }
                    let ticks = self
                        .ca_argument_value(assembly, &decoded.fixed_arguments[0])?
                        .as_i64()?;
                    if !(0..=3_155_378_975_999_999_999).contains(&ticks) {
                        return Err(managed("System.ArgumentOutOfRangeException", "ticks").into());
                    }
                    let value = self.time_value("System.DateTime", ticks, 0, 0);
                    let ty = self.builtin_type("System.DateTime");
                    self.box_for_type(value, &ty)?
                } else {
                    let Some(named) = decoded.named_arguments.iter().find(|n| n.name == "Value")
                    else {
                        return Ok(None);
                    };
                    let value = self.ca_argument_value(assembly, &named.value)?;
                    let ty = self.ca_value_type(assembly, &named.value.ty)?;
                    self.box_for_type(value, &ty)?
                };
                return Ok(Some(value));
            }
            let instance = self.ca_construct(assembly, &attribute, &ctor)?;
            self.transient_roots.push(instance.clone());
            let value = self.reflection_private_callback(
                instance,
                "System.Runtime.CompilerServices.CustomConstantAttribute",
                "get_Value",
                vec![],
                TypeHandle::builtin(28),
                &[],
            )?;
            Ok(Some(value))
        })();
        self.transient_roots.truncate(mark);
        result
    }

    fn ca_parameter_objects(&mut self, method: &MethodHandle, returns: bool) -> VmResult<Value> {
        let definition = self.reflection_method_definition(method)?;
        let (type_context, method_context) = self.reflection_method_context(method)?;
        let owner = self.reflection_method_owner(method, &definition);
        let parameter_type = self.builtin_type("System.Reflection.ParameterInfo");
        // CoreCLR caches ParameterInfo identities but returns a fresh argument
        // array. Cache keys are internal field handles, never guest metadata.
        let mut cache_owner = parameter_type.clone();
        cache_owner.generic_args = (vec![owner.clone()]).into();
        cache_owner
            .generic_args
            .extend(method_context.iter().cloned());
        let cache_key = FieldHandle::new(
            method.assembly,
            method.token | if returns { 0x8000_0000 } else { 0 },
            cache_owner,
        );
        if let Some(cached) = self.statics.get(&cache_key).cloned() {
            if returns {
                return Ok(cached);
            }
            let values = self.array_elements(&cached)?;
            return Ok(Value::Object(self.make_array(parameter_type, values)?));
        }
        let mut values = Vec::new();
        let signatures = if returns {
            vec![(0u16, definition.signature.return_type)]
        } else {
            definition
                .signature
                .params
                .into_iter()
                .enumerate()
                .map(|(i, s)| (i as u16 + 1, s))
                .collect()
        };
        for (sequence, sig) in signatures {
            let ty = self.resolve_sig(method.assembly, &sig, &type_context, &method_context)?;
            let metadata = if method.assembly == usize::MAX {
                None
            } else {
                self.assembly(method.assembly)?
                    .params
                    .iter()
                    .find(|p| p.method == method.token && p.sequence == sequence)
                    .cloned()
            };
            let (token, name, flags) = match metadata {
                Some(p) => (p.token, Value::Object(self.string(&p.name)?), p.flags),
                None => match self.intrinsic_parameter_metadata(method, sequence) {
                    Some((token, name, flags)) => (token, match name {
                        Some(name) => Value::Object(self.string(name)?), None => Value::Null,
                    }, flags),
                    None => (0, Value::Null, 0),
                },
            };
            let object = self.ca_instance(
                "System.Reflection.ParameterInfo",
                &[
                    (META_ASSEMBLY, Value::I64(method.assembly as i64)),
                    (META_TOKEN, Value::I32(token as i32)),
                    (
                        DECLARING_TYPE,
                        Value::Token(RuntimeToken::Type(owner.clone().into())),
                    ),
                    (
                        TARGET_METHOD,
                        Value::Token(RuntimeToken::Method(method.clone().into())),
                    ),
                    (PARAM_SEQUENCE, Value::I32(sequence as i32)),
                    (PARAM_POSITION, Value::I32(sequence as i32 - 1)),
                    (PARAM_TYPE, Value::Token(RuntimeToken::Type(ty.into()))),
                    (PARAM_NAME, name),
                    (PARAM_FLAGS, Value::I32(flags as i32)),
                ],
            )?;
            values.push(object);
        }
        if returns {
            let value = values.remove(0);
            self.statics.insert(cache_key, value.clone());
            Ok(value)
        } else {
            let cached = Value::Object(self.make_array(parameter_type.clone(), values.clone())?);
            self.statics.insert(cache_key, cached);
            Ok(Value::Object(self.make_array(parameter_type, values)?))
        }
    }

    /// `GetProperties(flags)` / `GetEvents(flags)` as reflection objects.
    pub(crate) fn reflection_property_or_event_objects(&mut self, ty: &TypeHandle, event: bool, flags: u32) -> Result<Vec<Value>> {
        let name = if event { "System.Reflection.EventInfo" } else { "System.Reflection.PropertyInfo" };
        let mut found = Vec::new();
        for (owner, token) in self.ca_type_members(ty, event, flags)? {
            found.push(self.reflection_member_object_context(name, &owner, token, ty)?);
        }
        Ok(found)
    }
    pub(crate) fn ca_type_members(
        &mut self,
        ty: &TypeHandle,
        event: bool,
        flags: u32,
    ) -> Result<Vec<(TypeHandle, u32)>> {
        let mut values = Vec::new();
        let mut current = Some(ty.clone());
        let mut seen = HashSet::default();
        let mut hidden = HashSet::default();
        let mut property_hidden = HashSet::default();
        let mut slots = Vec::new();
        while let Some(owner) = current {
            if owner.is_builtin() {
                if !event {
                    if let Some(tokens) = self.bcl_reflection_property_members(&owner) {
                        if flags & 32 != 0 { return Err(Error::Unsupported("nonpublic BCL property discovery is outside the recorded public descriptor profile".into())); }
                        for token in tokens? {
                            let property=self.bcl_reflection_property_definition(token)
                                .ok_or_else(|| invalid("BCL property descriptor disappeared"))??;
                            let methods=property.getter.into_iter().chain(property.setter)
                                .map(|token| self.reflection_method_definition(&MethodHandle::new(usize::MAX,token)))
                                .collect::<Result<Vec<_>>>()?;
                            let public=methods.iter().any(|m|m.flags&7==6);
                            let private=methods.iter().all(|m|m.flags&7<=1);
                            let is_static=!property.signature.has_this;
                            if owner!=*ty && private {continue;}
                            let signature=property.signature.params.iter().chain(std::iter::once(&property.signature.return_type))
                                .map(|sig| self.resolve_sig(usize::MAX,sig,&[],&[])).collect::<Result<Vec<_>>>()?;
                            if !property_hidden.insert((property.name,signature,property.signature.has_this)){continue;}
                            if flags & if is_static{8}else{4} != 0 && flags & if public{16}else{32} != 0
                                && (owner==*ty || !is_static || flags&64!=0){values.push((owner.clone(),token));}
                        }
                        if flags&2!=0 {break;}
                        current=self.reflection_base_type(&owner)?;
                        continue;
                    }
                }
                if !event && flags & (8 | 16) == (8 | 16) && (owner == *ty || flags & 64 != 0) {
                    if let Some(tokens) = self.gc_reflection_property_members(&owner) {
                        values.extend(tokens?.into_iter().map(|token| (owner.clone(), token)));
                    }
                }
                break;
            }
            if seen.len() >= 128 || !seen.insert(owner.clone()) {
                return Err(Error::TypeLoad("cyclic reflection hierarchy".into()));
            }
            let entries = if event {
                self.assembly(owner.assembly)?
                    .events
                    .iter()
                    .filter(|p| p.owner == owner.token)
                    .map(|p| {
                        (
                            p.token,
                            p.name.clone(),
                            p.add
                                .into_iter()
                                .chain(p.remove)
                                .chain(p.raise)
                                .chain(p.others.iter().copied())
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<Vec<_>>()
            } else {
                self.assembly(owner.assembly)?
                    .properties
                    .iter()
                    .filter(|p| p.owner == owner.token)
                    .map(|p| {
                        (
                            p.token,
                            p.name.clone(),
                            p.getter
                                .into_iter()
                                .chain(p.setter)
                                .chain(p.others.iter().copied())
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            let context = self.reflection_type_context(&owner)?;
            for (token, name, accessors) in entries {
                if accessors.is_empty() {
                    continue;
                }
                let methods = accessors
                    .iter()
                    .map(|token| self.assembly(owner.assembly)?.method(*token).cloned())
                    .collect::<Result<Vec<_>>>()?;
                let public = methods.iter().any(|m| m.flags & 7 == 6);
                let private = methods.iter().all(|m| m.flags & 7 <= 1);
                let is_static = methods.iter().any(|m| !m.signature.has_this);
                if owner != *ty && private {
                    continue;
                }
                if event {
                    if !hidden.insert(name) {
                        continue;
                    }
                } else {
                    let definition = self.assembly(owner.assembly)?.property(token)?.clone();
                    let signature = definition
                        .signature
                        .params
                        .iter()
                        .chain(std::iter::once(&definition.signature.return_type))
                        .map(|sig| self.resolve_sig(owner.assembly, sig, &context, &[]))
                        .collect::<Result<Vec<_>>>()?;
                    let selected = methods.iter().find(|m| m.flags & 7 == 6);
                    if let Some(method) = selected.filter(|method| method.flags & 0x40 != 0) {
                        let handle = MethodHandle {
                            assembly: owner.assembly,
                            token: method.token,
                            type_args: (owner.generic_args.clone()).into(),
                            method_args: (Vec::new()).into(),
                        };
                        let target = self.reflection_call_target(&handle, method);
                        let slot = self.class_virtual_slot(&target, &target)?;
                        let mut duplicate = false;
                        for previous in &slots {
                            if self.same_slot(previous, &slot)? {
                                duplicate = true;
                                break;
                            }
                        }
                        if duplicate {
                            continue;
                        }
                        slots.push(slot);
                    }
                    if !property_hidden.insert((name, signature, definition.signature.has_this)) {
                        continue;
                    }
                }
                if flags & if is_static { 8 } else { 4 } != 0
                    && flags & if public { 16 } else { 32 } != 0
                    && (owner == *ty || !is_static || flags & 64 != 0)
                {
                    values.push((owner.clone(), token));
                }
            }
            if flags & 2 != 0 {
                break;
            }
            current = self.reflection_base_type(&owner)?;
        }
        Ok(values)
    }

    pub(super) fn ca_reflection_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        declared: &str,
    ) -> VmResult<Option<Value>> {
        let void = TypeHandle::builtin(1);
        let boolean = TypeHandle::builtin(2);
        let int = TypeHandle::builtin(8);
        let string = TypeHandle::builtin(14);
        let object = TypeHandle::builtin(28);
        let type_type = self.builtin_type("System.Type");
        if matches!(
            declared,
            "System.Type" | "System.RuntimeType" | "System.Reflection.TypeInfo"
        ) && e.name != "get_Module"
        {
            let ty = self.reflected_type(&args[0])?;
            if matches!(e.name.as_str(), "GetConstructors" | "GetConstructor") {
                let result_type = self.builtin_type("System.Reflection.ConstructorInfo");
                let expected = self.compound_type(result_type.clone(), CompoundTypeKind::Vector)?;
                let types_array = self.compound_type(type_type, CompoundTypeKind::Vector)?;
                let many = e.name == "GetConstructors";
                if !(many && self.ca_match(e, args, true, &[], &expected, 0)
                    || !many && self.ca_match(e, args, true, &[types_array], &result_type, 0))
                {
                    return Err(unsupported(e));
                }
                let parameters = if many {
                    Vec::new()
                } else {
                    self.array_elements(&args[1])?
                        .iter()
                        .map(|v| self.reflected_type(v))
                        .collect::<Result<Vec<_>>>()?
                };
                let mut found = Vec::new();
                if !ty.is_builtin() {
                    let methods = self
                        .assembly(ty.assembly)?
                        .type_def(ty.token)?
                        .methods
                        .clone();
                    for token in methods {
                        let method = self.assembly(ty.assembly)?.method(token)?.clone();
                        if method.name != ".ctor" || method.flags & 7 != 6 {
                            continue;
                        }
                        let context = self.reflection_type_context(&ty)?;
                        let sig = method
                            .signature
                            .params
                            .iter()
                            .map(|s| self.resolve_sig(ty.assembly, s, &context, &[]))
                            .collect::<Result<Vec<_>>>()?;
                        if many || sig == parameters {
                            found.push(self.ca_member_object(
                                "System.Reflection.ConstructorInfo",
                                &ty,
                                token,
                            )?);
                        }
                    }
                }
                if many {
                    return Ok(Some(Value::Object(self.make_array(result_type, found)?)));
                }
                return match found.len() {
                    0 => Ok(Some(Value::Null)),
                    1 => Ok(found.pop()),
                    _ => Err(managed(
                        "System.Reflection.AmbiguousMatchException",
                        "constructor overload ambiguity",
                    )
                    .into()),
                };
            }
            let event = matches!(e.name.as_str(), "GetEvent" | "GetEvents");
            let many = matches!(e.name.as_str(), "GetProperties" | "GetEvents");
            let name = if event {
                "System.Reflection.EventInfo"
            } else {
                "System.Reflection.PropertyInfo"
            };
            let element = self.builtin_type(name);
            let result = if many {
                self.compound_type(element.clone(), CompoundTypeKind::Vector)?
            } else {
                element.clone()
            };
            let binding_flags = self.builtin_type("System.Reflection.BindingFlags");
            let (flags, filter) = if many && self.ca_match(e, args, true, &[], &result, 0) {
                (4 | 8 | 16, None)
            } else if many && self.ca_match(e, args, true, &[binding_flags.clone()], &result, 0) {
                (args[1].as_i32()? as u32, None)
            } else if !many && self.ca_match(e, args, true, &[string.clone()], &result, 0) {
                (4 | 8 | 16, Some(args[1].clone()))
            } else if !many
                && self.ca_match(e, args, true, &[string.clone(), binding_flags], &result, 0)
            {
                (args[2].as_i32()? as u32, Some(args[1].clone()))
            } else {
                return Err(unsupported(e));
            };
            let filter = filter
                .map(|v| {
                    if matches!(v, Value::Null) {
                        Err(null("name"))
                    } else {
                        self.string_value(&v).map(|s| String::from_utf16_lossy(&s))
                    }
                })
                .transpose()?;
            let entries = self.ca_type_members(&ty, event, flags)?;
            let mut found = Vec::new();
            for (owner, token) in entries {
                let candidate = if event {
                    self.assembly(owner.assembly)?.event(token)?.name.clone()
                } else {
                    self.gc_or_metadata_property(owner.assembly, token)?.name
                };
                if let Some(filter) = &filter {
                    if flags & 1 != 0 {
                        if !candidate.is_ascii() || !filter.is_ascii() {
                            return Err(Error::Unsupported(
                                "non-ASCII IgnoreCase property/event lookup".into(),
                            )
                            .into());
                        }
                        if !candidate.eq_ignore_ascii_case(filter) {
                            continue;
                        }
                    } else if &candidate != filter {
                        continue;
                    }
                }
                found.push(self.reflection_member_object_context(name, &owner, token, &ty)?);
            }
            if many {
                return Ok(Some(Value::Object(self.make_array(element, found)?)));
            }
            return match found.len() {
                0 => Ok(Some(Value::Null)),
                1 => Ok(found.pop()),
                _ => Err(managed(
                    "System.Reflection.AmbiguousMatchException",
                    "property/event overload ambiguity",
                )
                .into()),
            };
        }
        if e.name == "get_ManifestModule" {
            let module = self.builtin_type("System.Reflection.Module");
            if !self.ca_match(e, args, true, &[], &module, 0) {
                return Err(unsupported(e));
            }
            let assembly = self.reflected_resource_assembly(&args[0])?;
            return Ok(Some(self.ca_module_object(assembly)?));
        }
        if matches!(e.name.as_str(), "op_Equality" | "op_Inequality") && !e.signature.has_this {
            let member = self.builtin_type(declared);
            if !self.ca_match(e, args, false, &[member.clone(), member], &boolean, 0) {
                return Err(unsupported(e));
            }
            let equal = self.ca_member_identity_equal(&args[0], &args[1])?;
            return Ok(Some(Value::I32(i32::from(if e.name == "op_Inequality" {
                !equal
            } else {
                equal
            }))));
        }
        let target = self.ca_target(&args[0])?;
        if e.name == "get_Module" {
            let module = self.builtin_type("System.Reflection.Module");
            if !self.ca_match(e, args, true, &[], &module, 0) {
                return Err(unsupported(e));
            }
            return Ok(Some(self.ca_module_object(target.assembly)?));
        }
        if declared == "System.Reflection.Module" {
            if e.name == "get_ModuleVersionId" {
                let ty = self.builtin_type("System.Guid");
                if !self.ca_match(e, args, true, &[], &ty, 0) {
                    return Err(unsupported(e));
                }
                let bytes = self.assembly(target.assembly)?.module_version_id;
                return Ok(Some(crate::runtime::guid::value(ty, &bytes)));
            }
            if e.name == "get_Assembly" {
                let assembly = self.builtin_type("System.Reflection.Assembly");
                if !self.ca_match(e, args, true, &[], &assembly, 0) {
                    return Err(unsupported(e));
                }
                return Ok(Some(self.resource_assembly_object(target.assembly)?));
            }
            if matches!(e.name.as_str(), "get_Name" | "get_ScopeName")
                && self.ca_match(e, args, true, &[], &string, 0)
            {
                let name = self.assembly(target.assembly)?.module_name.clone();
                return Ok(Some(Value::Object(self.string(&name)?)));
            }
            return Err(unsupported(e));
        }
        if declared == "System.Reflection.ParameterInfo" {
            if e.name == "get_MetadataToken" && self.ca_match(e, args, true, &[], &int, 0) {
                return Ok(Some(self.ca_get(&args[0], META_TOKEN)?));
            }
            let result = match e.name.as_str() {
                "get_Name" => Some((PARAM_NAME, string.clone())),
                "get_Position" => Some((PARAM_POSITION, int.clone())),
                "get_Attributes" => Some((
                    PARAM_FLAGS,
                    self.builtin_type("System.Reflection.ParameterAttributes"),
                )),
                _ => None,
            };
            if let Some((token, ty)) = result {
                if !self.ca_match(e, args, true, &[], &ty, 0) {
                    return Err(unsupported(e));
                }
                return Ok(Some(self.ca_get(&args[0], token)?));
            }
            if e.name == "get_ParameterType" && self.ca_match(e, args, true, &[], &type_type, 0) {
                let Value::Token(RuntimeToken::Type(ty)) = self.ca_get(&args[0], PARAM_TYPE)?
                else {
                    return Err(invalid("parameter Type missing").into());
                };
                return Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(ty))?,
                )));
            }
            if matches!(
                e.name.as_str(),
                "get_IsIn" | "get_IsOut" | "get_IsOptional" | "get_IsRetval"
            ) && self.ca_match(e, args, true, &[], &boolean, 0)
            {
                let flags = self.ca_get(&args[0], PARAM_FLAGS)?.as_i32()?;
                let mask = match e.name.as_str() {
                    "get_IsIn" => 1,
                    "get_IsOut" => 2,
                    "get_IsRetval" => 8,
                    _ => 16,
                };
                return Ok(Some(Value::I32(i32::from(flags & mask != 0))));
            }
            if e.name == "get_Member" {
                let member = self.builtin_type("System.Reflection.MemberInfo");
                if !self.ca_match(e, args, true, &[], &member, 0) {
                    return Err(unsupported(e));
                }
                if let Ok(member) = self.ca_get(&args[0], PARAM_MEMBER) {
                    return Ok(Some(member));
                }
                let method = target
                    .method
                    .ok_or_else(|| invalid("parameter method missing"))?;
                return Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Method(method.into()))?,
                )));
            }
            return Err(unsupported(e));
        }
        let method = if let Some(method) = target.method.clone() {
            Some(method)
        } else if target.token >> 24 == 6 {
            // A normal ConstructorInfo may describe .cctor, an open generic
            // owner, or parameters forbidden in a custom-attribute blob. Its
            // MethodDef is reflection metadata, not an attribute constructor.
            Some(self.reflection_member_method(&args[0])?)
        } else if target.token >> 24 == 10 {
            match self.ca_constructor(target.assembly, target.token)?.target {
                CallTarget::Managed(method) => Some(method),
                CallTarget::External(_) => None,
            }
        } else {
            None
        };
        if matches!(
            e.name.as_str(),
            "GetParameters" | "get_ReturnParameter" | "get_ReturnTypeCustomAttributes"
        ) {
            let returns = e.name != "GetParameters";
            if returns && declared != "System.Reflection.MethodInfo" {
                return Err(unsupported(e));
            }
            let parameter = self.builtin_type("System.Reflection.ParameterInfo");
            let expected = if e.name == "get_ReturnTypeCustomAttributes" {
                self.builtin_type("System.Reflection.ICustomAttributeProvider")
            } else if returns {
                parameter
            } else {
                self.compound_type(parameter, CompoundTypeKind::Vector)?
            };
            if !self.ca_match(e, args, true, &[], &expected, 0) {
                return Err(unsupported(e));
            }
            let method = method.ok_or_else(|| unsupported(e))?;
            return Ok(Some(self.ca_parameter_objects(&method, returns)?));
        }
        if e.name == "get_Name" && self.ca_match(e, args, true, &[], &string, 0) {
            let name = self.ca_member_name(&args[0])?;
            return Ok(Some(Value::Object(self.string(&name)?)));
        }
        if e.name == "get_DeclaringType" && self.ca_match(e, args, true, &[], &type_type, 0) {
            return Ok(Some(match target.owner.clone() {
                Some(ty) => Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?),
                None => Value::Null,
            }));
        }
        if e.name == "get_ReflectedType" && self.ca_match(e, args, true, &[], &type_type, 0) {
            let reflected = match self.ca_get(&args[0], REFLECTED_TYPE) {
                Ok(Value::Token(RuntimeToken::Type(ty))) => Some(Arc::unwrap_or_clone(ty)),
                _ => target.owner.clone(),
            };
            return Ok(Some(match reflected {
                Some(ty) => Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?),
                None => Value::Null,
            }));
        }
        if e.name == "get_MetadataToken" && self.ca_match(e, args, true, &[], &int, 0) {
            if target.token == 0 || target.token >> 24 == 10 {
                return Err(unsupported(e));
            }
            let token = if target.assembly == usize::MAX && target.token >> 24 == 6 {
                let method = self.reflection_member_method(&args[0])?;
                self.intrinsic_member_metadata_token(&method).unwrap_or(target.token)
            } else if target.assembly == usize::MAX && target.token >> 24 == 23 {
                self.gc_reflection_property_token(target.token)
                    .or_else(||self.bcl_reflection_property_token(target.token)).unwrap_or(target.token)
            } else { target.token };
            return Ok(Some(Value::I32(token as i32)));
        }
        if e.name == "get_MemberType" {
            let ty = self.builtin_type("System.Reflection.MemberTypes");
            if !self.ca_match(e, args, true, &[], &ty, 0) {
                return Err(unsupported(e));
            }
            let kind = match target.token >> 24 {
                23 => 16,
                20 => 2,
                6 | 10 => 1,
                _ => return Err(unsupported(e)),
            };
            return Ok(Some(Value::I32(kind)));
        }
        if target.token >> 24 == 23
            || target.token == 0 && declared == "System.Reflection.PropertyInfo"
        {
            if e.name == "get_PropertyType" && self.ca_match(e, args, true, &[], &type_type, 0) {
                let ty = self.ca_member_value_type(&args[0])?;
                return Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(ty.into()))?,
                )));
            }
            if target.token == 0 {
                return Err(unsupported(e));
            }
            let property = self.gc_or_metadata_property(target.assembly, target.token)?;
            if e.name == "get_Attributes" {
                let attributes = self.builtin_type("System.Reflection.PropertyAttributes");
                if !self.ca_match(e, args, true, &[], &attributes, 0) {
                    return Err(unsupported(e));
                }
                return Ok(Some(Value::I32(property.flags as i32)));
            }
            if e.name == "get_IsSpecialName" && self.ca_match(e, args, true, &[], &boolean, 0) {
                return Ok(Some(Value::I32(i32::from(property.flags & 0x200 != 0))));
            }
            if e.name == "GetAccessors" {
                let element = self.builtin_type("System.Reflection.MethodInfo");
                let array = self.compound_type(element.clone(), CompoundTypeKind::Vector)?;
                let nonpublic = if self.ca_match(e, args, true, &[], &array, 0) {
                    false
                } else if self.ca_match(e, args, true, &[boolean.clone()], &array, 0) {
                    args[1].as_i32()? != 0
                } else {
                    return Err(unsupported(e));
                };
                let owner = target
                    .owner
                    .clone()
                    .ok_or_else(|| invalid("property owner missing"))?;
                let mut values = Vec::new();
                for token in property
                    .getter
                    .into_iter()
                    .chain(property.setter)
                    .chain(property.others.iter().copied())
                {
                    if !nonpublic && self.reflection_method_definition(&MethodHandle::new(owner.assembly, token))?.flags & 7 != 6 {
                        continue;
                    }
                    let method = MethodHandle {
                        assembly: owner.assembly,
                        token,
                        type_args: (owner.generic_args.clone()).into(),
                        method_args: (Vec::new()).into(),
                    };
                    let value =
                        Value::Object(self.reflection_object(RuntimeToken::Method(method.into()))?);
                    self.transient_roots.push(value.clone());
                    values.push(value);
                }
                return Ok(Some(Value::Object(self.make_array(element, values)?)));
            }
            if e.name == "GetIndexParameters" {
                let element = self.builtin_type("System.Reflection.ParameterInfo");
                let array = self.compound_type(element.clone(), CompoundTypeKind::Vector)?;
                if !self.ca_match(e, args, true, &[], &array, 0) {
                    return Err(unsupported(e));
                }
                if let Ok(cached) = self.ca_get(&args[0], PROPERTY_PARAMETERS) {
                    let values = self.array_elements(&cached)?;
                    return Ok(Some(Value::Object(self.make_array(element, values)?)));
                }
                let mut values = Vec::new();
                if let Some(token) = property.getter.or(property.setter) {
                    let owner = target
                        .owner
                        .clone()
                        .ok_or_else(|| invalid("property owner missing"))?;
                    let method = MethodHandle {
                        assembly: owner.assembly,
                        token,
                        type_args: (owner.generic_args).into(),
                        method_args: (Vec::new()).into(),
                    };
                    let parameters = self.ca_parameter_objects(&method, false)?;
                    self.transient_roots.push(parameters.clone());
                    let originals = self.array_elements(&parameters)?;
                    for original in originals.into_iter().take(property.signature.params.len()) {
                        let storage = self.heap.get(original.as_object()?)?.clone();
                        let value = Value::Object(self.heap.allocate(storage)?);
                        self.transient_roots.push(value.clone());
                        self.ca_put(&value, PARAM_MEMBER, args[0].clone())?;
                        values.push(value);
                    }
                }
                let cached = Value::Object(self.make_array(element.clone(), values.clone())?);
                self.ca_put(&args[0], PROPERTY_PARAMETERS, cached)?;
                return Ok(Some(Value::Object(self.make_array(element, values)?)));
            }
            if matches!(e.name.as_str(), "get_CanRead" | "get_CanWrite")
                && self.ca_match(e, args, true, &[], &boolean, 0)
            {
                return Ok(Some(Value::I32(i32::from(if e.name == "get_CanRead" {
                    property.getter.is_some()
                } else {
                    property.setter.is_some()
                }))));
            }
            let accessor = match e.name.as_str() {
                "get_GetMethod" | "GetGetMethod" | "GetValue" => property.getter,
                "get_SetMethod" | "GetSetMethod" | "SetValue" => property.setter,
                _ => None,
            };
            if matches!(
                e.name.as_str(),
                "get_GetMethod" | "get_SetMethod" | "GetGetMethod" | "GetSetMethod"
            ) {
                let result = self.builtin_type("System.Reflection.MethodInfo");
                let nonpublic = if self.ca_match(e, args, true, &[], &result, 0) {
                    e.name.starts_with("get_")
                } else if self.ca_match(e, args, true, &[boolean], &result, 0) {
                    args[1].as_i32()? != 0
                } else {
                    return Err(unsupported(e));
                };
                let Some(token) = accessor else {
                    return Ok(Some(Value::Null));
                };
                if !nonpublic && self.reflection_method_definition(&MethodHandle::new(target.assembly, token))?.flags & 7 != 6 {
                    return Ok(Some(Value::Null));
                }
                let owner = target.owner.unwrap();
                let method = MethodHandle {
                    assembly: owner.assembly,
                    token,
                    type_args: (owner.generic_args).into(),
                    method_args: (vec![]).into(),
                };
                return Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Method(method.into()))?,
                )));
            }
            if matches!(e.name.as_str(), "GetValue" | "SetValue") {
                let set = e.name == "SetValue";
                let objects = self.compound_type(object.clone(), CompoundTypeKind::Vector)?;
                let mut parameters = vec![object.clone()];
                if set {
                    parameters.push(object.clone());
                }
                let result = if set { void.clone() } else { object.clone() };
                let mut flags = 0;
                let mut binder = Value::Null;
                let mut culture = Value::Null;
                let index_value = if self.ca_match(e, args, true, &parameters, &result, 0) {
                    Value::Null
                } else {
                    let mut indexed = parameters.clone();
                    indexed.push(objects.clone());
                    if self.ca_match(e, args, true, &indexed, &result, 0) {
                        args.last().unwrap().clone()
                    } else {
                        parameters.extend([
                            self.builtin_type("System.Reflection.BindingFlags"),
                            self.builtin_type("System.Reflection.Binder"),
                            objects,
                            self.builtin_type("System.Globalization.CultureInfo"),
                        ]);
                        if !self.ca_match(e, args, true, &parameters, &result, 0) {
                            return Err(unsupported(e));
                        }
                        let offset = if set { 3 } else { 2 };
                        flags = args[offset].as_i32()?;
                        binder = args[offset + 1].clone();
                        culture = args[offset + 3].clone();
                        args[offset + 2].clone()
                    }
                };
                let index_args = if matches!(index_value, Value::Null) {
                    Vec::new()
                } else {
                    self.array_elements(&index_value)?
                };
                let token = accessor.ok_or_else(|| argument("property accessor is absent"))?;
                let owner = target.owner.unwrap();
                let method = MethodHandle {
                    assembly: owner.assembly,
                    token,
                    type_args: (owner.generic_args).into(),
                    method_args: (vec![]).into(),
                };
                let mut values = index_args;
                if set {
                    values.push(args[2].clone());
                }
                let parameter_array = if set || matches!(index_value, Value::Null) {
                    None
                } else {
                    Some(index_value.as_object()?)
                };
                let result = self.reflection_invoke_with_options(
                    &method,
                    &args[1],
                    &values,
                    parameter_array,
                    flags,
                    &binder,
                    &culture,
                )?;
                return Ok(if set { None } else { Some(result) });
            }
            return Err(unsupported(e));
        }
        if target.token >> 24 == 20 {
            let event = self.assembly(target.assembly)?.event(target.token)?.clone();
            if e.name == "get_Attributes" {
                let attributes = self.builtin_type("System.Reflection.EventAttributes");
                if !self.ca_match(e, args, true, &[], &attributes, 0) {
                    return Err(unsupported(e));
                }
                return Ok(Some(Value::I32(event.flags as i32)));
            }
            if e.name == "get_IsSpecialName" && self.ca_match(e, args, true, &[], &boolean, 0) {
                return Ok(Some(Value::I32(i32::from(event.flags & 0x200 != 0))));
            }
            if e.name == "GetOtherMethods" {
                let element = self.builtin_type("System.Reflection.MethodInfo");
                let array = self.compound_type(element.clone(), CompoundTypeKind::Vector)?;
                let nonpublic = if self.ca_match(e, args, true, &[], &array, 0) {
                    false
                } else if self.ca_match(e, args, true, &[boolean.clone()], &array, 0) {
                    args[1].as_i32()? != 0
                } else {
                    return Err(unsupported(e));
                };
                let owner = target
                    .owner
                    .clone()
                    .ok_or_else(|| invalid("event owner missing"))?;
                let mut values = Vec::new();
                for token in event.others {
                    if !nonpublic && self.assembly(owner.assembly)?.method(token)?.flags & 7 != 6 {
                        continue;
                    }
                    let method = MethodHandle {
                        assembly: owner.assembly,
                        token,
                        type_args: (owner.generic_args.clone()).into(),
                        method_args: (Vec::new()).into(),
                    };
                    let value =
                        Value::Object(self.reflection_object(RuntimeToken::Method(method.into()))?);
                    self.transient_roots.push(value.clone());
                    values.push(value);
                }
                return Ok(Some(Value::Object(self.make_array(element, values)?)));
            }
            if e.name == "get_EventHandlerType" && self.ca_match(e, args, true, &[], &type_type, 0)
            {
                let owner = target.owner.unwrap();
                let context = self.reflection_type_context(&owner)?;
                let ty = self.resolve_type(owner.assembly, event.event_type, &context, &[])?;
                return Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(ty.into()))?,
                )));
            }
            let accessor = match e.name.as_str() {
                "get_AddMethod" | "GetAddMethod" => event.add,
                "get_RemoveMethod" | "GetRemoveMethod" => event.remove,
                "get_RaiseMethod" | "GetRaiseMethod" => event.raise,
                _ => None,
            };
            if matches!(
                e.name.as_str(),
                "get_AddMethod"
                    | "GetAddMethod"
                    | "get_RemoveMethod"
                    | "GetRemoveMethod"
                    | "get_RaiseMethod"
                    | "GetRaiseMethod"
            ) {
                let result = self.builtin_type("System.Reflection.MethodInfo");
                let nonpublic = if self.ca_match(e, args, true, &[], &result, 0) {
                    e.name.starts_with("get_")
                } else if self.ca_match(e, args, true, &[boolean], &result, 0) {
                    args[1].as_i32()? != 0
                } else {
                    return Err(unsupported(e));
                };
                let Some(token) = accessor else {
                    return Ok(Some(Value::Null));
                };
                if !nonpublic && self.assembly(target.assembly)?.method(token)?.flags & 7 != 6 {
                    return Ok(Some(Value::Null));
                }
                let owner = target.owner.unwrap();
                let method = MethodHandle {
                    assembly: owner.assembly,
                    token,
                    type_args: (owner.generic_args).into(),
                    method_args: (vec![]).into(),
                };
                return Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Method(method.into()))?,
                )));
            }
            return Err(unsupported(e));
        }
        if let Some(method) = method {
            let definition = self.reflection_method_definition(&method)?;
            if matches!(e.name.as_str(), "get_Attributes" | "GetMethodImplementationFlags") {
                let attributes = self.builtin_type(if e.name == "get_Attributes" {
                    "System.Reflection.MethodAttributes"
                } else { "System.Reflection.MethodImplAttributes" });
                if !self.ca_match(e, args, true, &[], &attributes, 0) { return Err(unsupported(e)); }
                return Ok(Some(Value::I32(if e.name == "get_Attributes" { definition.flags as i32 } else { definition.impl_flags as i32 })));
            }
            if matches!(
                e.name.as_str(),
                "get_IsStatic" | "get_IsPublic" | "get_IsPrivate"
            ) && self.ca_match(e, args, true, &[], &boolean, 0)
            {
                let value = match e.name.as_str() {
                    "get_IsStatic" => !definition.signature.has_this,
                    "get_IsPublic" => definition.flags & 7 == 6,
                    _ => definition.flags & 7 == 1,
                };
                return Ok(Some(Value::I32(i32::from(value))));
            }
            if e.name == "Invoke" {
                let parameters = self.compound_type(object.clone(), CompoundTypeKind::Vector)?;
                if !self.ca_match(e, args, true, &[parameters], &object, 0) {
                    return Err(unsupported(e));
                }
                let values = if matches!(args[1], Value::Null) {
                    vec![]
                } else {
                    self.array_elements(&args[1])?
                };
                let owner = target.owner.unwrap();
                let instance = Value::Object(self.new_object(&owner)?);
                self.transient_roots.push(instance.clone());
                self.reflection_invoke(&method, &instance, &values, args[1].object_ref())?;
                return Ok(Some(instance));
            }
        }
        Err(unsupported(e))
    }
}
