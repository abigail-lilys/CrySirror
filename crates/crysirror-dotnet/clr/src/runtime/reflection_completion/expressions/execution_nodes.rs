use super::*;

impl Runtime {
    pub(super) fn expr_method_shape(
        &mut self,
        value: &Value,
        parameter: &str,
        constructor: bool,
    ) -> VmResult<(MethodHandle, TypeHandle, Vec<TypeHandle>, TypeHandle, bool)> {
        if matches!(value, Value::Null) {
            return Err(self.expr_null(parameter));
        }
        let method = self.reflection_member_method(value)?;
        let definition = self.reflection_method_definition(&method)?;
        let owner = self.reflection_method_owner(&method, &definition);
        if constructor != (definition.name == ".ctor")
            || definition.name == ".cctor"
            || definition.signature.generic_arity as usize != method.method_args.len()
            || self.reflection_contains_generic_parameters(&owner)?
            || method.method_args.iter().any(|t| {
                self.reflection_contains_generic_parameters(t)
                    .unwrap_or(true)
            })
        {
            return Err(self.expr_error(
                "System.ArgumentException",
                "method must be closed and have the required kind",
                Some(parameter),
            ));
        }
        if definition.signature.calling_convention != 0 || definition.signature.sentinel.is_some() {
            return Err(Error::Unsupported("expression call to varargs method".into()).into());
        }
        let parameters = definition
            .signature
            .params
            .iter()
            .map(|s| self.resolve_sig(method.assembly, s, &method.type_args, &method.method_args))
            .collect::<Result<Vec<_>>>()?;
        let returned = self.resolve_sig(
            method.assembly,
            &definition.signature.return_type,
            &method.type_args,
            &method.method_args,
        )?;
        Ok((
            method,
            owner,
            parameters,
            returned,
            definition.signature.has_this,
        ))
    }

