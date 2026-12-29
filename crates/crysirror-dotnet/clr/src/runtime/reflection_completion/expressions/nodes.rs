use super::*;

fn binary_kind(name: &str) -> Option<i32> {
    Some(match name {
        "Add" => ADD,
        "AddChecked" => ADD_CHECKED,
        "Subtract" => SUBTRACT,
        "SubtractChecked" => SUBTRACT_CHECKED,
        "Multiply" => MULTIPLY,
        "MultiplyChecked" => MULTIPLY_CHECKED,
        "Divide" => DIVIDE,
        "Modulo" => MODULO,
        "And" => AND,
        "Or" => OR,
        "ExclusiveOr" => EXCLUSIVE_OR,
        "AndAlso" => AND_ALSO,
        "OrElse" => OR_ELSE,
        "LeftShift" => LEFT_SHIFT,
        "RightShift" => RIGHT_SHIFT,
        "Equal" => EQUAL,
        "NotEqual" => NOT_EQUAL,
        "LessThan" => LESS_THAN,
        "LessThanOrEqual" => LESS_THAN_OR_EQUAL,
        "GreaterThan" => GREATER_THAN,
        "GreaterThanOrEqual" => GREATER_THAN_OR_EQUAL,
        "Assign" => ASSIGN,
        "Coalesce" => COALESCE,
        "ArrayIndex" => ARRAY_INDEX,
        _ => return None,
    })
}

impl Runtime {
    pub(super) fn expr_parameter(
        &mut self,
        type_value: &Value,
        name: Value,
        variable: bool,
    ) -> VmResult<Value> {
        let mut ty = self.expr_valid_type(type_value, "type", false, !variable)?;
        let byref = match self.compound_elements.get(&ty).cloned() {
            Some((inner, CompoundTypeKind::ByRef)) => {
                ty = inner;
                true
            }
            _ => false,
        };
        let (class, generic) = if byref {
            ("ByRefParameterExpression", Vec::new())
        } else if ty == TypeHandle::builtin(28) {
            ("ParameterExpression", Vec::new())
        } else if ty.is_builtin() && matches!(ty.token, 2..=14) {
            ("PrimitiveParameterExpression`1", vec![ty.clone()])
        } else {
            ("TypedParameterExpression", Vec::new())
        };
        self.expr_node(
            &format!("System.Linq.Expressions.{class}"),
            &generic,
            PARAMETER,
            ty,
            Vec::new(),
            vec![(K_NAME, name), (K_FLAGS, Value::I32(i32::from(byref)))],
        )
        .map_err(Into::into)
    }

