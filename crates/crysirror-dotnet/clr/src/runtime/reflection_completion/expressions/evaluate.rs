use super::*;
use crate::runtime::numeric;

#[derive(Debug)]
pub(super) enum EvalError {
    Trap(Trap),
    Unwind {
        error: Trap,
        cleanups: Vec<super::control::PendingCleanup>,
    },
    Jump {
        target: Value,
        value: Value,
    },
}
impl From<Trap> for EvalError {
    fn from(value: Trap) -> Self {
        Self::Trap(value)
    }
}
impl From<Error> for EvalError {
    fn from(value: Error) -> Self {
        Self::Trap(value.into())
    }
}
pub(super) type EvalResult<T> = std::result::Result<T, EvalError>;

pub(super) enum Place {
    Address(ManagedByRef),
    Property {
        receiver: Value,
        method: MethodHandle,
    },
}

impl Runtime {
    pub(super) fn expr_interpret_mode(&self, environment: &Value) -> Result<bool> {
        if matches!(environment, Value::Null) {
            return Ok(false);
        }
        Ok(self.expr_get(environment, K_INTERPRET)?.as_i32()? != 0)
    }
    pub(super) fn expr_depth(&self, depth: usize) -> Result<()> {
        if depth >= self.config.max_frames.min(256) {
            Err(Error::ResourceLimit(
                "expression evaluation depth exceeded".into(),
            ))
        } else {
            Ok(())
        }
    }

    pub(super) fn expr_validate_scope(
        &mut self,
        node: &Value,
        bound: &HashSet<ObjectRef>,
        depth: usize,
    ) -> VmResult<()> {
        self.expr_validate_scope_inner(node, bound, &HashSet::default(), depth)
    }

    pub(super) fn expr_validate_scope_inner(
        &mut self,
        node: &Value,
        bound: &HashSet<ObjectRef>,
        forbidden: &HashSet<ObjectRef>,
        depth: usize,
    ) -> VmResult<()> {
        self.expr_depth(depth)?;
        self.expr_work(1)?;
        if matches!(node, Value::Null) {
            return Ok(());
        }
        let kind = self.expr_kind(node)?;
        if matches!(kind, MEMBER_INIT | LIST_INIT) {
            self.expr_validate_initializer(node, depth + 1)?;
            for child in self.expr_initializer_expressions(node)? {
                self.expr_validate_scope_inner(&child, bound, forbidden, depth + 1)?;
            }
            return Ok(());
        }
        if kind == PARAMETER {
            let key = node.as_object()?;
            if !bound.contains(&key) || forbidden.contains(&key) {
                return Err(self.expr_error(
                    "System.InvalidOperationException",
                    "variable is not defined in a compatible lexical scope",
                    None,
                ));
            }
            return Ok(());
        }
        let mut local = bound.clone();
        let mut captured_byref = forbidden.clone();
        if matches!(kind, BLOCK | LAMBDA) {
            if kind == LAMBDA {
                for key in bound {
                    if self.expr_get(&Value::Object(*key), K_FLAGS)?.as_i32()? != 0 {
                        captured_byref.insert(*key);
                    }
                }
            }
            for parameter in self.array_elements(&self.expr_get(node, K_PARAMETERS)?)? {
                let key = parameter.as_object()?;
                local.insert(key);
                captured_byref.remove(&key);
            }
        }
        if matches!(kind, CALL | MEMBER_ACCESS | INVOKE | INDEX) {
            let instance = self.expr_get(node, K_VALUE)?;
            if !matches!(instance, Value::Null) {
                self.expr_validate_scope_inner(&instance, &local, &captured_byref, depth + 1)?;
            }
        }
        if kind == TRY {
            for handler in self.array_elements(&self.expr_get(node, K_HANDLERS)?)? {
                let mut caught = local.clone();
                let variable = self.expr_get(&handler, K_VALUE)?;
                if !matches!(variable, Value::Null) {
                    caught.insert(variable.as_object()?);
                }
                for child in self.array_elements(&self.expr_get(&handler, K_CHILDREN)?)? {
                    self.expr_validate_scope_inner(&child, &caught, &captured_byref, depth + 1)?;
                }
            }
        }
        for child in self.array_elements(&self.expr_get(node, K_CHILDREN)?)? {
            self.expr_validate_scope_inner(&child, &local, &captured_byref, depth + 1)?;
        }
        Ok(())
    }

    pub(super) fn expr_environment(
        &mut self,
        parent: Value,
        parameters: &[Value],
        values: &[Value],
    ) -> VmResult<Value> {
        if parameters.len() != values.len() {
            return Err(invalid("expression environment arity").into());
        }
        let interpret = self.expr_interpret_mode(&parent)?;
        let mut fields = vec![
            (K_ENVIRONMENT, parent),
            (K_INTERPRET, Value::I32(i32::from(interpret))),
        ];
        let parameters_array = self.expr_array(PARAM, parameters.to_vec())?;
        self.transient_roots.push(parameters_array.clone());
        fields.push((K_PARAMETERS, parameters_array));
        for (index, (parameter, value)) in parameters.iter().zip(values).enumerate() {
            if index >= 65536 {
                return Err(
                    Error::ResourceLimit("expression variable count exceeded".into()).into(),
                );
            }
            let ty = self.expr_type(parameter, "parameter")?;
            let byref = self.expr_get(parameter, K_FLAGS)?.as_i32()? != 0;
            let address = if byref {
                let Value::ByRef(address) = value else {
                    return Err(invalid("expression byref parameter requires an address").into());
                };
                self.read_byref(address)?;
                address.clone()
            } else {
                let array = self.make_array(ty, vec![value.clone()])?;
                self.transient_roots.push(Value::Object(array));
                ManagedByRef::ArrayElement { array, index: 0 }
            };
            fields.push((K_CELL_BASE + index as u32, Value::ByRef(address)));
        }
        self.expr_allocate("UnityClr.ExpressionEnvironment", &[], fields)
            .map_err(Into::into)
    }