    pub(super) fn expr_check_arguments(
        &mut self,
        nodes: &[Value],
        parameters: &[TypeHandle],
        parameter: &str,
    ) -> VmResult<()> {
        if nodes.len() != parameters.len() {
            return Err(self.expr_error(
                "System.ArgumentException",
                "incorrect number of arguments",
                Some(parameter),
            ));
        }
        for (index, (node, expected)) in nodes.iter().zip(parameters).enumerate() {
            let actual = self.expr_type(node, &format!("{parameter}[{index}]"))?;
            let expected = match self.compound_elements.get(expected) {
                Some((inner, CompoundTypeKind::ByRef)) => inner.clone(),
                _ => expected.clone(),
            };
            if !self.expr_reference_assignable(&expected, &actual)? {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "expression argument type does not match parameter",
                    Some(&format!("{parameter}[{index}]")),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn expr_call_node(
        &mut self,
        instance: Value,
        method_value: Value,
        arguments: Vec<Value>,
    ) -> VmResult<Value> {
        let (_, owner, parameters, returned, has_this) =
            self.expr_method_shape(&method_value, "method", false)?;
        if has_this {
            let actual = self.expr_type(&instance, "instance")?;
            if !self.type_assignable(&actual, &owner)? {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "instance type does not match method",
                    None,
                ));
            }
        } else if !matches!(instance, Value::Null) {
            return Err(self.expr_error(
                "System.ArgumentException",
                "static method requires a null instance",
                None,
            ));
        }
        self.expr_check_arguments(&arguments, &parameters, "arguments")?;
        let suffix = if arguments.len() <= if has_this { 3 } else { 5 } {
            arguments.len().to_string()
        } else {
            "N".into()
        };
        let class = format!(
            "System.Linq.Expressions.{}MethodCallExpression{suffix}",
            if has_this { "Instance" } else { "" }
        );
        self.expr_node(
            &class,
            &[],
            CALL,
            returned,
            arguments,
            vec![(K_MEMBER, method_value), (K_VALUE, instance)],
        )
        .map_err(Into::into)
    }

    pub(super) fn expr_new_node(
        &mut self,
        constructor: Value,
        arguments: Vec<Value>,
    ) -> VmResult<Value> {
        let (_, owner, parameters, _, has_this) =
            self.expr_method_shape(&constructor, "constructor", true)?;
        if !has_this {
            return Err(self.expr_error(
                "System.ArgumentException",
                "instance constructor required",
                Some("constructor"),
            ));
        }
        self.expr_check_arguments(&arguments, &parameters, "arguments")?;
        self.expr_node(
            "System.Linq.Expressions.NewExpression",
            &[],
            NEW,
            owner,
            arguments,
            vec![(K_MEMBER, constructor)],
        )
        .map_err(Into::into)
    }

    pub(super) fn expr_member_node(
        &mut self,
        instance: Value,
        member: Value,
        property: bool,
    ) -> VmResult<Value> {
        if matches!(member, Value::Null) {
            return Err(self.expr_null(if property { "property" } else { "field" }));
        }
        let (owner, ty, is_static) = if property {
            let (owner, definition) = self.reflection_property_descriptor(&member)?;
            if !definition.signature.params.is_empty() {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "indexed property requires an index expression",
                    Some("property"),
                ));
            }
            let accessor = definition
                .getter
                .or(definition.setter)
                .ok_or_else(|| argument("property has no accessor"))?;
            let is_static = !self
                .assembly(owner.assembly)?
                .method(accessor)?
                .signature
                .has_this;
            let ty = self.resolve_sig(
                owner.assembly,
                &definition.signature.return_type,
                &owner.generic_args,
                &[],
            )?;
            (owner, ty, is_static)
        } else {
            let RuntimeToken::Field(field) = self.reflected_token(&member)? else {
                return Err(invalid("FieldInfo expected").into());
            };
            let definition = self.assembly(field.assembly)?.field(field.token)?.clone();
            let ty = self.resolve_sig(
                field.assembly,
                &definition.ty,
                &field.owner.generic_args,
                &[],
            )?;
            (field.owner.clone(), ty, definition.flags & 0x10 != 0)
        };
        if is_static {
            if !matches!(instance, Value::Null) {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "static member requires a null instance",
                    None,
                ));
            }
        } else {
            let actual = self.expr_type(&instance, "expression")?;
            if !self.type_assignable(&actual, &owner)? {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "expression type does not match declaring type",
                    None,
                ));
            }
        }
        self.expr_node(
            if property {
                "System.Linq.Expressions.PropertyExpression"
            } else {
                "System.Linq.Expressions.FieldExpression"
            },
            &[],
            MEMBER_ACCESS,
            ty,
            Vec::new(),
            vec![
                (K_MEMBER, member),
                (K_VALUE, instance),
                (K_FLAGS, Value::I32(i32::from(property))),
            ],
        )
        .map_err(Into::into)
    }

    pub(super) fn expr_require_writable(&mut self, node: &Value) -> VmResult<()> {
        let writable = match self.expr_kind(node)? {
            PARAMETER | INDEX => true,
            MEMBER_ACCESS if self.expr_get(node, K_FLAGS)?.as_i32()? == 0 => {
                let RuntimeToken::Field(field) =
                    self.reflected_token(&self.expr_get(node, K_MEMBER)?)?
                else {
                    return Err(invalid("expression field descriptor").into());
                };
                self.assembly(field.assembly)?.field(field.token)?.flags & (0x20 | 0x40) == 0
            }
            MEMBER_ACCESS => {
                let member = self.expr_get(node, K_MEMBER)?;
                self.reflection_property_descriptor(&member)?
                    .1
                    .setter
                    .is_some()
            }
            _ => false,
        };
        if writable {
            Ok(())
        } else {
            Err(self.expr_error(
                "System.ArgumentException",
                "expression must be writeable",
                Some("left"),
            ))
        }
    }

    pub(super) fn expr_unary_node(
        &mut self,
        kind: i32,
        operand: Value,
        desired: Option<TypeHandle>,
        method: Value,
    ) -> VmResult<Value> {
        let operand_type = self.expr_type(&operand, "expression")?;
        let inner = self
            .nullable_inner(&operand_type)?
            .unwrap_or_else(|| operand_type.clone());
        let mut returned = desired.unwrap_or_else(|| operand_type.clone());
        let mut lifted = false;
        if !matches!(method, Value::Null) {
            let (_, _, parameters, actual, has_this) =
                self.expr_method_shape(&method, "method", false)?;
            if has_this || parameters.len() != 1 || actual == TypeHandle::builtin(1) {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "unary operator method shape",
                    Some("method"),
                ));
            }
            if !self.expr_reference_assignable(&parameters[0], &inner)? {
                return Err(self.expr_error(
                    "System.InvalidOperationException",
                    "unary operand type mismatch",
                    None,
                ));
            }
            if !matches!(kind, CONVERT | CONVERT_CHECKED) {
                returned = actual;
            }
            lifted = operand_type != inner;
            if lifted
                && self.nullable_inner(&returned)?.is_none()
                && self.is_value_type(&returned)?
            {
                let mut ty = self.builtin_type("System.Nullable`1");
                ty.generic_args = (vec![returned]).into();
                returned = ty;
            }
        } else {
            match kind {
                CONVERT | CONVERT_CHECKED => {
                    let target = self
                        .nullable_inner(&returned)?
                        .unwrap_or_else(|| returned.clone());
                    let scalar =
                        |t: &TypeHandle| t.is_builtin() && matches!(t.token, 3..=13 | 24 | 25);
                    let enum_source = self.enum_storage_type(&inner)?.is_some();
                    let enum_target = self.enum_storage_type(&target)?.is_some();
                    let scalar_conversion =
                        (scalar(&inner) || enum_source) && (scalar(&target) || enum_target);
                    let reference = !self.is_value_type(&inner)? || !self.is_value_type(&target)?;
                    let boxed = reference
                        && (self.type_assignable(&inner, &target)?
                            || self.type_assignable(&target, &inner)?
                            || self.generic_type_is_interface(&inner)?
                            || self.generic_type_is_interface(&target)?);
                    if inner != target && !scalar_conversion && !boxed {
                        return Err(self.expr_error(
                            "System.InvalidOperationException",
                            "conversion is not defined",
                            None,
                        ));
                    }
                    lifted = operand_type != inner || returned != target;
                }
                TYPE_AS => {
                    if self.is_value_type(&returned)? && self.nullable_inner(&returned)?.is_none() {
                        return Err(self.expr_error(
                            "System.ArgumentException",
                            "type must be reference or nullable",
                            Some("type"),
                        ));
                    }
                }
                UNBOX => {
                    if self.is_value_type(&operand_type)? || !self.is_value_type(&returned)? {
                        return Err(self.expr_error(
                            "System.ArgumentException",
                            "invalid unbox expression",
                            None,
                        ));
                    }
                }
                ARRAY_LENGTH => {
                    if !matches!(
                        self.compound_elements.get(&operand_type),
                        Some((_, CompoundTypeKind::Vector))
                    ) {
                        return Err(self.expr_error(
                            "System.ArgumentException",
                            "array must be one-dimensional",
                            Some("array"),
                        ));
                    }
                    returned = TypeHandle::builtin(8);
                }
                THROW => {
                    let exception = self.builtin_type("System.Exception");
                    if !self.type_assignable(&operand_type, &exception)? {
                        return Err(self.expr_error(
                            "System.ArgumentException",
                            "exception expression required",
                            Some("value"),
                        ));
                    }
                }
                NEGATE | NEGATE_CHECKED | UNARY_PLUS | INCREMENT | DECREMENT => {
                    if !inner.is_builtin()
                        || !matches!(inner.token, 6..=13)
                        || matches!(kind, NEGATE | NEGATE_CHECKED)
                            && matches!(inner.token, 7 | 9 | 11)
                    {
                        return Err(self.expr_error(
                            "System.InvalidOperationException",
                            "unary operator is not defined",
                            None,
                        ));
                    }
                    lifted = operand_type != inner;
                }
                NOT | ONES_COMPLEMENT | IS_TRUE | IS_FALSE => {
                    if !inner.is_builtin()
                        || !(matches!(inner.token, 4..=11) && matches!(kind, NOT | ONES_COMPLEMENT)
                            || inner.token == 2 && kind != ONES_COMPLEMENT)
                    {
                        return Err(self.expr_error(
                            "System.InvalidOperationException",
                            "unary operator is not defined",
                            None,
                        ));
                    }
                    lifted = operand_type != inner;
                }
                _ => return Err(Error::Unsupported("expression unary node kind".into()).into()),
            }
        }
        let flags = i32::from(lifted)
            | (i32::from(lifted && self.nullable_inner(&returned)?.is_some()) << 1);
        self.expr_node(
            "System.Linq.Expressions.UnaryExpression",
            &[],
            kind,
            returned,
            vec![operand],
            vec![(K_MEMBER, method), (K_FLAGS, Value::I32(flags))],
        )
        .map_err(Into::into)
    }

    pub(super) fn expr_factory_execution(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
        result: &TypeHandle,
    ) -> VmResult<Value> {
        let name = e.name.as_str();
        let result_name = self.base_type_name(result)?;
        let expression_list = |name: &str| {
            matches!(name, "System.Linq.Expressions.Expression[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.Expression]")
        };
        if name == "ArrayAccess"
            && result_name == "System.Linq.Expressions.IndexExpression"
            && parameters.len() == 2
            && parameters[0] == EXPR
            && expression_list(parameters[1])
        {
            let array = self.expr_type(&args[0], "array")?;
            let Some((element, shape)) = self.compound_elements.get(&array).cloned() else {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "array expression required",
                    Some("array"),
                ));
            };
            let rank = match shape {
                CompoundTypeKind::Vector => 1,
                CompoundTypeKind::Array(rank) => rank,
                _ => {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "array expression required",
                        Some("array"),
                    ))
                }
            };
            let indexes = self.expr_values(&args[1], EXPR, false, "indexes")?;
            if indexes.len() != rank {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "incorrect array index count",
                    None,
                ));
            }
            for index in &indexes {
                if self.expr_type(index, "indexes")? != TypeHandle::builtin(8) {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "array indexes must be Int32",
                        Some("indexes"),
                    ));
                }
            }
            return self
                .expr_node(
                    "System.Linq.Expressions.IndexExpression",
                    &[],
                    INDEX,
                    element,
                    indexes,
                    vec![(K_VALUE, args[0].clone()), (K_MEMBER, Value::Null)],
                )
                .map_err(Into::into);
        }
        if name == "Call" && result_name == "System.Linq.Expressions.MethodCallExpression" {
            let instance = usize::from(parameters.first() == Some(&EXPR));
            if parameters.get(instance) != Some(&"System.Reflection.MethodInfo") {
                return Err(expression_unsupported(e));
            }
            let mut nodes = Vec::new();
            for (i, p) in parameters.iter().enumerate().skip(instance + 1) {
                if *p == EXPR {
                    nodes.push(args[i].clone());
                } else if expression_list(p) && i + 1 == parameters.len() {
                    nodes = self.expr_values(&args[i], EXPR, true, "arguments")?;
                } else {
                    return Err(expression_unsupported(e));
                }
            }
            return self.expr_call_node(
                if instance == 1 {
                    args[0].clone()
                } else {
                    Value::Null
                },
                args[instance].clone(),
                nodes,
            );
        }
        if name == "New" && result_name == "System.Linq.Expressions.NewExpression" {
            if parameters == ["System.Type"] {
                let ty = self.expr_valid_type(&args[0], "type", false, false)?;
                if ty.is_builtin() {
                    if let Some(methods) = self.intrinsic_collection_members(&ty) {
                        for method in methods? {
                            let definition = self.reflection_method_definition(&method)?;
                            if definition.name == ".ctor" && definition.signature.params.is_empty() {
                                let member = self.ca_member_object("System.Reflection.ConstructorInfo", &ty, method.token)?;
                                self.transient_roots.push(member.clone());
                                return self.expr_new_node(member, Vec::new());
                            }
                        }
                    }
                    if self.is_value_type(&ty)? {
                        return self
                            .expr_node(
                                "System.Linq.Expressions.NewValueTypeExpression",
                                &[],
                                NEW,
                                ty,
                                Vec::new(),
                                vec![(K_MEMBER, Value::Null)],
                            )
                            .map_err(Into::into);
                    }
                    return Err(Error::Unsupported(
                        "Expression.New intrinsic constructor metadata".into(),
                    )
                    .into());
                }
                let tokens = self
                    .assembly(ty.assembly)?
                    .type_def(ty.token)?
                    .methods
                    .clone();
                let mut constructor = None;
                for token in tokens {
                    let m = self.assembly(ty.assembly)?.method(token)?;
                    if m.name == ".ctor" && m.signature.has_this && m.signature.params.is_empty() {
                        constructor = Some(MethodHandle {
                            assembly: ty.assembly,
                            token,
                            type_args: (ty.generic_args.clone()).into(),
                            method_args: (Vec::new()).into(),
                        });
                        break;
                    }
                }
                if let Some(constructor) = constructor {
                    let member =
                        Value::Object(self.reflection_object(RuntimeToken::Method(constructor.into()))?);
                    self.transient_roots.push(member.clone());
                    return self.expr_new_node(member, Vec::new());
                }
                if self.is_value_type(&ty)? {
                    return self
                        .expr_node(
                            "System.Linq.Expressions.NewValueTypeExpression",
                            &[],
                            NEW,
                            ty,
                            Vec::new(),
                            vec![(K_MEMBER, Value::Null)],
                        )
                        .map_err(Into::into);
                }
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "type has no parameterless constructor",
                    Some("type"),
                ));
            }
            if parameters.first() != Some(&"System.Reflection.ConstructorInfo")
                || parameters.len() > 2
            {
                return Err(expression_unsupported(e));
            }
            let nodes = if parameters.len() == 1 {
                Vec::new()
            } else if expression_list(parameters[1]) {
                self.expr_values(&args[1], EXPR, true, "arguments")?
            } else {
                return Err(expression_unsupported(e));
            };
            return self.expr_new_node(args[0].clone(), nodes);
        }
        if matches!(name, "Field" | "Property" | "MakeMemberAccess")
            && result_name == "System.Linq.Expressions.MemberExpression"
            && parameters.len() == 2
            && parameters[0] == EXPR
        {
            let property = name == "Property"
                || name == "MakeMemberAccess"
                    && self.reflection_property_descriptor(&args[1]).is_ok();
            if parameters[1]
                != if name == "MakeMemberAccess" {
                    "System.Reflection.MemberInfo"
                } else if property {
                    "System.Reflection.PropertyInfo"
                } else {
                    "System.Reflection.FieldInfo"
                }
            {
                return Err(expression_unsupported(e));
            }
            return self.expr_member_node(args[0].clone(), args[1].clone(), property);
        }
        if name == "Invoke"
            && result_name == "System.Linq.Expressions.InvocationExpression"
            && parameters.first() == Some(&EXPR)
        {
            let delegate = self.expr_type(&args[0], "expression")?;
            let delegate = if self.base_type_name(&delegate)?
                == "System.Linq.Expressions.Expression`1"
                && delegate.generic_args.len() == 1
            {
                delegate.generic_args[0].clone()
            } else {
                delegate
            };
            let (expected, returned) = self.reflection_delegate_signature(&delegate)?;
            let mut nodes = Vec::new();
            for (i, p) in parameters.iter().enumerate().skip(1) {
                if *p == EXPR {
                    nodes.push(args[i].clone());
                } else if expression_list(p) && i + 1 == parameters.len() {
                    nodes = self.expr_values(&args[i], EXPR, true, "arguments")?;
                } else {
                    return Err(expression_unsupported(e));
                }
            }
            self.expr_check_arguments(&nodes, &expected, "arguments")?;
            let class = format!(
                "System.Linq.Expressions.InvocationExpression{}",
                if nodes.len() <= 5 {
                    nodes.len().to_string()
                } else {
                    "N".into()
                }
            );
            return self
                .expr_node(
                    &class,
                    &[],
                    INVOKE,
                    returned,
                    nodes,
                    vec![(K_VALUE, args[0].clone())],
                )
                .map_err(Into::into);
        }
        if matches!(name, "NewArrayInit" | "NewArrayBounds")
            && result_name == "System.Linq.Expressions.NewArrayExpression"
            && parameters.len() == 2
            && parameters[0] == "System.Type"
            && expression_list(parameters[1])
        {
            let element = self.expr_valid_type(&args[0], "type", false, false)?;
            let nodes = self.expr_values(&args[1], EXPR, false, "expressions")?;
            if name == "NewArrayBounds" && nodes.is_empty() {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "bounds must be non-empty",
                    Some("bounds"),
                ));
            }
            for node in &nodes {
                let ty = self.expr_type(node, "expressions")?;
                if name == "NewArrayInit" {
                    if !self.expr_reference_assignable(&element, &ty)? {
                        return Err(self.expr_error(
                            "System.InvalidOperationException",
                            "array initializer type mismatch",
                            None,
                        ));
                    }
                } else if !ty.is_builtin() || !matches!(ty.token, 4..=11) {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "array bounds must be integer",
                        None,
                    ));
                }
            }
            let kind = if name == "NewArrayInit" {
                CompoundTypeKind::Vector
            } else if nodes.len() == 1 {
                CompoundTypeKind::Vector
            } else {
                CompoundTypeKind::Array(nodes.len())
            };
            let ty = self.compound_type(element, kind)?;
            return self
                .expr_node(
                    if name == "NewArrayInit" {
                        "System.Linq.Expressions.NewArrayInitExpression"
                    } else {
                        "System.Linq.Expressions.NewArrayBoundsExpression"
                    },
                    &[],
                    if name == "NewArrayInit" {
                        NEW_ARRAY_INIT
                    } else {
                        NEW_ARRAY_BOUNDS
                    },
                    ty,
                    nodes,
                    Vec::new(),
                )
                .map_err(Into::into);
        }
        if matches!(name, "TypeIs" | "TypeEqual")
            && result_name == "System.Linq.Expressions.TypeBinaryExpression"
            && parameters == [EXPR, "System.Type"]
        {
            self.expr_type(&args[0], "expression")?;
            let target = self.expr_valid_type(&args[1], "type", false, false)?;
            return self
                .expr_node(
                    "System.Linq.Expressions.TypeBinaryExpression",
                    &[],
                    if name == "TypeIs" {
                        TYPE_IS
                    } else {
                        TYPE_EQUAL
                    },
                    TypeHandle::builtin(2),
                    vec![args[0].clone()],
                    vec![(K_TARGET_TYPE, Value::Token(RuntimeToken::Type(target.into())))],
                )
                .map_err(Into::into);
        }
        let kind = match name {
            "Convert" => CONVERT,
            "ConvertChecked" => CONVERT_CHECKED,
            "TypeAs" => TYPE_AS,
            "Unbox" => UNBOX,
            "ArrayLength" => ARRAY_LENGTH,
            "Negate" => NEGATE,
            "NegateChecked" => NEGATE_CHECKED,
            "UnaryPlus" => UNARY_PLUS,
            "Not" => NOT,
            "OnesComplement" => ONES_COMPLEMENT,
            "IsTrue" => IS_TRUE,
            "IsFalse" => IS_FALSE,
            "Increment" => INCREMENT,
            "Decrement" => DECREMENT,
            "Throw" => THROW,
            _ => return Err(expression_unsupported(e)),
        };
        if result_name != "System.Linq.Expressions.UnaryExpression" {
            return Err(expression_unsupported(e));
        }
        let has_type = matches!(kind, CONVERT | CONVERT_CHECKED | TYPE_AS | UNBOX);
        let desired = if has_type {
            if !(parameters == [EXPR, "System.Type"]
                || matches!(kind, CONVERT | CONVERT_CHECKED)
                    && parameters == [EXPR, "System.Type", "System.Reflection.MethodInfo"])
            {
                return Err(expression_unsupported(e));
            }
            Some(self.expr_valid_type(&args[1], "type", false, false)?)
        } else if kind == THROW {
            if !(parameters == [EXPR] || parameters == [EXPR, "System.Type"]) {
                return Err(expression_unsupported(e));
            }
            Some(if args.len() == 2 {
                self.expr_valid_type(&args[1], "type", true, false)?
            } else {
                TypeHandle::builtin(1)
            })
        } else {
            if !(parameters == [EXPR]
                || kind != ARRAY_LENGTH && parameters == [EXPR, "System.Reflection.MethodInfo"])
            {
                return Err(expression_unsupported(e));
            }
            None
        };
        let method = if parameters.last() == Some(&"System.Reflection.MethodInfo") {
            args.last().unwrap().clone()
        } else {
            Value::Null
        };
        self.expr_unary_node(kind, args[0].clone(), desired, method)
    }
}
