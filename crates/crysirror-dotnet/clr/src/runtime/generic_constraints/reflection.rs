//! Reflection construction shares the loader's constraint validator.
use super::*;

impl Runtime {
    pub(crate) fn generic_reflection_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        key: &MethodKey,
    ) -> Option<VmResult<Option<Value>>> {
        if !matches!(
            key.type_name.as_str(),
            "System.Type"
                | "System.Reflection.TypeInfo"
                | "System.Reflection.MemberInfo"
                | "System.Reflection.MethodInfo"
                | "System.Reflection.MethodBase"
        ) || !e.signature.has_this
        {
            return None;
        }
        let target = match args
            .first()
            .and_then(|value| value.object_ref())
            .and_then(|object| self.heap.get(object).ok())
        {
            Some(ObjectData::Reflection { target, .. }) => target.clone(),
            _ => return None,
        };
        let parameter = match &target {
            RuntimeToken::Type(ty) => match self.generic_parameter_info(ty) {
                Ok(value) => value,
                Err(error) => return Some(Err(error.into())),
            },
            _ => None,
        };
        let name = e.name.as_str();
        let recognized = match &target {
            RuntimeToken::Type(_) => {
                matches!(
                    name,
                    "MakeGenericType"
                        | "GetGenericArguments"
                        | "get_IsGenericParameter"
                        | "get_IsGenericTypeParameter"
                        | "get_IsGenericMethodParameter"
                        | "get_GenericParameterPosition"
                        | "get_GenericParameterAttributes"
                        | "GetGenericParameterConstraints"
                        | "get_DeclaringMethod"
                        | "get_ContainsGenericParameters"
                        | "get_IsConstructedGenericType"
                        | "get_IsByRefLike"
                        | "MakePointerType"
                        | "MakeArrayType"
                        | "ToString"
                ) || parameter.is_some()
                    && matches!(
                        name,
                        "get_Name"
                            | "get_FullName"
                            | "get_Namespace"
                            | "get_BaseType"
                            | "get_IsValueType"
                            | "get_IsGenericType"
                            | "get_IsGenericTypeDefinition"
                            | "get_DeclaringType"
                    )
                    || matches!(name, "get_FullName" | "get_AssemblyQualifiedName")
            }
            RuntimeToken::Method(_) => matches!(
                name,
                "MakeGenericMethod"
                    | "GetGenericArguments"
                    | "GetGenericMethodDefinition"
                    | "get_ContainsGenericParameters"
            ),
            _ => false,
        };
        if !recognized {
            return None;
        }
        Some((|| {
            let owner_matches = match &target {
                RuntimeToken::Type(_) => {
                    matches!(
                        key.type_name.as_str(),
                        "System.Type" | "System.Reflection.TypeInfo"
                    ) || key.type_name == "System.Reflection.MemberInfo"
                        && matches!(name, "get_Name" | "get_DeclaringType" | "ToString")
                }
                RuntimeToken::Method(_) => {
                    key.type_name == "System.Reflection.MethodInfo"
                        || key.type_name == "System.Reflection.MethodBase"
                            && matches!(
                                name,
                                "GetGenericArguments" | "get_ContainsGenericParameters"
                            )
                }
                _ => false,
            };
            if !owner_matches
                || !e.owner.generic_args.is_empty()
                || !self.linq_signature_type_kind(e, &e.signature.return_type, 0)
                || !e
                    .signature
                    .params
                    .iter()
                    .all(|sig| self.linq_signature_type_kind(e, sig, 0))
            {
                return Err(managed(
                    "System.MissingMethodException",
                    "generic reflection owner or type marker does not match the declared member",
                )
                .into());
            }
            let expected_parameters: &[&str] = match name {
                "MakeGenericType" | "MakeGenericMethod" => &["System.Type[]"],
                "MakeArrayType" if key.parameter_types == ["System.Int32"] => &["System.Int32"],
                _ => &[],
            };
            let return_name = match name {
                "GetGenericArguments" | "GetGenericParameterConstraints" => "System.Type[]",
                "MakeGenericType" | "MakePointerType" | "MakeArrayType" | "get_BaseType"
                | "get_DeclaringType" => "System.Type",
                "MakeGenericMethod" | "GetGenericMethodDefinition" => {
                    "System.Reflection.MethodInfo"
                }
                "get_DeclaringMethod" => "System.Reflection.MethodBase",
                "get_Name"
                | "get_FullName"
                | "get_AssemblyQualifiedName"
                | "get_Namespace"
                | "ToString" => "System.String",
                "get_GenericParameterPosition" => "System.Int32",
                "get_GenericParameterAttributes" => "System.Reflection.GenericParameterAttributes",
                _ => "System.Boolean",
            };
            let returned = self.resolve_sig(
                e.assembly,
                &e.signature.return_type,
                &e.owner.generic_args,
                &e.method_args,
            )?;
            if args.len() != expected_parameters.len() + 1
                || key
                    .parameter_types
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    != expected_parameters
                || self.type_name(&returned)? != return_name
                || e.signature.generic_arity != 0
                || !e.method_args.is_empty()
                || e.signature.explicit_this
                || e.signature.calling_convention != 0
                || e.signature.sentinel.is_some()
            {
                return Err(managed(
                    "System.MissingMethodException",
                    "generic reflection signature does not match the declared member",
                )
                .into());
            }
            match target {
                RuntimeToken::Type(ty) => self.generic_type_reflection(&ty, parameter, name, args),
                RuntimeToken::Method(method) => self.generic_method_reflection(&method, name, args),
                _ => unreachable!(),
            }
        })())
    }

    fn reflected_type_array(&mut self, types: Vec<TypeHandle>) -> VmResult<Option<Value>> {
        let mark = self.transient_roots.len();
        let result = (|| {
            let mut values = Vec::with_capacity(types.len());
            for ty in types {
                let value = Value::Object(self.reflection_object(RuntimeToken::Type(ty.into()))?);
                self.transient_roots.push(value.clone());
                values.push(value);
            }
            let element = self.builtin_type("System.Type");
            Ok(Some(Value::Object(self.make_array(element, values)?)))
        })();
        self.transient_roots.truncate(mark);
        result
    }

    pub(crate) fn reflection_instantiation_error(
        &mut self,
        name: &str,
        message: &str,
        parameter: Option<&str>,
    ) -> Trap {
        let result = (|| -> Result<ObjectRef> {
            let ty = self.builtin_type(name);
            let message = self.string(message)?;
            let _root = self.root(message)?;
            let parameter = match parameter {
                Some(text) => Value::Object(self.string(text)?),
                None => Value::Null,
            };
            self.heap.allocate(ObjectData::Instance {
                ty: ty.clone(),
                fields: crate::value::FieldMap::from_iter([
                    (
                        FieldHandle::new(usize::MAX, 0xff00_0021, ty.clone()),
                        Value::Object(message),
                    ),
                    (FieldHandle::new(usize::MAX, 0xff00_0024, ty), parameter),
                ]),
            })
        })();
        match result {
            Ok(object) => Trap::Exception(object),
            Err(error) => error.into(),
        }
    }

    fn reflection_instantiation_arguments(
        &mut self,
        value: &Value,
        parameter: &str,
    ) -> VmResult<Vec<TypeHandle>> {
        if matches!(value, Value::Null) {
            return Err(self.reflection_instantiation_error(
                "System.ArgumentNullException",
                "generic type argument array is null",
                Some(parameter),
            ));
        }
        self.array_elements(value)?
            .iter()
            .map(|value| {
                if matches!(value, Value::Null) {
                    Err(self.reflection_instantiation_error(
                        "System.ArgumentNullException",
                        "generic type argument is null",
                        None,
                    ))
                } else {
                    self.reflected_type(value).map_err(Into::into)
                }
            })
            .collect()
    }

    fn reflection_constraint_error(&mut self, error: Error) -> Trap {
        match error {
            Error::TypeLoad(message) => {
                self.reflection_instantiation_error("System.ArgumentException", &message, None)
            }
            other => other.into(),
        }
    }

    fn generic_type_reflection(
        &mut self,
        ty: &TypeHandle,
        parameter: Option<GenericParameterInfo>,
        name: &str,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let boolean = |value| Ok(Some(Value::I32(i32::from(value))));
        match name {
            "get_IsGenericParameter" => boolean(parameter.is_some()),
            "get_IsGenericTypeParameter" => boolean(
                parameter
                    .as_ref()
                    .is_some_and(|p| p.declaring_method.is_none()),
            ),
            "get_IsGenericMethodParameter" => boolean(
                parameter
                    .as_ref()
                    .is_some_and(|p| p.declaring_method.is_some()),
            ),
            "get_IsGenericType" | "get_IsGenericTypeDefinition" if parameter.is_some() => {
                boolean(false)
            }
            "get_IsConstructedGenericType" => {
                boolean(parameter.is_none() && !ty.generic_args.is_empty())
            }
            "get_ContainsGenericParameters" => {
                boolean(self.reflection_contains_generic_parameters(ty)?)
            }
            "get_IsByRefLike" => {
                boolean(parameter.is_none() && self.generic_type_is_byref_like(ty)?)
            }
            "get_GenericParameterPosition"
            | "get_GenericParameterAttributes"
            | "get_DeclaringMethod"
            | "GetGenericParameterConstraints" => {
                let Some(info) = parameter else {
                    return Err(managed(
                        "System.InvalidOperationException",
                        "type is not a generic parameter",
                    )
                    .into());
                };
                match name {
                    "get_GenericParameterPosition" => Ok(Some(Value::I32(info.position as i32))),
                    "get_GenericParameterAttributes" => Ok(Some(Value::I32(info.flags as i32))),
                    "get_DeclaringMethod" => Ok(Some(match info.declaring_method {
                        Some(method) => {
                            Value::Object(self.reflection_object(RuntimeToken::Method(method.into()))?)
                        }
                        None => Value::Null,
                    })),
                    _ => {
                        let constraints = self.generic_parameter_constraints(ty)?;
                        self.reflected_type_array(constraints)
                    }
                }
            }
            "get_DeclaringType" if parameter.is_some() => Ok(Some(Value::Object(
                self.reflection_object(RuntimeToken::Type((parameter.unwrap().declaring_type).into()))?,
            ))),
            "get_Name" if parameter.is_some() => {
                Ok(Some(Value::Object(self.string(&parameter.unwrap().name)?)))
            }
            "get_FullName" | "get_AssemblyQualifiedName" => {
                let mut full = self.reflection_full_type_name(ty, 0)?;
                if name == "get_AssemblyQualifiedName" {
                    if let Some(text) = &mut full {
                        text.push_str(", ");
                        text.push_str(&self.reflection_type_assembly_name(ty, 0)?);
                    }
                }
                Ok(Some(match full {
                    Some(text) => Value::Object(self.string(&text)?),
                    None => Value::Null,
                }))
            }
            "get_Namespace" if parameter.is_some() => {
                let name = self.base_type_name(&parameter.unwrap().declaring_type)?;
                Ok(Some(match name.rsplit_once('.') {
                    Some((namespace, _)) if !namespace.is_empty() => {
                        Value::Object(self.string(namespace)?)
                    }
                    _ => Value::Null,
                }))
            }
            "get_IsValueType" if parameter.is_some() => boolean(self.is_value_type(ty)?),
            "get_BaseType" if parameter.is_some() => {
                let info = parameter.unwrap();
                let mut base = if info.flags & 8 != 0 {
                    self.builtin_type("System.ValueType")
                } else {
                    TypeHandle::builtin(28)
                };
                for constraint in self.generic_parameter_constraints(ty)? {
                    if self.is_generic_parameter(&constraint)
                        && !self.generic_parameter_is_reference(&constraint)?
                    {
                        continue;
                    }
                    if !self.generic_type_is_interface(&constraint)? {
                        base = constraint;
                        break;
                    }
                }
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(base.into()))?,
                )))
            }
            "GetGenericArguments" => {
                let types = self.reflection_type_context(ty)?;
                self.reflected_type_array(types)
            }
            "MakeGenericType" => {
                if parameter.is_some()
                    || !ty.generic_args.is_empty()
                    || self.reflection_generic_arity(ty)? == 0
                {
                    return Err(managed(
                        "System.InvalidOperationException",
                        "type must be a generic type definition",
                    )
                    .into());
                }
                let mut constructed = ty.clone();
                constructed.generic_args =
                    (self.reflection_instantiation_arguments(&args[1], "instantiation")?).into();
                if constructed.generic_args.len() != self.reflection_generic_arity(ty)? {
                    return Err(self.reflection_instantiation_error(
                        "System.ArgumentException",
                        "generic type argument count mismatch",
                        Some("instantiation"),
                    ));
                }
                self.validate_constructed_type(&constructed)
                    .map_err(|error| self.reflection_constraint_error(error))?;
                if constructed.generic_args == self.reflection_type_context(ty)? {
                    constructed.generic_args.clear();
                }
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(constructed.into()))?,
                )))
            }
            "MakePointerType" => {
                if matches!(
                    self.compound_elements.get(ty),
                    Some((_, CompoundTypeKind::ByRef))
                ) {
                    return Err(managed(
                        "System.TypeLoadException",
                        "cannot construct a pointer to a managed byref",
                    )
                    .into());
                }
                let result = self.compound_type(ty.clone(), CompoundTypeKind::Pointer)?;
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(result.into()))?,
                )))
            }
            "MakeArrayType" => {
                if matches!(
                    self.compound_elements.get(ty),
                    Some((_, CompoundTypeKind::ByRef))
                ) {
                    return Err(managed(
                        "System.TypeLoadException",
                        "cannot construct an array of managed byrefs",
                    )
                    .into());
                }
                let kind = if args.len() == 1 {
                    CompoundTypeKind::Vector
                } else {
                    let rank = args[1].as_i32()?;
                    if rank <= 0 {
                        return Err(managed(
                            "System.IndexOutOfRangeException",
                            "array rank must be positive",
                        )
                        .into());
                    }
                    if rank > 32 {
                        return Err(
                            managed("System.TypeLoadException", "array rank exceeds 32").into()
                        );
                    }
                    CompoundTypeKind::Array(rank as usize)
                };
                let result = self.compound_type(ty.clone(), kind)?;
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(result.into()))?,
                )))
            }
            "ToString" => {
                let text = self.reflection_display_type_name(ty, 0)?;
                Ok(Some(Value::Object(self.string(&text)?)))
            }
            _ => Err(Error::Unsupported(format!("generic type reflection {name}")).into()),
        }
    }

    fn generic_method_reflection(
        &mut self,
        method: &MethodHandle,
        name: &str,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let definition = self.reflection_method_definition(method)?;
        match name {
            "GetGenericArguments" => {
                let (_, types) = self.reflection_method_context(method)?;
                self.reflected_type_array(types)
            }
            "get_ContainsGenericParameters" => {
                let owner = self.reflection_method_owner(method, &definition);
                let contains = self.reflection_contains_generic_parameters(&owner)?
                    || definition.signature.generic_arity > 0 && method.method_args.is_empty()
                    || method
                        .method_args
                        .iter()
                        .map(|ty| self.reflection_contains_generic_parameters(ty))
                        .collect::<Result<Vec<_>>>()?
                        .into_iter()
                        .any(|v| v);
                Ok(Some(Value::I32(i32::from(contains))))
            }
            "GetGenericMethodDefinition" => {
                if definition.signature.generic_arity == 0 {
                    return Err(managed(
                        "System.InvalidOperationException",
                        "method is not generic",
                    )
                    .into());
                }
                let mut definition = method.clone();
                definition.method_args.clear();
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Method(definition.into()))?,
                )))
            }
            "MakeGenericMethod" => {
                if definition.signature.generic_arity == 0 || !method.method_args.is_empty() {
                    return Err(managed(
                        "System.InvalidOperationException",
                        "method must be a generic method definition",
                    )
                    .into());
                }
                let mut constructed = method.clone();
                constructed.method_args =
                    (self.reflection_instantiation_arguments(&args[1], "methodInstantiation")?).into();
                if constructed.method_args.len() != definition.signature.generic_arity as usize {
                    return Err(self.reflection_instantiation_error(
                        "System.ArgumentException",
                        "generic method argument count mismatch",
                        None,
                    ));
                }
                self.validate_method_constraints(&constructed)
                    .map_err(|error| self.reflection_constraint_error(error))?;
                if constructed.method_args == self.reflection_method_context(method)?.1 {
                    constructed.method_args.clear();
                }
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Method(constructed.into()))?,
                )))
            }
            _ => Err(Error::Unsupported(format!("generic method reflection {name}")).into()),
        }
    }

    pub(crate) fn reflection_type_assembly_name(
        &self,
        ty: &TypeHandle,
        depth: usize,
    ) -> Result<String> {
        if depth > 128 {
            return Err(constraint_error("reflection type nesting exceeds 128"));
        }
        if let Some((element, _)) = self.compound_elements.get(ty) {
            return self.reflection_type_assembly_name(element, depth + 1);
        }
        if !ty.is_builtin() {
            let assembly = self.assembly(ty.assembly)?;
            let mut identity = assembly.identity()?;
            identity.name = assembly.name.clone();
            identity.culture = assembly.culture.clone();
            return Ok(identity.to_string());
        }
        let name = self.base_type_name(ty)?;
        self.intrinsic_type_assembly_name(&name)
            .map(str::to_owned)
            .ok_or_else(|| Error::Unsupported(format!("intrinsic assembly identity for {name}")))
    }

    pub(crate) fn reflection_full_type_name(
        &mut self,
        ty: &TypeHandle,
        depth: usize,
    ) -> Result<Option<String>> {
        if depth > 128 {
            return Err(constraint_error("reflection type nesting exceeds 128"));
        }
        if self.is_generic_parameter(ty) {
            return Ok(None);
        }
        if let Some((element, kind)) = self.compound_elements.get(ty).cloned() {
            return Ok(self
                .reflection_full_type_name(&element, depth + 1)?
                .map(|name| name + &compound_suffix(kind)));
        }
        let mut name = self.base_type_name(ty)?.to_string();
        if !ty.generic_args.is_empty() {
            if self.reflection_contains_generic_parameters(ty)? {
                return Ok(None);
            }
            let mut arguments = Vec::with_capacity(ty.generic_args.len());
            for argument in &ty.generic_args {
                let Some(full) = self.reflection_full_type_name(argument, depth + 1)? else {
                    return Ok(None);
                };
                arguments.push(format!(
                    "[{full}, {}]",
                    self.reflection_type_assembly_name(argument, depth + 1)?
                ));
            }
            name.push('[');
            name.push_str(&arguments.join(","));
            name.push(']');
        }
        Ok(Some((name).into()))
    }

    pub(crate) fn reflection_display_type_name(
        &mut self,
        ty: &TypeHandle,
        depth: usize,
    ) -> Result<String> {
        if depth > 128 {
            return Err(constraint_error("reflection type nesting exceeds 128"));
        }
        if let Some((element, kind)) = self.compound_elements.get(ty).cloned() {
            return Ok(
                self.reflection_display_type_name(&element, depth + 1)? + &compound_suffix(kind)
            );
        }
        let mut name = self.base_type_name(ty)?.to_string();
        if self.is_generic_parameter(ty) {
            return Ok((name).into());
        }
        let arguments = self.reflection_type_context(ty)?;
        if !arguments.is_empty() {
            let mut rendered = Vec::with_capacity(arguments.len());
            for argument in &arguments {
                rendered.push(self.reflection_display_type_name(argument, depth + 1)?);
            }
            name.push('[');
            name.push_str(&rendered.join(","));
            name.push(']');
        }
        Ok((name).into())
    }
}

fn compound_suffix(kind: CompoundTypeKind) -> String {
    match kind {
        CompoundTypeKind::Vector => "[]".into(),
        CompoundTypeKind::Array(1) => "[*]".into(),
        CompoundTypeKind::Array(rank) => format!("[{}]", ",".repeat(rank.saturating_sub(1))),
        CompoundTypeKind::Pointer => "*".into(),
        CompoundTypeKind::ByRef => "&".into(),
    }
}