    pub(super) fn expr_lookup(
        &mut self,
        parameter: &Value,
        environment: &Value,
    ) -> VmResult<ManagedByRef> {
        let mut at = environment.clone();
        let mut visited = HashSet::default();
        while !matches!(at, Value::Null) {
            self.expr_work(1)?;
            if !visited.insert(at.as_object()?) {
                return Err(invalid("cyclic expression environment").into());
            }
            let parameters = self.array_elements(&self.expr_get(&at, K_PARAMETERS)?)?;
            if let Some(index) = parameters.iter().position(|value| value == parameter) {
                let Value::ByRef(address) = self.expr_get(&at, K_CELL_BASE + index as u32)? else {
                    return Err(invalid("expression cell has no address").into());
                };
                return Ok(address);
            }
            at = self.expr_get(&at, K_ENVIRONMENT)?;
        }
        Err(self.expr_error(
            "System.InvalidOperationException",
            "unbound expression variable",
            None,
        ))
    }

    pub(super) fn expr_invoke(
        &mut self,
        closure: &Value,
        arguments: &[Value],
    ) -> VmResult<Option<Value>> {
        let graph = self.expr_get(closure, K_GRAPH)?;
        let parent = self.expr_get(closure, K_ENVIRONMENT)?;
        let parameters = self.array_elements(&self.expr_get(&graph, K_PARAMETERS)?)?;
        let environment = self.expr_environment(parent, &parameters, arguments)?;
        self.transient_roots.push(environment.clone());
        self.expr_put(
            &environment,
            K_INTERPRET,
            self.expr_get(closure, K_INTERPRET)?,
        )?;
        let body = self
            .array_elements(&self.expr_get(&graph, K_CHILDREN)?)?
            .into_iter()
            .next()
            .ok_or_else(|| invalid("lambda body absent"))?;
        let capacity = if self.expr_interpret_mode(&environment)? {
            self.expr_profile_peak(&body, false, 0)?
                .map(|value| i32::try_from(value).map(Value::I32)
                    .map_err(|_| Error::ResourceLimit("interpreted expression stack layout".into())))
                .transpose()?
                .unwrap_or(Value::Null)
        } else { Value::Null };
        self.expr_put(&environment, K_PROFILE_STACK, capacity)?;
        self.expr_put(&environment, K_PROFILE_PENDING, Value::I32(0))?;
        let outcome = self.expr_eval(&body, &environment, 0);
        let result = self.expr_finish_execution(outcome)?;
        let delegate = self.expr_type(&graph, "lambda")?;
        let (_, returned) = self.reflection_delegate_signature(&delegate)?;
        if returned == TypeHandle::builtin(1) {
            Ok(None)
        } else {
            Ok(Some(result))
        }
    }