    pub(super) fn expr_lambda(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
        result: &TypeHandle,
    ) -> VmResult<Value> {
        let generic = e.method_args.len() == 1;
        let offset = usize::from(!generic && parameters.first() == Some(&"System.Type"));
        if e.method_args.len() > 1 || parameters.get(offset) != Some(&EXPR) {
            return Err(expression_unsupported(e));
        }
        let body = args
            .get(offset)
            .ok_or_else(|| expression_unsupported(e))?
            .clone();
        let body_type = self.expr_type(&body, "body")?;
        let mut name = Value::Null;
        let mut tail = false;
        let mut list = Value::Null;
        for (index, parameter) in parameters.iter().enumerate().skip(offset + 1) {
            match *parameter {
                "System.String" if matches!(name, Value::Null) => name = args[index].clone(),
                "System.Boolean" => tail = args[index].as_i32()? != 0,
                "System.Linq.Expressions.ParameterExpression[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.ParameterExpression]" if index + 1 == parameters.len() => list = args[index].clone(),
                _ => return Err(expression_unsupported(e)),
            }
        }
        let params = self.expr_values(&list, PARAM, true, "parameters")?;
        let mut parameter_types = Vec::new();
        let mut seen = HashSet::default();
        for (index, parameter) in params.iter().enumerate() {
            let ty = self.expr_type(parameter, &format!("parameters[{index}]"))?;
            if self.expr_kind(parameter)? != PARAMETER {
                return Err(invalid("lambda parameter is not a ParameterExpression").into());
            }
            if !seen.insert(parameter.as_object()?) {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "duplicate lambda parameter",
                    Some(&format!("parameters[{index}]")),
                ));
            }
            parameter_types.push(if self.expr_get(parameter, K_FLAGS)?.as_i32()? != 0 {
                self.compound_type(ty, CompoundTypeKind::ByRef)?
            } else {
                ty
            });
        }
        let delegate = if generic {
            e.method_args[0].clone()
        } else if offset == 1 {
            self.expr_valid_type(&args[0], "delegateType", false, false)?
        } else {
            if parameter_types.len() > 16
                || parameter_types
                    .iter()
                    .any(|t| self.compound_elements.contains_key(t))
            {
                return Err(Error::Unsupported(
                    "inferred expression delegate requiring an emitted delegate type".into(),
                )
                .into());
            }
            let void = body_type == TypeHandle::builtin(1);
            let mut ty = self.builtin_type(&if void && params.is_empty() {
                "System.Action".into()
            } else {
                format!(
                    "System.{}{}`{}",
                    if void { "Action" } else { "Func" },
                    "",
                    params.len() + usize::from(!void)
                )
            });
            ty.generic_args = (parameter_types.clone()).into();
            if !void {
                ty.generic_args.push(body_type.clone());
            }
            ty
        };
        let (delegate_parameters, returned) = self.reflection_delegate_signature(&delegate)?;
        if parameter_types.len() != delegate_parameters.len() {
            return Err(self.expr_error(
                "System.ArgumentException",
                "incorrect lambda parameter count",
                None,
            ));
        }
        for (actual, expected) in parameter_types.iter().zip(&delegate_parameters) {
            if !self.expr_reference_assignable(actual, expected)? {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "parameter expression does not match delegate parameter",
                    None,
                ));
            }
        }
        if returned != TypeHandle::builtin(1)
            && !self.expr_reference_assignable(&returned, &body_type)?
        {
            return Err(self.expr_error(
                "System.ArgumentException",
                "expression type does not match delegate result",
                None,
            ));
        }
        let expected = if generic {
            let mut ty = self.builtin_type("System.Linq.Expressions.Expression`1");
            ty.generic_args = (vec![delegate.clone()]).into();
            ty
        } else {
            self.builtin_type("System.Linq.Expressions.LambdaExpression")
        };
        if result != &expected {
            return Err(expression_unsupported(e));
        }
        let class = if !matches!(name, Value::Null) || tail {
            "FullExpression`1".into()
        } else if params.len() <= 3 {
            format!("Expression{}`1", params.len())
        } else {
            "ExpressionN`1".into()
        };
        let array = self.expr_array(PARAM, params)?;
        self.transient_roots.push(array.clone());
        self.expr_node(
            &format!("System.Linq.Expressions.{class}"),
            &[delegate.clone()],
            LAMBDA,
            delegate,
            vec![body],
            vec![
                (K_PARAMETERS, array),
                (K_NAME, name),
                (K_FLAGS, Value::I32(i32::from(tail))),
            ],
        )
        .map_err(Into::into)
    }

    pub(super) fn expr_binary(
        &mut self,
        kind: i32,
        left: Value,
        right: Value,
        lift_to_null: bool,
        method: Value,
    ) -> VmResult<Value> {
        let left_type = self.expr_type(&left, "left")?;
        let right_type = self.expr_type(&right, "right")?;
        let l = self
            .nullable_inner(&left_type)?
            .unwrap_or_else(|| left_type.clone());
        let r = self
            .nullable_inner(&right_type)?
            .unwrap_or_else(|| right_type.clone());
        let comparison = matches!(
            kind,
            EQUAL
                | NOT_EQUAL
                | LESS_THAN
                | LESS_THAN_OR_EQUAL
                | GREATER_THAN
                | GREATER_THAN_OR_EQUAL
        );
        let mut lifted = left_type != l || right_type != r;
        let mut returned;
        if kind == ASSIGN {
            self.expr_require_writable(&left)?;
            if !self.expr_reference_assignable(&left_type, &right_type)? {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "assignment types do not match",
                    None,
                ));
            }
            returned = left_type.clone();
            lifted = false;
        } else if kind == ARRAY_INDEX {
            let Some((element, CompoundTypeKind::Vector)) =
                self.compound_elements.get(&left_type).cloned()
            else {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "one-dimensional array required",
                    Some("array"),
                ));
            };
            if right_type != TypeHandle::builtin(8) {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "array index must be Int32",
                    Some("index"),
                ));
            }
            returned = element;
            lifted = false;
        } else if kind == COALESCE {
            if self.is_value_type(&left_type)? && left_type == l {
                return Err(self.expr_error(
                    "System.InvalidOperationException",
                    "coalesce requires nullable or reference left operand",
                    None,
                ));
            }
            returned = if left_type != l && self.expr_reference_assignable(&l, &right_type)? {
                l.clone()
            } else if self.expr_reference_assignable(&left_type, &right_type)? {
                left_type.clone()
            } else if self.expr_reference_assignable(&right_type, &l)? {
                right_type.clone()
            } else {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "coalesce operand types",
                    None,
                ));
            };
            lifted = false;
        } else if !matches!(method, Value::Null) {
            let handle = self.reflection_member_method(&method)?;
            let definition = self.reflection_method_definition(&handle)?;
            let (context, methods) = self.reflection_method_context(&handle)?;
            let actual = definition
                .signature
                .params
                .iter()
                .map(|s| self.resolve_sig(handle.assembly, s, &context, &methods))
                .collect::<Result<Vec<_>>>()?;
            if definition.signature.has_this || actual.len() != 2 {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "binary operator method shape",
                    Some("method"),
                ));
            }
            if !self.expr_reference_assignable(&actual[0], &l)?
                || !self.expr_reference_assignable(&actual[1], &r)?
            {
                return Err(self.expr_error(
                    "System.InvalidOperationException",
                    "operator operand types do not match",
                    None,
                ));
            }
            returned = self.resolve_sig(
                handle.assembly,
                &definition.signature.return_type,
                &context,
                &methods,
            )?;
            if returned == TypeHandle::builtin(1) {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "operator method returns void",
                    Some("method"),
                ));
            }
        } else {
            let integral = l.is_builtin() && matches!(l.token, 4..=11);
            let numeric = l.is_builtin() && matches!(l.token, 3..=13);
            let arithmetic = l.is_builtin() && matches!(l.token, 6..=13);
            let boolean = l == TypeHandle::builtin(2);
            let accepted = match kind {
                AND_ALSO | OR_ELSE => boolean && left_type == right_type,
                AND | OR | EXCLUSIVE_OR => (integral || boolean) && left_type == right_type,
                LEFT_SHIFT | RIGHT_SHIFT => integral && r == TypeHandle::builtin(8),
                EQUAL | NOT_EQUAL => {
                    (numeric || boolean || !self.is_value_type(&l)?) && left_type == right_type
                }
                LESS_THAN | LESS_THAN_OR_EQUAL | GREATER_THAN | GREATER_THAN_OR_EQUAL => {
                    numeric && left_type == right_type
                }
                _ => arithmetic && left_type == right_type,
            };
            if !accepted {
                return Err(self.expr_error(
                    "System.InvalidOperationException",
                    "binary operator is not defined for these types",
                    None,
                ));
            }
            returned = if comparison {
                TypeHandle::builtin(2)
            } else {
                l.clone()
            };
        }
        let null_result = lifted && (!comparison || lift_to_null);
        if null_result && self.nullable_inner(&returned)?.is_none() {
            let mut ty = self.builtin_type("System.Nullable`1");
            ty.generic_args = (vec![returned]).into();
            returned = ty;
        }
        let class = if kind == ASSIGN {
            "AssignBinaryExpression"
        } else if returned == TypeHandle::builtin(2) {
            "LogicalBinaryExpression"
        } else {
            "SimpleBinaryExpression"
        };
        self.expr_node(
            &format!("System.Linq.Expressions.{class}"),
            &[],
            kind,
            returned,
            vec![left, right],
            vec![
                (K_MEMBER, method),
                (
                    K_FLAGS,
                    Value::I32(i32::from(lifted) | (i32::from(null_result) << 1)),
                ),
            ],
        )
        .map_err(Into::into)
    }

    pub(super) fn expr_factory(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
        result: &TypeHandle,
    ) -> VmResult<Value> {
        let result_name = self.base_type_name(result)?;
        let name = e.name.as_str();
        if let Some(value) = self.expr_initializer_factory(e, args, parameters, result) {
            return value;
        }
        if let Some(value) = self.expr_control_factory(e, args, parameters, result) {
            return value;
        }
        if name == "Lambda" {
            return self.expr_lambda(e, args, parameters, result);
        }
        if !e.method_args.is_empty() {
            return Err(expression_unsupported(e));
        }
        if name == "Constant"
            && result_name == "System.Linq.Expressions.ConstantExpression"
            && (parameters == ["System.Object"] || parameters == ["System.Object", "System.Type"])
        {
            let actual = if matches!(args[0], Value::Null) {
                TypeHandle::builtin(28)
            } else {
                self.value_type(&args[0])?
            };
            let ty = if args.len() == 2 {
                self.expr_valid_type(&args[1], "type", false, false)?
            } else {
                actual.clone()
            };
            if !self.assignable(&args[0], &ty)?
                && !(matches!(args[0], Value::Null) && self.nullable_inner(&ty)?.is_some())
            {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "constant value type mismatch",
                    None,
                ));
            }
            return self
                .expr_node(
                    if ty == actual {
                        "System.Linq.Expressions.ConstantExpression"
                    } else {
                        "System.Linq.Expressions.TypedConstantExpression"
                    },
                    &[],
                    CONSTANT,
                    ty,
                    Vec::new(),
                    vec![(K_VALUE, args[0].clone())],
                )
                .map_err(Into::into);
        }
        if matches!(name, "Parameter" | "Variable")
            && result_name == PARAM
            && (parameters == ["System.Type"] || parameters == ["System.Type", "System.String"])
        {
            return self.expr_parameter(
                &args[0],
                args.get(1).cloned().unwrap_or(Value::Null),
                name == "Variable",
            );
        }
        if (name == "Default" && parameters == ["System.Type"]
            || name == "Empty" && parameters.is_empty())
            && result_name == "System.Linq.Expressions.DefaultExpression"
        {
            let ty = if name == "Empty" {
                TypeHandle::builtin(1)
            } else {
                self.expr_valid_type(&args[0], "type", true, false)?
            };
            return self
                .expr_node(
                    "System.Linq.Expressions.DefaultExpression",
                    &[],
                    DEFAULT,
                    ty,
                    Vec::new(),
                    Vec::new(),
                )
                .map_err(Into::into);
        }
        if let Some(kind) = binary_kind(name) {
            if result_name != "System.Linq.Expressions.BinaryExpression" {
                return Err(expression_unsupported(e));
            }
            let (lift, method) = match parameters {
                [EXPR, EXPR] => (false, Value::Null),
                [EXPR, EXPR, "System.Reflection.MethodInfo"] => (false, args[2].clone()),
                [EXPR, EXPR, "System.Boolean", "System.Reflection.MethodInfo"] => {
                    (args[2].as_i32()? != 0, args[3].clone())
                }
                _ => return Err(expression_unsupported(e)),
            };
            return self.expr_binary(kind, args[0].clone(), args[1].clone(), lift, method);
        }
        if matches!(name, "Condition" | "IfThen" | "IfThenElse")
            && result_name == "System.Linq.Expressions.ConditionalExpression"
        {
            if !(name == "Condition"
                && (parameters == [EXPR, EXPR, EXPR]
                    || parameters == [EXPR, EXPR, EXPR, "System.Type"])
                || name == "IfThen" && parameters == [EXPR, EXPR]
                || name == "IfThenElse" && parameters == [EXPR, EXPR, EXPR])
            {
                return Err(expression_unsupported(e));
            }
            if self.expr_type(&args[0], "test")? != TypeHandle::builtin(2) {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "test must be Boolean",
                    Some("test"),
                ));
            }
            let yes = self.expr_type(&args[1], "ifTrue")?;
            let no = if name == "IfThen" {
                self.expr_node(
                    "System.Linq.Expressions.DefaultExpression",
                    &[],
                    DEFAULT,
                    TypeHandle::builtin(1),
                    Vec::new(),
                    Vec::new(),
                )?
            } else {
                args[2].clone()
            };
            self.transient_roots.push(no.clone());
            let no_type = self.expr_type(&no, "ifFalse")?;
            let ty = if name != "Condition" {
                TypeHandle::builtin(1)
            } else if args.len() == 4 {
                self.expr_valid_type(&args[3], "type", true, false)?
            } else {
                yes.clone()
            };
            if ty != TypeHandle::builtin(1)
                && (!self.expr_reference_assignable(&ty, &yes)?
                    || !self.expr_reference_assignable(&ty, &no_type)?)
            {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "conditional branch types do not match",
                    None,
                ));
            }
            let class = if yes != ty || no_type != ty {
                "FullConditionalExpressionWithType"
            } else if name == "IfThen" {
                "ConditionalExpression"
            } else {
                "FullConditionalExpression"
            };
            return self
                .expr_node(
                    &format!("System.Linq.Expressions.{class}"),
                    &[],
                    CONDITIONAL,
                    ty,
                    vec![args[0].clone(), args[1].clone(), no],
                    Vec::new(),
                )
                .map_err(Into::into);
        }
        if name == "Block" && result_name == "System.Linq.Expressions.BlockExpression" {
            return self.expr_block(e, args, parameters);
        }
        self.expr_factory_execution(e, args, parameters, result)
    }

    pub(super) fn expr_block(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
    ) -> VmResult<Value> {
        let mut desired = None;
        let mut variables = Vec::new();
        let mut nodes = Vec::new();
        for (index, parameter) in parameters.iter().enumerate() {
            match *parameter {
                "System.Type" if index == 0 => desired = Some(self.expr_valid_type(&args[0], "type", true, false)?),
                "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.ParameterExpression]" => variables = self.expr_values(&args[index], PARAM, true, "variables")?,
                "System.Linq.Expressions.Expression[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.Expression]" if index + 1 == parameters.len() => nodes = self.expr_values(&args[index], EXPR, false, "expressions")?,
                EXPR => nodes.push(args[index].clone()),
                _ => return Err(expression_unsupported(e)),
            }
        }
        let mut seen = HashSet::default();
        for (index, variable) in variables.iter().enumerate() {
            self.expr_type(variable, &format!("variables[{index}]"))?;
            if self.expr_kind(variable)? != PARAMETER
                || self.expr_get(variable, K_FLAGS)?.as_i32()? != 0
                || !seen.insert(variable.as_object()?)
            {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "invalid block variable",
                    Some(&format!("variables[{index}]")),
                ));
            }
        }
        let mut last = TypeHandle::builtin(1);
        for node in &nodes {
            last = self.expr_type(node, "expressions")?;
        }
        let ty = desired.unwrap_or_else(|| last.clone());
        if ty != TypeHandle::builtin(1) && !self.expr_reference_assignable(&ty, &last)? {
            return Err(self.expr_error(
                "System.ArgumentException",
                "block result type mismatch",
                None,
            ));
        }
        let class = if variables.is_empty() && ty == last && (2..=5).contains(&nodes.len()) {
            format!("Block{}", nodes.len())
        } else if ty != last {
            "ScopeWithType".into()
        } else if nodes.len() == 1 {
            "Scope1".into()
        } else {
            "ScopeN".into()
        };
        let variables = self.expr_array(PARAM, variables)?;
        self.transient_roots.push(variables.clone());
        self.expr_node(
            &format!("System.Linq.Expressions.{class}"),
            &[],
            BLOCK,
            ty,
            nodes,
            vec![(K_PARAMETERS, variables)],
        )
        .map_err(Into::into)
    }

    pub(super) fn expr_member(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
        result: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        if !self.assignable(&args[0], &e.owner)? {
            return Err(invalid("expression receiver type").into());
        }
        let owner = self.base_type_name(&e.owner)?;
        let name = e.name.as_str();
        let result_name = self.base_type_name(result)?;
        if let Some(value) = self.expr_initializer_member(e, args, parameters, result) {
            return value;
        }
        if name == "Compile"
            && matches!(
                owner.as_str(),
                "System.Linq.Expressions.LambdaExpression" | "System.Linq.Expressions.Expression`1"
            )
            && (parameters.is_empty() || parameters == ["System.Boolean"])
        {
            let delegate = self.expr_type(&args[0], "lambda")?;
            if result != &delegate && result_name != "System.Delegate" {
                return Err(expression_unsupported(e));
            }
            return self
                .expr_compile(
                    &args[0],
                    Value::Null,
                    args.get(1).map(Value::as_i32).transpose()?.unwrap_or(0) != 0,
                )
                .map(Some);
        }
        if !parameters.is_empty() {
            return Err(expression_unsupported(e));
        }
        if owner == "System.Linq.Expressions.LabelTarget" {
            return match name {
                "get_Name" if result_name == "System.String" => {
                    Ok(Some(self.expr_get(&args[0], K_NAME)?))
                }
                "get_Type" if result_name == "System.Type" => {
                    let Value::Token(RuntimeToken::Type(ty)) = self.expr_get(&args[0], K_TYPE)?
                    else {
                        return Err(invalid("label target type").into());
                    };
                    Ok(Some(Value::Object(
                        self.reflection_object(RuntimeToken::Type(ty))?,
                    )))
                }
                _ => Err(expression_unsupported(e)),
            };
        }
        if owner == "System.Linq.Expressions.CatchBlock" {
            return match name {
                "get_Test" if result_name == "System.Type" => {
                    let Value::Token(RuntimeToken::Type(ty)) = self.expr_get(&args[0], K_TYPE)?
                    else {
                        return Err(invalid("catch test type").into());
                    };
                    Ok(Some(Value::Object(
                        self.reflection_object(RuntimeToken::Type(ty))?,
                    )))
                }
                "get_Variable" if result_name == PARAM => {
                    Ok(Some(self.expr_get(&args[0], K_VALUE)?))
                }
                "get_Body" | "get_Filter" if result_name == EXPR => Ok(Some(
                    self.array_elements(&self.expr_get(&args[0], K_CHILDREN)?)?
                        [usize::from(name == "get_Filter")]
                    .clone(),
                )),
                _ => Err(expression_unsupported(e)),
            };
        }
        match name {
            "get_Type" if result_name == "System.Type" => {
                let ty = self.expr_type(&args[0], "expression")?;
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(ty.into()))?,
                )))
            }
            "get_NodeType" if result_name == "System.Linq.Expressions.ExpressionType" => {
                Ok(Some(Value::I32(self.expr_kind(&args[0])?)))
            }
            "get_CanReduce" if result_name == "System.Boolean" => Ok(Some(Value::I32(0))),
            "get_Value"
                if owner == "System.Linq.Expressions.ConstantExpression"
                    && result_name == "System.Object" =>
            {
                Ok(Some(self.expr_get(&args[0], K_VALUE)?))
            }
            "get_Name"
                if result_name == "System.String"
                    && matches!(self.expr_kind(&args[0])?, PARAMETER | LAMBDA) =>
            {
                Ok(Some(self.expr_get(&args[0], K_NAME)?))
            }
            "get_IsByRef" if owner == PARAM && result_name == "System.Boolean" => {
                Ok(Some(self.expr_get(&args[0], K_FLAGS)?))
            }
            "get_TailCall"
                if result_name == "System.Boolean" && self.expr_kind(&args[0])? == LAMBDA =>
            {
                Ok(Some(self.expr_get(&args[0], K_FLAGS)?))
            }
            "get_Parameters" | "get_Variables"
                if result_name == "System.Collections.ObjectModel.ReadOnlyCollection`1"
                    && result.generic_args == [self.builtin_type(PARAM)] =>
            {
                self.expr_readonly(&args[0], K_PARAMETERS, K_READONLY_PARAMETERS, PARAM)
                    .map(Some)
                    .map_err(Into::into)
            }
            "get_Expressions" | "get_Arguments"
                if result_name == "System.Collections.ObjectModel.ReadOnlyCollection`1"
                    && result.generic_args == [self.builtin_type(EXPR)] =>
            {
                self.expr_readonly(&args[0], K_CHILDREN, K_READONLY_CHILDREN, EXPR)
                    .map(Some)
                    .map_err(Into::into)
            }
            "get_Object"
                if result_name == EXPR && matches!(self.expr_kind(&args[0])?, CALL | INDEX) =>
            {
                Ok(Some(self.expr_get(&args[0], K_VALUE)?))
            }
            "get_Expression"
                if result_name == EXPR
                    && matches!(self.expr_kind(&args[0])?, MEMBER_ACCESS | INVOKE) =>
            {
                Ok(Some(self.expr_get(&args[0], K_VALUE)?))
            }
            "get_Left" | "get_Test" | "get_Body" | "get_Operand" | "get_Expression"
                if result_name == EXPR =>
            {
                Ok(Some(
                    self.array_elements(&self.expr_get(&args[0], K_CHILDREN)?)?
                        .first()
                        .cloned()
                        .ok_or_else(|| invalid("expression child missing"))?,
                ))
            }
            "get_Right" | "get_IfTrue" if result_name == EXPR => Ok(Some(
                self.array_elements(&self.expr_get(&args[0], K_CHILDREN)?)?
                    .get(1)
                    .cloned()
                    .ok_or_else(|| invalid("expression child missing"))?,
            )),
            "get_IfFalse" if result_name == EXPR => Ok(Some(
                self.array_elements(&self.expr_get(&args[0], K_CHILDREN)?)?
                    .get(2)
                    .cloned()
                    .ok_or_else(|| invalid("expression child missing"))?,
            )),
            "get_IsLifted" | "get_IsLiftedToNull" if result_name == "System.Boolean" => {
                let flags = self.expr_get(&args[0], K_FLAGS)?.as_i32()?;
                Ok(Some(Value::I32(i32::from(
                    flags & if name == "get_IsLifted" { 1 } else { 2 } != 0,
                ))))
            }
            "get_Method" if result_name == "System.Reflection.MethodInfo" => {
                Ok(Some(self.expr_get(&args[0], K_MEMBER)?))
            }
            "get_Constructor"
                if result_name == "System.Reflection.ConstructorInfo"
                    && self.expr_kind(&args[0])? == NEW =>
            {
                Ok(Some(self.expr_get(&args[0], K_MEMBER)?))
            }
            "get_Member"
                if result_name == "System.Reflection.MemberInfo"
                    && self.expr_kind(&args[0])? == MEMBER_ACCESS =>
            {
                Ok(Some(self.expr_get(&args[0], K_MEMBER)?))
            }
            "get_Indexer"
                if result_name == "System.Reflection.PropertyInfo"
                    && self.expr_kind(&args[0])? == INDEX =>
            {
                Ok(Some(self.expr_get(&args[0], K_MEMBER)?))
            }
            "get_Target" | "get_BreakLabel"
                if result_name == "System.Linq.Expressions.LabelTarget" =>
            {
                Ok(Some(self.expr_get(&args[0], K_LABEL)?))
            }
            "get_ContinueLabel" if result_name == "System.Linq.Expressions.LabelTarget" => {
                Ok(Some(self.expr_get(&args[0], K_CONTINUE)?))
            }
            "get_Kind" if result_name == "System.Linq.Expressions.GotoExpressionKind" => {
                Ok(Some(self.expr_get(&args[0], K_FLAGS)?))
            }
            "get_Value" | "get_DefaultValue"
                if result_name == EXPR && matches!(self.expr_kind(&args[0])?, GOTO | LABEL) =>
            {
                Ok(Some(
                    self.array_elements(&self.expr_get(&args[0], K_CHILDREN)?)?[0].clone(),
                ))
            }
            "get_Finally" | "get_Fault"
                if result_name == EXPR && self.expr_kind(&args[0])? == TRY =>
            {
                Ok(Some(
                    self.array_elements(&self.expr_get(&args[0], K_CHILDREN)?)?
                        [if name == "get_Finally" { 1 } else { 2 }]
                    .clone(),
                ))
            }
            "get_Handlers"
                if result_name == "System.Collections.ObjectModel.ReadOnlyCollection`1"
                    && result.generic_args
                        == [self.builtin_type("System.Linq.Expressions.CatchBlock")] =>
            {
                self.expr_readonly(
                    &args[0],
                    K_HANDLERS,
                    K_READONLY_HANDLERS,
                    "System.Linq.Expressions.CatchBlock",
                )
                .map(Some)
                .map_err(Into::into)
            }
            "get_ReturnType"
                if result_name == "System.Type" && self.expr_kind(&args[0])? == LAMBDA =>
            {
                let ty = self.expr_type(&args[0], "lambda")?;
                let (_, result) = self.reflection_delegate_signature(&ty)?;
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(result.into()))?,
                )))
            }
            _ => Err(expression_unsupported(e)),
        }
    }
}