    pub(super) fn expr_eval(
        &mut self,
        node: &Value,
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Value> {
        self.expr_depth(depth)?;
        // Count across compiled-delegate re-entry as well as ordinary child
        // nodes. Resetting a local depth at each Invoke would allow recursive
        // interpreted delegates to exhaust the Rust stack before any VM limit.
        let state = self.reflection_interpreted_enter()?;
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([node.clone(), environment.clone()]);
        let result = (|| {
            self.expr_work(1)?;
            self.expr_eval_inner(node, environment, depth)
        })();
        self.transient_roots.truncate(mark);
        self.reflection_interpreted_exit(state);
        result
    }

    pub(super) fn expr_eval_inner(
        &mut self,
        node: &Value,
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Value> {
        let kind = self.expr_kind(node)?;
        let ty = self.expr_type(node, "expression")?;
        let children = self.array_elements(&self.expr_get(node, K_CHILDREN)?)?;
        match kind {
            CONSTANT => {
                let value = self.expr_get(node, K_VALUE)?;
                if self.is_value_type(&ty)? {
                    self.unbox_for_type(value, &ty).map_err(Into::into)
                } else {
                    Ok(value)
                }
            }
            DEFAULT => {
                if ty == TypeHandle::builtin(1) {
                    Ok(Value::Null)
                } else {
                    self.default_value(&ty).map_err(Into::into)
                }
            }
            PARAMETER => {
                let address = self.expr_lookup(node, environment)?;
                self.read_byref(&address).map_err(Into::into)
            }
            LAMBDA => {
                let mode = self.expr_interpret_mode(environment)?;
                self.expr_compile(node, environment.clone(), mode)
                    .map_err(Into::into)
            }
            BLOCK => {
                let parameters = self.array_elements(&self.expr_get(node, K_PARAMETERS)?)?;
                let mut values = Vec::new();
                for parameter in &parameters {
                    let ty = self.expr_type(parameter, "variable")?;
                    values.push(self.default_value(&ty)?);
                }
                let local = self.expr_environment(environment.clone(), &parameters, &values)?;
                self.transient_roots.push(local.clone());
                let mut value = Value::Null;
                let mut position = 0;
                while position < children.len() {
                    match self.expr_eval(&children[position], &local, depth + 1) {
                        Ok(result) => {
                            value = result;
                            position += 1;
                        }
                        Err(EvalError::Jump {
                            target,
                            value: jumped,
                        }) => {
                            let mut destination = None;
                            for (index, child) in children.iter().enumerate() {
                                if self.expr_kind(child)? == LABEL
                                    && self.expr_get(child, K_LABEL)? == target
                                {
                                    destination = Some(index);
                                    break;
                                }
                            }
                            if let Some(index) = destination {
                                value = jumped;
                                position = index + 1;
                            } else {
                                return Err(EvalError::Jump {
                                    target,
                                    value: jumped,
                                });
                            }
                        }
                        Err(error) => return Err(error),
                    }
                }
                if ty == TypeHandle::builtin(1) {
                    Ok(Value::Null)
                } else {
                    Ok(value)
                }
            }
            GOTO => {
                let target = self.expr_get(node, K_LABEL)?;
                let value = if matches!(children[0], Value::Null) {
                    Value::Null
                } else {
                    self.expr_eval(&children[0], environment, depth + 1)?
                };
                Err(EvalError::Jump { target, value })
            }
            LABEL => {
                if matches!(children[0], Value::Null) {
                    Ok(Value::Null)
                } else {
                    self.expr_eval(&children[0], environment, depth + 1)
                }
            }
            LOOP => self.expr_eval_loop(node, environment, depth + 1),
            TRY => self.expr_eval_try(node, environment, depth + 1),
            MEMBER_INIT | LIST_INIT => self.expr_eval_initializer(node, environment, depth + 1),
            CONDITIONAL => {
                let test = self
                    .expr_eval(&children[0], environment, depth + 1)?
                    .as_i32()?
                    != 0;
                let result =
                    self.expr_eval(&children[if test { 1 } else { 2 }], environment, depth + 1)?;
                Ok(if ty == TypeHandle::builtin(1) {
                    Value::Null
                } else {
                    result
                })
            }
            ASSIGN => {
                // Evaluate receiver/index before the right hand side, retain
                // the resulting location through every callback and GC.
                let place = self.expr_place(&children[0], environment, depth + 1)?;
                let value = self.expr_eval(&children[1], environment, depth + 1)?;
                self.transient_roots.push(value.clone());
                match place {
                    Place::Address(address) => {
                        if let ManagedByRef::ArrayElement { array, .. } = &address {
                            let element = match self.heap.get(*array)? {
                                ObjectData::Array { element_type, .. } => element_type.clone(),
                                _ => return Err(invalid("expression array location").into()),
                            };
                            if !self.value_fits(&value, &element)? {
                                return Err(managed(
                                    if self.expr_interpret_mode(environment)? {
                                        "System.InvalidCastException"
                                    } else {
                                        "System.ArrayTypeMismatchException"
                                    },
                                    "expression array assignment",
                                )
                                .into());
                            }
                        }
                        self.write_byref(&address, value.clone())?;
                    }
                    Place::Property { receiver, method } => {
                        self.expr_execute_method(&method, receiver, vec![value.clone()])?;
                    }
                }
                Ok(value)
            }
            MEMBER_ACCESS => self.expr_read_member(node, environment, depth + 1),
            CALL | NEW => {
                let member = self.expr_get(node, K_MEMBER)?;
                if kind == NEW && matches!(member, Value::Null) {
                    return self.default_value(&ty).map_err(Into::into);
                }
                let method = self.reflection_member_method(&member)?;
                let definition = self.reflection_method_definition(&method)?;
                let mut receiver = if kind != NEW && definition.signature.has_this {
                    let instance = self.expr_get(node, K_VALUE)?;
                    self.expr_receiver(&instance, environment, depth + 1)?
                } else {
                    Value::Null
                };
                self.transient_roots.push(receiver.clone());
                let parameters = definition
                    .signature
                    .params
                    .iter()
                    .map(|s| {
                        self.resolve_sig(method.assembly, s, &method.type_args, &method.method_args)
                    })
                    .collect::<Result<Vec<_>>>()?;
                let arguments =
                    self.expr_eval_arguments(&children, &parameters, environment, depth + 1)?;
                if kind == NEW {
                    // As with IL newobj, evaluate and root all arguments before
                    // running the initializer or publishing a finalizable object.
                    self.ensure_method_initialized(&ty, &definition)?;
                    receiver = if self.is_value_type(&ty)? {
                        let value = self.default_value(&ty)?;
                        let array = self.make_array(ty.clone(), vec![value])?;
                        Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 })
                    } else {
                        Value::Object(self.new_object(&ty)?)
                    };
                    self.transient_roots.push(receiver.clone());
                }
                let result = self.expr_execute_method(&method, receiver.clone(), arguments)?;
                if kind == NEW {
                    self.deref(&receiver).map_err(Into::into)
                } else {
                    Ok(result.unwrap_or(Value::Null))
                }
            }
            INVOKE => {
                let expression = self.expr_get(node, K_VALUE)?;
                let mut delegate = self.expr_eval(&expression, environment, depth + 1)?;
                self.transient_roots.push(delegate.clone());
                if self.expr_kind(&delegate).ok() == Some(LAMBDA) {
                    delegate = self.expr_compile(&delegate, Value::Null, false)?;
                    self.transient_roots.push(delegate.clone());
                }
                let invocations = match self.heap.get(delegate.as_object()?)? {
                    ObjectData::Delegate { invocations, .. } => invocations.clone(),
                    _ => return Err(invalid("expression invocation requires a delegate").into()),
                };
                let delegate_type = self.value_type(&delegate)?;
                let (parameters, _) = self.reflection_delegate_signature(&delegate_type)?;
                let arguments =
                    self.expr_eval_arguments(&children, &parameters, environment, depth + 1)?;
                let profile = if parameters.is_empty() && ty == TypeHandle::builtin(1) {
                    self.expr_profile_enter_invoke(environment)?
                } else { None };
                let outcome = (|| -> VmResult<Option<Value>> {
                    let mut value = None;
                    for invocation in invocations {
                        let (target, values) = self.reflection_delegate_target(&invocation, &arguments)?;
                        value = self.invoke_target(target, values)?;
                    }
                    Ok(value)
                })().map_err(|error| self.prepare_unwind(error));
                self.expr_profile_leave_invoke(profile)?;
                let value = outcome?;
                Ok(value.unwrap_or(Value::Null))
            }
            NEW_ARRAY_INIT | NEW_ARRAY_BOUNDS => {
                let Some((element, shape)) = self.compound_elements.get(&ty).cloned() else {
                    return Err(invalid("new-array type").into());
                };
                let mut values = Vec::new();
                for child in children {
                    let value = self.expr_eval(&child, environment, depth + 1)?;
                    self.transient_roots.push(value.clone());
                    values.push(value);
                }
                if kind == NEW_ARRAY_INIT {
                    return Ok(Value::Object(self.make_array(element, values)?));
                }
                let mut lengths = Vec::new();
                let mut count = 1usize;
                for value in values {
                    let length = match value {
                        Value::I32(n) => i64::from(n),
                        Value::I64(n) => n,
                        _ => return Err(invalid("array bound storage").into()),
                    };
                    let length = usize::try_from(length).map_err(|_| {
                        managed("System.OverflowException", "negative array dimension")
                    })?;
                    count = count.checked_mul(length).ok_or_else(|| {
                        managed("System.OutOfMemoryException", "array dimension overflow")
                    })?;
                    lengths.push(length);
                }
                self.expr_work(count)?;
                let initial = self.default_value(&element)?;
                self.heap.check_array_allocation_for_type(
                    &element,
                    count,
                    lengths.len(),
                    &initial,
                )?;
                let mut elements = Vec::new();
                elements.try_reserve_exact(count).map_err(|_| {
                    managed("System.OutOfMemoryException", "expression array allocation")
                })?;
                elements.resize(count, initial);
                if shape == CompoundTypeKind::Vector {
                    Ok(Value::Object(self.make_array(element, elements)?))
                } else {
                    Ok(Value::Object(self.heap.allocate(ObjectData::Array {
                        element_type: element,
                        lower_bounds: vec![0; lengths.len()],
                        lengths,
                        elements: elements.into(),
                    })?))
                }
            }
            TYPE_IS | TYPE_EQUAL => {
                let value = self.expr_eval(&children[0], environment, depth + 1)?;
                let Value::Token(RuntimeToken::Type(target)) =
                    self.expr_get(node, K_TARGET_TYPE)?
                else {
                    return Err(invalid("type-test operand").into());
                };
                let source = self.expr_type(&children[0], "expression")?;
                let value = if self.nullable_inner(&source)?.is_some() {
                    let (has, value) = self.nullable_parts(&value)?;
                    if has {
                        value
                    } else {
                        Value::Null
                    }
                } else {
                    value
                };
                let matches = if matches!(value, Value::Null) {
                    false
                } else {
                    let actual = if self.is_value_type(&source)? {
                        self.nullable_inner(&source)?.unwrap_or(source)
                    } else {
                        self.value_type(&value)?
                    };
                    if kind == TYPE_EQUAL {
                        actual == std::sync::Arc::unwrap_or_clone(target)
                    } else {
                        self.type_assignable(&actual, &target)?
                    }
                };
                Ok(Value::I32(i32::from(matches)))
            }
            ARRAY_INDEX | INDEX => {
                let Place::Address(address) = self.expr_place(node, environment, depth + 1)? else {
                    unreachable!()
                };
                self.read_byref(&address).map_err(Into::into)
            }
            ADD
            | ADD_CHECKED
            | SUBTRACT
            | SUBTRACT_CHECKED
            | MULTIPLY
            | MULTIPLY_CHECKED
            | DIVIDE
            | MODULO
            | AND
            | OR
            | EXCLUSIVE_OR
            | AND_ALSO
            | OR_ELSE
            | LEFT_SHIFT
            | RIGHT_SHIFT
            | EQUAL
            | NOT_EQUAL
            | LESS_THAN
            | LESS_THAN_OR_EQUAL
            | GREATER_THAN
            | GREATER_THAN_OR_EQUAL
            | COALESCE => self.expr_eval_binary(node, &children, environment, depth + 1),
            CONVERT | CONVERT_CHECKED | TYPE_AS | UNBOX | ARRAY_LENGTH | NEGATE
            | NEGATE_CHECKED | UNARY_PLUS | NOT | ONES_COMPLEMENT | IS_TRUE | IS_FALSE
            | INCREMENT | DECREMENT | THROW => {
                self.expr_eval_unary(node, &children[0], environment, depth + 1)
            }
            _ => Err(Error::Unsupported(format!("expression execution node {kind}")).into()),
        }
    }

    pub(super) fn expr_eval_arguments(
        &mut self,
        children: &[Value],
        parameters: &[TypeHandle],
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Vec<Value>> {
        let mut values = Vec::new();
        for (child, expected) in children.iter().zip(parameters) {
            let value = if let Some((inner, CompoundTypeKind::ByRef)) =
                self.compound_elements.get(expected).cloned()
            {
                if matches!(self.expr_kind(child)?, PARAMETER | INDEX)
                    || self.expr_kind(child)? == MEMBER_ACCESS
                        && self.expr_get(child, K_FLAGS)?.as_i32()? == 0
                {
                    let Place::Address(address) = self.expr_place(child, environment, depth)?
                    else {
                        unreachable!()
                    };
                    if let ManagedByRef::ArrayElement { array, .. } = &address {
                        if !matches!(self.heap.get(*array)?, ObjectData::Array { element_type, .. } if element_type == &inner)
                        {
                            return Err(managed(
                                if self.expr_interpret_mode(environment)? {
                                    "System.InvalidCastException"
                                } else {
                                    "System.ArrayTypeMismatchException"
                                },
                                "expression array byref covariance",
                            )
                            .into());
                        }
                    }
                    Value::ByRef(address)
                } else {
                    let value = self.expr_eval(child, environment, depth)?;
                    let array = self.make_array(inner, vec![value])?;
                    Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 })
                }
            } else {
                self.expr_eval(child, environment, depth)?
            };
            self.transient_roots.push(value.clone());
            values.push(value);
        }
        Ok(values)
    }

    pub(super) fn expr_receiver(
        &mut self,
        expression: &Value,
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Value> {
        let ty = self.expr_type(expression, "instance")?;
        if self.is_value_type(&ty)? {
            let kind = self.expr_kind(expression)?;
            if matches!(kind, PARAMETER | INDEX)
                || kind == MEMBER_ACCESS && self.expr_get(expression, K_FLAGS)?.as_i32()? == 0
            {
                if let Place::Address(address) = self.expr_place(expression, environment, depth)? {
                    return Ok(Value::ByRef(address));
                }
            }
            let value = self.expr_eval(expression, environment, depth)?;
            let array = self.make_array(ty, vec![value])?;
            Ok(Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 }))
        } else {
            self.expr_eval(expression, environment, depth)
        }
    }

    pub(super) fn expr_execute_method(
        &mut self,
        method: &MethodHandle,
        receiver: Value,
        arguments: Vec<Value>,
    ) -> VmResult<Option<Value>> {
        let definition = self.reflection_method_definition(method)?;
        let mut target = self.reflection_call_target(method, &definition);
        let mut values = arguments;
        if definition.signature.has_this {
            if matches!(receiver, Value::Null) {
                return Err(
                    managed("System.NullReferenceException", "null expression receiver").into(),
                );
            }
            if definition.flags & 0x40 != 0 {
                target = self.virtual_target(target, &receiver)?;
            }
            values.insert(0, receiver);
        }
        self.invoke_target(target, values)
    }

    pub(super) fn expr_place(
        &mut self,
        node: &Value,
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Place> {
        self.expr_depth(depth)?;
        let place = match self.expr_kind(node)? {
            PARAMETER => Place::Address(self.expr_lookup(node, environment)?),
            INDEX => {
                let array_expression = self.expr_get(node, K_VALUE)?;
                let array = self.expr_eval(&array_expression, environment, depth + 1)?;
                self.transient_roots.push(array.clone());
                let mut indexes = Vec::new();
                for child in self.array_elements(&self.expr_get(node, K_CHILDREN)?)? {
                    indexes.push(self.expr_eval(&child, environment, depth + 1)?.as_i32()?);
                }
                let object = array.as_object()?;
                let ObjectData::Array {
                    lengths,
                    lower_bounds,
                    ..
                } = self.heap.get(object)?
                else {
                    return Err(invalid("index expression array receiver").into());
                };
                if indexes.len() != lengths.len() {
                    return Err(invalid("index expression rank").into());
                }
                let mut offset = 0usize;
                for ((index, length), lower) in indexes.iter().zip(lengths).zip(lower_bounds) {
                    let relative = i128::from(*index) - *lower as i128;
                    if relative < 0 || relative as u128 >= *length as u128 {
                        return Err(managed(
                            "System.IndexOutOfRangeException",
                            "expression array index",
                        )
                        .into());
                    }
                    offset = offset
                        .checked_mul(*length)
                        .and_then(|n| n.checked_add(relative as usize))
                        .ok_or_else(|| invalid("array offset overflow"))?;
                }
                Place::Address(ManagedByRef::ArrayElement {
                    array: object,
                    index: offset,
                })
            }
            ARRAY_INDEX => {
                let children = self.array_elements(&self.expr_get(node, K_CHILDREN)?)?;
                let array = self.expr_eval(&children[0], environment, depth + 1)?;
                self.transient_roots.push(array.clone());
                let index = self
                    .expr_eval(&children[1], environment, depth + 1)?
                    .as_i32()? as usize;
                let object = array.as_object()?;
                match self.heap.get(object)? {
                    ObjectData::Array { elements, .. } if index < elements.len() => {}
                    ObjectData::Array { .. } => {
                        return Err(managed(
                            "System.IndexOutOfRangeException",
                            "expression array index",
                        )
                        .into())
                    }
                    _ => return Err(invalid("expression array index receiver").into()),
                }
                Place::Address(ManagedByRef::ArrayElement {
                    array: object,
                    index,
                })
            }
            MEMBER_ACCESS => {
                let member = self.expr_get(node, K_MEMBER)?;
                let expression = self.expr_get(node, K_VALUE)?;
                let receiver = if matches!(expression, Value::Null) {
                    Value::Null
                } else {
                    self.expr_receiver(&expression, environment, depth + 1)?
                };
                self.transient_roots.push(receiver.clone());
                if self.expr_get(node, K_FLAGS)?.as_i32()? != 0 {
                    let (owner, definition) = self.reflection_property_descriptor(&member)?;
                    let token = definition
                        .setter
                        .ok_or_else(|| argument("property has no setter"))?;
                    Place::Property {
                        receiver,
                        method: MethodHandle {
                            assembly: owner.assembly,
                            token,
                            type_args: (owner.generic_args).into(),
                            method_args: (Vec::new()).into(),
                        },
                    }
                } else {
                    let RuntimeToken::Field(field) = self.reflected_token(&member)? else {
                        return Err(invalid("field expression descriptor").into());
                    };
                    let flags = self.assembly(field.assembly)?.field(field.token)?.flags;
                    let address = if flags & 0x10 != 0 {
                        self.static_field_address(&field)?
                    } else {
                        match receiver {
                            Value::Object(object) => ManagedByRef::Field { object, field },
                            Value::ByRef(parent) => ManagedByRef::StructField {
                                parent: Box::new(parent),
                                field,
                            },
                            Value::Null => {
                                return Err(managed(
                                    "System.NullReferenceException",
                                    "null expression field receiver",
                                )
                                .into())
                            }
                            _ => return Err(invalid("expression field receiver").into()),
                        }
                    };
                    Place::Address(address)
                }
            }
            _ => return Err(invalid("expression has no writable location").into()),
        };
        match &place {
            Place::Address(address) => self.transient_roots.push(Value::ByRef(address.clone())),
            Place::Property { receiver, .. } => self.transient_roots.push(receiver.clone()),
        }
        Ok(place)
    }

    pub(super) fn expr_read_member(
        &mut self,
        node: &Value,
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Value> {
        let member = self.expr_get(node, K_MEMBER)?;
        let expression = self.expr_get(node, K_VALUE)?;
        let receiver = if matches!(expression, Value::Null) {
            Value::Null
        } else {
            self.expr_receiver(&expression, environment, depth + 1)?
        };
        self.transient_roots.push(receiver.clone());
        if self.expr_get(node, K_FLAGS)?.as_i32()? != 0 {
            let (owner, property) = self.reflection_property_descriptor(&member)?;
            let method = MethodHandle {
                assembly: owner.assembly,
                token: property
                    .getter
                    .ok_or_else(|| argument("property has no getter"))?,
                type_args: (owner.generic_args).into(),
                method_args: (Vec::new()).into(),
            };
            return Ok(self
                .expr_execute_method(&method, receiver, Vec::new())?
                .ok_or_else(|| invalid("property getter returns void"))?);
        }
        let RuntimeToken::Field(field) = self.reflected_token(&member)? else {
            return Err(invalid("field expression descriptor").into());
        };
        let definition = self.assembly(field.assembly)?.field(field.token)?.clone();
        if definition.flags & 0x40 != 0 {
            return self
                .constant_value(
                    definition
                        .constant
                        .ok_or_else(|| invalid("literal field has no constant"))?,
                )
                .map_err(Into::into);
        }
        if definition.flags & 0x10 != 0 {
            return self.read_static_field(&field).map_err(Into::into);
        }
        match self.deref(&receiver)? {
            Value::Struct(value) => value
                .fields
                .get(&field)
                .cloned()
                .ok_or_else(|| invalid("struct expression field missing").into()),
            Value::Object(object) => self
                .read_byref(&ManagedByRef::Field { object, field })
                .map_err(Into::into),
            Value::Null => Err(managed(
                "System.NullReferenceException",
                "null expression field receiver",
            )
            .into()),
            _ => Err(invalid("expression field receiver").into()),
        }
    }

    pub(super) fn expr_eval_binary(
        &mut self,
        node: &Value,
        children: &[Value],
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Value> {
        let kind = self.expr_kind(node)?;
        let target = self.expr_type(node, "expression")?;
        let left_type = self.expr_type(&children[0], "left")?;
        let right_type = self.expr_type(&children[1], "right")?;
        let left = self.expr_eval(&children[0], environment, depth)?;
        self.transient_roots.push(left.clone());
        let (left_has, left_raw) = if self.nullable_inner(&left_type)?.is_some() {
            self.nullable_parts(&left)?
        } else {
            (!matches!(left, Value::Null), left.clone())
        };
        if kind == COALESCE {
            if left_has {
                return Ok(if target == left_type { left } else { left_raw });
            }
            return self.expr_eval(&children[1], environment, depth);
        }
        if matches!(kind, AND_ALSO | OR_ELSE)
            && left_has
            && (left_raw.as_i32()? != 0) == (kind == OR_ELSE)
        {
            return Ok(left);
        }
        let right = self.expr_eval(&children[1], environment, depth)?;
        self.transient_roots.push(right.clone());
        let (right_has, right_raw) = if self.nullable_inner(&right_type)?.is_some() {
            self.nullable_parts(&right)?
        } else {
            (!matches!(right, Value::Null), right.clone())
        };
        let lifted = self.expr_get(node, K_FLAGS)?.as_i32()? & 1 != 0;
        if lifted && (!left_has || !right_has) {
            let inner = self
                .nullable_inner(&left_type)?
                .unwrap_or(left_type.clone());
            if inner == TypeHandle::builtin(2) && matches!(kind, AND | AND_ALSO | OR | OR_ELSE) {
                let decisive = matches!(kind, OR | OR_ELSE);
                if left_has && (left_raw.as_i32()? != 0) == decisive
                    || right_has && (right_raw.as_i32()? != 0) == decisive
                {
                    return self
                        .nullable_value(&target, Some(Value::I32(i32::from(decisive))))
                        .map_err(Into::into);
                }
            }
            if self.nullable_inner(&target)?.is_some() {
                return self.nullable_value(&target, None).map_err(Into::into);
            }
            return Ok(Value::I32(i32::from(match kind {
                EQUAL => left_has == right_has,
                NOT_EQUAL => left_has != right_has,
                _ => false,
            })));
        }
        let method = self.expr_get(node, K_MEMBER)?;
        let value = if !matches!(method, Value::Null) {
            let handle = self.reflection_member_method(&method)?;
            self.expr_execute_method(&handle, Value::Null, vec![left_raw, right_raw])?
                .ok_or_else(|| invalid("binary expression operator returned void"))?
        } else {
            let inner = self.nullable_inner(&left_type)?.unwrap_or(left_type);
            let unsigned = inner.is_builtin() && matches!(inner.token, 5 | 7 | 9 | 11 | 25);
            let comparison = matches!(
                kind,
                EQUAL
                    | NOT_EQUAL
                    | LESS_THAN
                    | LESS_THAN_OR_EQUAL
                    | GREATER_THAN
                    | GREATER_THAN_OR_EQUAL
            );
            if comparison {
                let equal = if matches!(kind, EQUAL | NOT_EQUAL) {
                    numeric::compare(0xfe01, &left_raw, &right_raw)?
                } else if matches!(kind, LESS_THAN | LESS_THAN_OR_EQUAL) {
                    numeric::compare(
                        if unsigned { 0xfe05 } else { 0xfe04 },
                        &left_raw,
                        &right_raw,
                    )?
                } else {
                    numeric::compare(
                        if unsigned { 0xfe03 } else { 0xfe02 },
                        &left_raw,
                        &right_raw,
                    )?
                };
                Value::I32(i32::from(if kind == NOT_EQUAL {
                    !equal
                } else if matches!(kind, LESS_THAN_OR_EQUAL | GREATER_THAN_OR_EQUAL) {
                    equal || numeric::compare(0xfe01, &left_raw, &right_raw)?
                } else {
                    equal
                }))
            } else {
                let op = match kind {
                    ADD => 0x58,
                    ADD_CHECKED if matches!(inner.token, 12 | 13) => 0x58,
                    ADD_CHECKED => {
                        if unsigned {
                            0xd7
                        } else {
                            0xd6
                        }
                    }
                    SUBTRACT => 0x59,
                    SUBTRACT_CHECKED if matches!(inner.token, 12 | 13) => 0x59,
                    SUBTRACT_CHECKED => {
                        if unsigned {
                            0xdb
                        } else {
                            0xda
                        }
                    }
                    MULTIPLY => 0x5a,
                    MULTIPLY_CHECKED if matches!(inner.token, 12 | 13) => 0x5a,
                    MULTIPLY_CHECKED => {
                        if unsigned {
                            0xd9
                        } else {
                            0xd8
                        }
                    }
                    DIVIDE => {
                        if unsigned {
                            0x5c
                        } else {
                            0x5b
                        }
                    }
                    MODULO => {
                        if unsigned {
                            0x5e
                        } else {
                            0x5d
                        }
                    }
                    AND | AND_ALSO => 0x5f,
                    OR | OR_ELSE => 0x60,
                    EXCLUSIVE_OR => 0x61,
                    LEFT_SHIFT => 0x62,
                    RIGHT_SHIFT => {
                        if unsigned {
                            0x64
                        } else {
                            0x63
                        }
                    }
                    _ => return Err(invalid("binary expression opcode").into()),
                };
                let value = numeric::binary(op, left_raw, right_raw)?;
                self.expr_numeric_convert(
                    value,
                    &inner,
                    &inner,
                    matches!(kind, ADD_CHECKED | SUBTRACT_CHECKED | MULTIPLY_CHECKED),
                )?
            }
        };
        if self.nullable_inner(&target)?.is_some() {
            self.nullable_value(&target, Some(value))
                .map_err(Into::into)
        } else {
            Ok(value)
        }
    }

    pub(super) fn expr_numeric_convert(
        &mut self,
        mut value: Value,
        source: &TypeHandle,
        target: &TypeHandle,
        checked: bool,
    ) -> Result<Value> {
        let source = self
            .enum_storage_type(source)?
            .unwrap_or_else(|| source.clone());
        let target = self
            .enum_storage_type(target)?
            .unwrap_or_else(|| target.clone());
        let unsigned = matches!(source.token, 3 | 5 | 7 | 9 | 11 | 25);
        if matches!(target.token, 12 | 13) && unsigned {
            value = numeric::convert(0x76, value)?;
        }
        let op = if checked && !matches!(target.token, 12 | 13) {
            match (target.token, unsigned) {
                (4, false) => 0xb3,
                (5, false) => 0xb4,
                (6, false) => 0xb5,
                (3 | 7, false) => 0xb6,
                (8, false) => 0xb7,
                (9, false) => 0xb8,
                (10, false) => 0xb9,
                (11, false) => 0xba,
                (24, false) => 0xd4,
                (25, false) => 0xd5,
                (4, true) => 0x82,
                (5, true) => 0x86,
                (6, true) => 0x83,
                (3 | 7, true) => 0x87,
                (8, true) => 0x84,
                (9, true) => 0x88,
                (10, true) => 0x85,
                (11, true) => 0x89,
                (24, true) => 0x8a,
                (25, true) => 0x8b,
                (2, _) => return Ok(value),
                _ => return Err(invalid("expression checked conversion type")),
            }
        } else {
            match target.token {
                2 => return Ok(value),
                3 | 7 => 0xd1,
                4 => 0x67,
                5 => 0xd2,
                6 => 0x68,
                8 => 0x69,
                9 => 0x6d,
                10 => {
                    if unsigned {
                        0x6e
                    } else {
                        0x6a
                    }
                }
                11 => 0x6e,
                12 => 0x6b,
                13 => 0x6c,
                24 => 0xd3,
                25 => 0xe0,
                _ => return Err(invalid("expression numeric conversion type")),
            }
        };
        numeric::convert(op, value)
    }

    pub(super) fn expr_convert_value(
        &mut self,
        value: Value,
        source: &TypeHandle,
        target: &TypeHandle,
        checked: bool,
    ) -> VmResult<Value> {
        if source == target {
            return Ok(value);
        }
        let source_inner = self.nullable_inner(source)?;
        let target_inner = self.nullable_inner(target)?;
        let (has, raw) = if source_inner.is_some() {
            self.nullable_parts(&value)?
        } else {
            (!matches!(value, Value::Null), value.clone())
        };
        if let Some(inner) = target_inner {
            if !has {
                return self.nullable_value(target, None).map_err(Into::into);
            }
            let converted = self.expr_convert_value(
                raw,
                source_inner.as_ref().unwrap_or(source),
                &inner,
                checked,
            )?;
            return self
                .nullable_value(target, Some(converted))
                .map_err(Into::into);
        }
        if source_inner.is_some() && self.is_value_type(target)? && !has {
            return Err(managed(
                "System.InvalidOperationException",
                "Nullable object must have a value.",
            )
            .into());
        }
        let source = source_inner.as_ref().unwrap_or(source);
        let sv = self.is_value_type(source)?;
        let tv = self.is_value_type(target)?;
        if !tv {
            let value = if sv {
                if has {
                    self.box_for_type(raw, source)?
                } else {
                    Value::Null
                }
            } else {
                value
            };
            if matches!(value, Value::Null) || self.assignable(&value, target)? {
                return Ok(value);
            }
            return Err(managed(
                "System.InvalidCastException",
                "expression reference conversion",
            )
            .into());
        }
        if !sv {
            if matches!(value, Value::Null) {
                return Err(
                    managed("System.NullReferenceException", "unbox null expression").into(),
                );
            }
            return self.unbox_for_type(value, target).map_err(Into::into);
        }
        self.expr_numeric_convert(raw, source, target, checked)
            .map_err(Into::into)
    }

    pub(super) fn expr_eval_unary(
        &mut self,
        node: &Value,
        operand: &Value,
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Value> {
        let kind = self.expr_kind(node)?;
        let target = self.expr_type(node, "expression")?;
        if kind == THROW && matches!(operand, Value::Null) {
            return Err(Trap::Exception(self.expr_current_exception(environment)?).into());
        }
        let source = self.expr_type(operand, "operand")?;
        let value = self.expr_eval(operand, environment, depth)?;
        self.transient_roots.push(value.clone());
        let method = self.expr_get(node, K_MEMBER)?;
        if !matches!(method, Value::Null) {
            let (has, value) = if self.nullable_inner(&source)?.is_some() {
                self.nullable_parts(&value)?
            } else {
                (true, value)
            };
            if !has {
                return self.nullable_value(&target, None).map_err(Into::into);
            }
            let method = self.reflection_member_method(&method)?;
            let result = self
                .expr_execute_method(&method, Value::Null, vec![value])?
                .ok_or_else(|| invalid("unary expression operator returned void"))?;
            return if self.nullable_inner(&target)?.is_some() {
                self.nullable_value(&target, Some(result))
                    .map_err(Into::into)
            } else {
                Ok(result)
            };
        }
        match kind {
            CONVERT | CONVERT_CHECKED => {
                return self
                    .expr_convert_value(value, &source, &target, kind == CONVERT_CHECKED)
                    .map_err(Into::into)
            }
            TYPE_AS => {
                if self.nullable_inner(&target)?.is_some() {
                    return if matches!(value, Value::Null) {
                        self.nullable_value(&target, None).map_err(Into::into)
                    } else if self.assignable(&value, &target)? {
                        self.unbox_for_type(value, &target).map_err(Into::into)
                    } else {
                        self.nullable_value(&target, None).map_err(Into::into)
                    };
                }
                let value = if self.is_value_type(&source)? {
                    self.box_for_type(value, &source)?
                } else {
                    value
                };
                return Ok(if self.assignable(&value, &target)? {
                    value
                } else {
                    Value::Null
                });
            }
            UNBOX => {
                if matches!(value, Value::Null) && self.nullable_inner(&target)?.is_none() {
                    return Err(
                        managed("System.NullReferenceException", "unbox null expression").into(),
                    );
                }
                return self.unbox_for_type(value, &target).map_err(Into::into);
            }
            ARRAY_LENGTH => return Ok(Value::I32(self.array_elements(&value)?.len() as i32)),
            THROW => {
                if matches!(value, Value::Null) {
                    return Err(
                        managed("System.NullReferenceException", "throw null expression").into(),
                    );
                }
                return Err(Trap::Exception(value.as_object()?).into());
            }
            _ => {}
        }
        let nullable = self.nullable_inner(&source)?;
        let inner = nullable.clone().unwrap_or(source);
        let (has, raw) = if nullable.is_some() {
            self.nullable_parts(&value)?
        } else {
            (true, value)
        };
        if !has {
            return self.nullable_value(&target, None).map_err(Into::into);
        }
        let result = match kind {
            UNARY_PLUS => raw,
            NOT | IS_FALSE if inner == TypeHandle::builtin(2) => {
                Value::I32(i32::from(raw.as_i32()? == 0))
            }
            IS_TRUE => Value::I32(i32::from(raw.as_i32()? != 0)),
            NOT | ONES_COMPLEMENT => numeric::unary(0x66, raw)?,
            NEGATE => numeric::unary(0x65, raw)?,
            NEGATE_CHECKED => {
                let zero = self.default_value(&inner)?;
                numeric::binary(
                    if matches!(inner.token, 12 | 13) {
                        0x59
                    } else {
                        0xda
                    },
                    zero,
                    raw,
                )?
            }
            INCREMENT | DECREMENT => {
                let one = match inner.token {
                    10 | 11 => Value::I64(1),
                    12 => Value::F32(1.0),
                    13 => Value::F64(1.0),
                    _ => Value::I32(1),
                };
                numeric::binary(if kind == INCREMENT { 0x58 } else { 0x59 }, raw, one)?
            }
            _ => return Err(invalid("unary expression opcode").into()),
        };
        let result = self.expr_numeric_convert(result, &inner, &inner, kind == NEGATE_CHECKED)?;
        if nullable.is_some() {
            self.nullable_value(&target, Some(result))
                .map_err(Into::into)
        } else {
            Ok(result)
        }
    }
}
