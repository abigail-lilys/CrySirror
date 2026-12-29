use super::evaluate::{EvalError, EvalResult};
use super::*;

const LABEL_TARGET: &str = "System.Linq.Expressions.LabelTarget";
const CATCH_BLOCK: &str = "System.Linq.Expressions.CatchBlock";

#[derive(Debug)]
pub(super) struct PendingCleanup {
    node: Value,
    environment: Value,
    depth: usize,
}

impl Runtime {
    fn expr_label_type(&mut self, label: &Value, parameter: &str) -> VmResult<TypeHandle> {
        if matches!(label, Value::Null) {
            return Err(self.expr_null(parameter));
        }
        let expected = self.builtin_type(LABEL_TARGET);
        if !self.assignable(label, &expected)? {
            return Err(invalid("expression label target identity").into());
        }
        let Value::Token(RuntimeToken::Type(ty)) = self.expr_get(label, K_TYPE)? else {
            return Err(invalid("expression label type").into());
        };
        Ok(std::sync::Arc::unwrap_or_clone(ty))
    }

    fn expr_jump_value(&mut self, label: &Value, value: &Value) -> VmResult<TypeHandle> {
        let ty = self.expr_label_type(label, "target")?;
        if matches!(value, Value::Null) {
            if ty != TypeHandle::builtin(1) {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "non-void label requires a value",
                    Some("target"),
                ));
            }
        } else {
            let actual = self.expr_type(value, "value")?;
            if ty != TypeHandle::builtin(1) && !self.expr_reference_assignable(&ty, &actual)? {
                return Err(self.expr_error(
                    "System.ArgumentException",
                    "jump value does not match label type",
                    None,
                ));
            }
        }
        Ok(ty)
    }

    pub(super) fn expr_control_factory(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
        result: &TypeHandle,
    ) -> Option<VmResult<Value>> {
        if !matches!(
            e.name.as_str(),
            "Label"
                | "Goto"
                | "Return"
                | "Break"
                | "Continue"
                | "MakeGoto"
                | "Loop"
                | "Catch"
                | "MakeCatchBlock"
                | "TryCatch"
                | "TryFinally"
                | "TryFault"
                | "TryCatchFinally"
                | "MakeTry"
                | "Rethrow"
        ) {
            return None;
        }
        Some((|| {
            if !e.method_args.is_empty() {
                return Err(expression_unsupported(e));
            }
            let name = e.name.as_str();
            let returned = self.base_type_name(result)?;
            if name == "Label" && returned == LABEL_TARGET {
                let (ty, label_name) = match parameters {
                    [] => (TypeHandle::builtin(1), Value::Null),
                    ["System.String"] => (TypeHandle::builtin(1), args[0].clone()),
                    ["System.Type"] => (
                        self.expr_valid_type(&args[0], "type", true, false)?,
                        Value::Null,
                    ),
                    ["System.Type", "System.String"] => (
                        self.expr_valid_type(&args[0], "type", true, false)?,
                        args[1].clone(),
                    ),
                    _ => return Err(expression_unsupported(e)),
                };
                return self
                    .expr_allocate(
                        LABEL_TARGET,
                        &[],
                        vec![
                            (K_TYPE, Value::Token(RuntimeToken::Type(ty.into()))),
                            (K_NAME, label_name),
                        ],
                    )
                    .map_err(Into::into);
            }
            if name == "Label"
                && returned == "System.Linq.Expressions.LabelExpression"
                && (parameters == [LABEL_TARGET] || parameters == [LABEL_TARGET, EXPR])
            {
                let ty = self.expr_label_type(&args[0], "target")?;
                let value = args.get(1).cloned().unwrap_or(Value::Null);
                self.transient_roots.push(value.clone());
                self.expr_jump_value(&args[0], &value)?;
                return self
                    .expr_node(
                        &returned,
                        &[],
                        LABEL,
                        ty,
                        vec![value],
                        vec![(K_LABEL, args[0].clone())],
                    )
                    .map_err(Into::into);
            }
            if matches!(name, "Goto" | "Return" | "Break" | "Continue" | "MakeGoto")
                && returned == "System.Linq.Expressions.GotoExpression"
            {
                let offset = usize::from(name == "MakeGoto");
                if parameters.get(offset) != Some(&LABEL_TARGET) {
                    return Err(expression_unsupported(e));
                }
                let kind = if offset == 1 {
                    if parameters
                        != [
                            "System.Linq.Expressions.GotoExpressionKind",
                            LABEL_TARGET,
                            EXPR,
                            "System.Type",
                        ]
                    {
                        return Err(expression_unsupported(e));
                    }
                    let kind = args[0].as_i32()?;
                    if !(0..=3).contains(&kind) {
                        return Err(self.expr_error(
                            "System.ArgumentException",
                            "invalid goto kind",
                            Some("kind"),
                        ));
                    }
                    kind
                } else {
                    match name {
                        "Return" => 1,
                        "Break" => 2,
                        "Continue" => 3,
                        _ => 0,
                    }
                };
                let tail = &parameters[offset + 1..];
                let value = if tail.first() == Some(&EXPR) {
                    args[offset + 1].clone()
                } else {
                    Value::Null
                };
                if name == "Continue" && !matches!(value, Value::Null) {
                    return Err(expression_unsupported(e));
                }
                let ty = match tail {
                    [] | [EXPR] => TypeHandle::builtin(1),
                    ["System.Type"] | [EXPR, "System.Type"] => {
                        self.expr_valid_type(args.last().unwrap(), "type", true, false)?
                    }
                    _ => return Err(expression_unsupported(e)),
                };
                self.expr_jump_value(&args[offset], &value)?;
                return self
                    .expr_node(
                        &returned,
                        &[],
                        GOTO,
                        ty,
                        vec![value],
                        vec![(K_LABEL, args[offset].clone()), (K_FLAGS, Value::I32(kind))],
                    )
                    .map_err(Into::into);
            }
            if name == "Loop"
                && returned == "System.Linq.Expressions.LoopExpression"
                && matches!(
                    parameters,
                    [EXPR] | [EXPR, LABEL_TARGET] | [EXPR, LABEL_TARGET, LABEL_TARGET]
                )
            {
                self.expr_type(&args[0], "body")?;
                let break_label = args.get(1).cloned().unwrap_or(Value::Null);
                let continue_label = args.get(2).cloned().unwrap_or(Value::Null);
                let ty = if matches!(break_label, Value::Null) {
                    TypeHandle::builtin(1)
                } else {
                    self.expr_label_type(&break_label, "break")?
                };
                if !matches!(continue_label, Value::Null)
                    && self.expr_label_type(&continue_label, "continue")? != TypeHandle::builtin(1)
                {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "continue label must be void",
                        Some("continue"),
                    ));
                }
                return self
                    .expr_node(
                        &returned,
                        &[],
                        LOOP,
                        ty,
                        vec![args[0].clone()],
                        vec![(K_LABEL, break_label), (K_CONTINUE, continue_label)],
                    )
                    .map_err(Into::into);
            }
            if matches!(name, "Catch" | "MakeCatchBlock") && returned == CATCH_BLOCK {
                let (test, variable, body, filter) = match parameters {
                    ["System.Type", EXPR] | ["System.Type", EXPR, EXPR] if name == "Catch" => (
                        self.expr_valid_type(&args[0], "type", false, false)?,
                        Value::Null,
                        args[1].clone(),
                        args.get(2).cloned().unwrap_or(Value::Null),
                    ),
                    [PARAM, EXPR] | [PARAM, EXPR, EXPR] if name == "Catch" => (
                        self.expr_type(&args[0], "variable")?,
                        args[0].clone(),
                        args[1].clone(),
                        args.get(2).cloned().unwrap_or(Value::Null),
                    ),
                    ["System.Type", PARAM, EXPR, EXPR] if name == "MakeCatchBlock" => (
                        self.expr_valid_type(&args[0], "type", false, false)?,
                        args[1].clone(),
                        args[2].clone(),
                        args[3].clone(),
                    ),
                    _ => return Err(expression_unsupported(e)),
                };
                self.expr_type(&body, "body")?;
                if !matches!(variable, Value::Null)
                    && (self.expr_type(&variable, "variable")? != test
                        || self.expr_kind(&variable)? != PARAMETER
                        || self.expr_get(&variable, K_FLAGS)?.as_i32()? != 0)
                {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "catch variable type mismatch",
                        Some("variable"),
                    ));
                }
                if self.is_value_type(&test)? {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "catch type must be a reference type",
                        Some("type"),
                    ));
                }
                if !matches!(filter, Value::Null)
                    && self.expr_type(&filter, "filter")? != TypeHandle::builtin(2)
                {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "catch filter must be Boolean",
                        Some("filter"),
                    ));
                }
                return self
                    .expr_node(
                        CATCH_BLOCK,
                        &[],
                        -1,
                        test,
                        vec![body, filter],
                        vec![(K_VALUE, variable)],
                    )
                    .map_err(Into::into);
            }
            if matches!(
                name,
                "TryCatch" | "TryFinally" | "TryFault" | "TryCatchFinally" | "MakeTry"
            ) && returned == "System.Linq.Expressions.TryExpression"
            {
                let catch_list = |name: &str| {
                    matches!(name, "System.Linq.Expressions.CatchBlock[]" | "System.Collections.Generic.IEnumerable`1[System.Linq.Expressions.CatchBlock]")
                };
                let (body, finally, fault, handlers, desired) = match name {
                    "TryCatch"
                        if parameters.len() == 2
                            && parameters[0] == EXPR
                            && catch_list(parameters[1]) =>
                    {
                        (
                            args[0].clone(),
                            Value::Null,
                            Value::Null,
                            args[1].clone(),
                            None,
                        )
                    }
                    "TryFinally" if parameters == [EXPR, EXPR] => (
                        args[0].clone(),
                        args[1].clone(),
                        Value::Null,
                        Value::Null,
                        None,
                    ),
                    "TryFault" if parameters == [EXPR, EXPR] => (
                        args[0].clone(),
                        Value::Null,
                        args[1].clone(),
                        Value::Null,
                        None,
                    ),
                    "TryCatchFinally"
                        if parameters.len() == 3
                            && parameters[..2] == [EXPR, EXPR]
                            && catch_list(parameters[2]) =>
                    {
                        (
                            args[0].clone(),
                            args[1].clone(),
                            Value::Null,
                            args[2].clone(),
                            None,
                        )
                    }
                    "MakeTry"
                        if parameters.len() == 5
                            && parameters[..4] == ["System.Type", EXPR, EXPR, EXPR]
                            && catch_list(parameters[4]) =>
                    {
                        (
                            args[1].clone(),
                            args[2].clone(),
                            args[3].clone(),
                            args[4].clone(),
                            if matches!(args[0], Value::Null) {
                                None
                            } else {
                                Some(self.expr_valid_type(&args[0], "type", true, false)?)
                            },
                        )
                    }
                    _ => return Err(expression_unsupported(e)),
                };
                let body_type = self.expr_type(&body, "body")?;
                let ty = desired.unwrap_or(body_type.clone());
                let handlers = self.expr_values(&handlers, CATCH_BLOCK, true, "handlers")?;
                if handlers.is_empty()
                    && matches!(finally, Value::Null)
                    && matches!(fault, Value::Null)
                {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "try requires a catch, finally or fault",
                        None,
                    ));
                }
                if !matches!(fault, Value::Null)
                    && (!matches!(finally, Value::Null) || !handlers.is_empty())
                {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "fault cannot have catch or finally",
                        None,
                    ));
                }
                if ty != TypeHandle::builtin(1)
                    && !self.expr_reference_assignable(&ty, &body_type)?
                {
                    return Err(self.expr_error(
                        "System.ArgumentException",
                        "try body type mismatch",
                        None,
                    ));
                }
                for handler in &handlers {
                    if matches!(handler, Value::Null) {
                        return Err(self.expr_null("handlers"));
                    }
                    let children = self.array_elements(&self.expr_get(handler, K_CHILDREN)?)?;
                    let actual = self.expr_type(&children[0], "body")?;
                    if ty != TypeHandle::builtin(1)
                        && !self.expr_reference_assignable(&ty, &actual)?
                    {
                        return Err(self.expr_error(
                            "System.ArgumentException",
                            "catch body type mismatch",
                            None,
                        ));
                    }
                }
                for (node, parameter) in [(&finally, "finally"), (&fault, "fault")] {
                    if !matches!(node, Value::Null) {
                        self.expr_type(node, parameter)?;
                    }
                }
                let handlers = self.expr_array(CATCH_BLOCK, handlers)?;
                self.transient_roots.push(handlers.clone());
                return self
                    .expr_node(
                        &returned,
                        &[],
                        TRY,
                        ty,
                        vec![body, finally, fault],
                        vec![(K_HANDLERS, handlers)],
                    )
                    .map_err(Into::into);
            }
            if name == "Rethrow"
                && returned == "System.Linq.Expressions.UnaryExpression"
                && (parameters.is_empty() || parameters == ["System.Type"])
            {
                let ty = if args.is_empty() {
                    TypeHandle::builtin(1)
                } else {
                    self.expr_valid_type(&args[0], "type", true, false)?
                };
                return self
                    .expr_node(
                        &returned,
                        &[],
                        THROW,
                        ty,
                        vec![Value::Null],
                        vec![(K_MEMBER, Value::Null), (K_FLAGS, Value::I32(0))],
                    )
                    .map_err(Into::into);
            }
            Err(expression_unsupported(e))
        })())
    }

    pub(super) fn expr_validate_control(
        &mut self,
        node: &Value,
        labels: &HashSet<ObjectRef>,
        in_catch: bool,
        depth: usize,
    ) -> VmResult<()> {
        self.expr_depth(depth)?;
        self.expr_work(1)?;
        if matches!(node, Value::Null) {
            return Ok(());
        }
        let kind = self.expr_kind(node)?;
        let children = self.array_elements(&self.expr_get(node, K_CHILDREN)?)?;
        let mut labels = if kind == LAMBDA {
            HashSet::default()
        } else {
            labels.clone()
        };
        if kind == BLOCK {
            let mut declared = HashSet::default();
            for child in &children {
                if self.expr_kind(child)? == LABEL {
                    let target = self.expr_get(child, K_LABEL)?.as_object()?;
                    if !declared.insert(target) {
                        return Err(self.expr_error(
                            "System.InvalidOperationException",
                            "label is defined more than once",
                            None,
                        ));
                    }
                    labels.insert(target);
                }
            }
        }
        if kind == LOOP {
            for field in [K_LABEL, K_CONTINUE] {
                let target = self.expr_get(node, field)?;
                if !matches!(target, Value::Null) {
                    labels.insert(target.as_object()?);
                }
            }
        }
        if kind == GOTO && !labels.contains(&self.expr_get(node, K_LABEL)?.as_object()?) {
            return Err(self.expr_error(
                "System.InvalidOperationException",
                "undefined or inaccessible label",
                None,
            ));
        }
        if kind == THROW && matches!(children[0], Value::Null) && !in_catch {
            return Err(self.expr_error(
                "System.InvalidOperationException",
                "rethrow is valid only in a catch body",
                None,
            ));
        }
        if matches!(kind, CALL | MEMBER_ACCESS | INVOKE | INDEX) {
            let value = self.expr_get(node, K_VALUE)?;
            if !matches!(value, Value::Null) {
                self.expr_validate_control(&value, &labels, in_catch, depth + 1)?;
            }
        }
        if kind == TRY {
            self.expr_validate_control(&children[0], &labels, in_catch, depth + 1)?;
            for cleanup in &children[1..] {
                self.expr_validate_control(cleanup, &HashSet::default(), false, depth + 1)?;
            }
            for handler in self.array_elements(&self.expr_get(node, K_HANDLERS)?)? {
                let nodes = self.array_elements(&self.expr_get(&handler, K_CHILDREN)?)?;
                self.expr_validate_control(&nodes[0], &labels, true, depth + 1)?;
                self.expr_validate_control(&nodes[1], &HashSet::default(), false, depth + 1)?;
            }
        } else {
            for child in children {
                self.expr_validate_control(&child, &labels, in_catch && kind != LAMBDA, depth + 1)?;
            }
        }
        Ok(())
    }

    pub(super) fn expr_eval_loop(
        &mut self,
        node: &Value,
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Value> {
        let body = self.array_elements(&self.expr_get(node, K_CHILDREN)?)?[0].clone();
        let break_label = self.expr_get(node, K_LABEL)?;
        let continue_label = self.expr_get(node, K_CONTINUE)?;
        loop {
            self.expr_work(1)?;
            match self.expr_eval(&body, environment, depth + 1) {
                Ok(_) => {}
                Err(EvalError::Jump { target, value }) if target == break_label => {
                    return Ok(value)
                }
                Err(EvalError::Jump { target, .. }) if target == continue_label => {}
                Err(error) => return Err(error),
            }
        }
    }

    pub(super) fn expr_current_exception(&mut self, environment: &Value) -> VmResult<ObjectRef> {
        let mut at = environment.clone();
        let mut visited = HashSet::default();
        while !matches!(at, Value::Null) {
            if !visited.insert(at.as_object()?) {
                return Err(invalid("cyclic expression exception scope").into());
            }
            if let Ok(Value::Object(exception)) = self.expr_get(&at, K_EXCEPTION) {
                return Ok(exception);
            }
            at = self.expr_get(&at, K_ENVIRONMENT)?;
        }
        Err(invalid("rethrow has no active expression exception").into())
    }

    fn expr_root_unwind(&mut self, error: &Trap, cleanups: &[PendingCleanup]) {
        if let Trap::Exception(exception) = error {
            self.transient_roots.push(Value::Object(*exception));
        }
        for cleanup in cleanups {
            self.transient_roots
                .extend([cleanup.node.clone(), cleanup.environment.clone()]);
        }
    }

    fn expr_captures_parameter(
        &mut self,
        node: &Value,
        parameter: &Value,
        nested: bool,
        depth: usize,
    ) -> VmResult<bool> {
        self.expr_depth(depth)?;
        self.expr_work(1)?;
        if matches!(node, Value::Null) {
            return Ok(false);
        }
        let kind = self.expr_kind(node)?;
        if kind == PARAMETER {
            return Ok(nested && node == parameter);
        }
        if matches!(kind, LAMBDA | BLOCK)
            && self
                .array_elements(&self.expr_get(node, K_PARAMETERS)?)?
                .contains(parameter)
        {
            return Ok(false);
        }
        let nested = nested || kind == LAMBDA;
        if matches!(kind, CALL | MEMBER_ACCESS | INVOKE | INDEX)
            && self.expr_captures_parameter(
                &self.expr_get(node, K_VALUE)?,
                parameter,
                nested,
                depth + 1,
            )?
        {
            return Ok(true);
        }
        for child in self.array_elements(&self.expr_get(node, K_CHILDREN)?)? {
            if self.expr_captures_parameter(&child, parameter, nested, depth + 1)? {
                return Ok(true);
            }
        }
        if kind == TRY {
            for handler in self.array_elements(&self.expr_get(node, K_HANDLERS)?)? {
                if self.expr_get(&handler, K_VALUE)? == *parameter {
                    continue;
                }
                for child in self.array_elements(&self.expr_get(&handler, K_CHILDREN)?)? {
                    if self.expr_captures_parameter(&child, parameter, nested, depth + 1)? {
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    fn expr_unwind_pending(&mut self, mut cleanups: Vec<PendingCleanup>) -> EvalResult<()> {
        while !cleanups.is_empty() {
            let cleanup = cleanups.remove(0);
            for remaining in &cleanups {
                self.transient_roots
                    .extend([remaining.node.clone(), remaining.environment.clone()]);
            }
            let original = self.pending_exception.take();
            let _root = original
                .as_ref()
                .map(|plan| self.heap.root(plan.object))
                .transpose()?;
            match self.expr_eval(&cleanup.node, &cleanup.environment, cleanup.depth + 1) {
                Ok(_) => self.pending_exception = original,
                Err(EvalError::Trap(error)) => {
                    let error = self.prepare_unwind(error);
                    return Err(EvalError::Unwind { error, cleanups });
                }
                Err(EvalError::Unwind {
                    error,
                    cleanups: mut nested,
                }) => {
                    nested.extend(cleanups);
                    return Err(EvalError::Unwind {
                        error: self.prepare_unwind(error),
                        cleanups: nested,
                    });
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(super) fn expr_finish_execution(
        &mut self,
        mut outcome: EvalResult<Value>,
    ) -> VmResult<Value> {
        loop {
            match outcome {
                Ok(value) => return Ok(value),
                Err(EvalError::Trap(error)) => return Err(self.prepare_unwind(error)),
                Err(EvalError::Jump { .. }) => {
                    return Err(
                        invalid("unresolved expression label at invocation boundary").into(),
                    )
                }
                Err(EvalError::Unwind { error, cleanups }) => {
                    let error = self.prepare_unwind(error);
                    self.expr_root_unwind(&error, &cleanups);
                    outcome = match self.expr_unwind_pending(cleanups) {
                        Ok(()) => return Err(error),
                        Err(error) => Err(error),
                    };
                }
            }
        }
    }

    pub(in crate::runtime::reflection_completion) fn expr_search_handler(
        &mut self,
        handlers: &[Value],
        environment: &Value,
        depth: usize,
        exception: ObjectRef,
    ) -> VmResult<Option<(usize, Value, Value, bool)>> {
        for (index, handler) in handlers.iter().enumerate() {
            self.expr_work(1)?;
            let Value::Token(RuntimeToken::Type(test)) = self.expr_get(handler, K_TYPE)? else {
                return Err(invalid("catch type metadata").into());
            };
            if !self.assignable(&Value::Object(exception), &test)? {
                continue;
            }
            let variable = self.expr_get(handler, K_VALUE)?;
            let nodes = self.array_elements(&self.expr_get(handler, K_CHILDREN)?)?;
            // Keep the fixed CoreCLR 8.0.22 LightCompiler captured-catch-local
            // behavior, independently observed by the inherited oracle.
            let missing_box = self.expr_interpret_mode(environment)?
                && !matches!(variable, Value::Null)
                && (self.expr_captures_parameter(&nodes[0], &variable, false, 0)?
                    || self.expr_captures_parameter(&nodes[1], &variable, false, 0)?);
            if missing_box && !matches!(nodes[1], Value::Null) {
                continue;
            }
            let local = if matches!(variable, Value::Null) {
                self.expr_environment(environment.clone(), &[], &[])?
            } else {
                self.expr_environment(
                    environment.clone(),
                    &[variable],
                    &[Value::Object(exception)],
                )?
            };
            self.expr_put(&local, K_EXCEPTION, Value::Object(exception))?;
            self.transient_roots.push(local.clone());
            if !matches!(nodes[1], Value::Null) {
                let (overflow_before, overflow_after) =
                    self.expr_profile_filter_bounds(environment, &nodes[1])?;
                if overflow_before { continue; }
                let filter = self.with_exception_boundary(|runtime| {
                    let outcome = runtime.expr_eval(&nodes[1], &local, depth + 1);
                    runtime.expr_finish_execution(outcome)
                });
                match filter {
                    Ok(value) if value.as_i32()? != 0 && !overflow_after => {}
                    Ok(_) => continue,
                    Err(error) => match self.normalize_trap(error) {
                        Trap::Exception(_) => continue,
                        error => return Err(error),
                    },
                }
            }
            return Ok(Some((index, nodes[0].clone(), local, missing_box)));
        }
        Ok(None)
    }

    pub(super) fn expr_eval_try(
        &mut self,
        node: &Value,
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Value> {
        let children = self.array_elements(&self.expr_get(node, K_CHILDREN)?)?;
        let handlers = self.array_elements(&self.expr_get(node, K_HANDLERS)?)?;
        let scope = self.interpreted_handler_enter(InterpretedHandlerKind::Expression {
            handlers,
            environment: environment.clone(),
            depth,
            selected: None,
        })?;
        let result = self.expr_eval_try_scoped(scope, node, &children, environment, depth);
        let left = self.interpreted_handler_leave(scope);
        match (result, left) {
            (result, Ok(())) => result,
            (_, Err(error)) => Err(error.into()),
        }
    }

    fn expr_eval_try_scoped(
        &mut self,
        scope: u64,
        node: &Value,
        children: &[Value],
        environment: &Value,
        depth: usize,
    ) -> EvalResult<Value> {
        let mut result = self.expr_eval(&children[0], environment, depth + 1);
        loop {
            let (error, pending) = match result {
                Err(EvalError::Trap(error)) => (error, Vec::new()),
                Err(EvalError::Unwind { error, cleanups }) => (error, cleanups),
                other => {
                    result = other;
                    break;
                }
            };
            // A callee may already have searched this expression scope before
            // running its own finally. Direct expression throws enter the same
            // search here while every enclosing scope is still registered.
            let error = self.prepare_unwind(error);
            self.expr_root_unwind(&error, &pending);
            let selected = match &error {
                Trap::Exception(object)
                    if self.pending_exception.as_ref().is_some_and(|plan| {
                        plan.object == *object
                            && plan.target.is_some_and(|(owner, _)| owner == scope)
                    }) =>
                {
                    self.interpreted_handlers
                        .iter()
                        .find(|item| item.id == scope)
                        .and_then(|item| match &item.kind {
                            InterpretedHandlerKind::Expression { selected, .. } => selected.clone(),
                            _ => None,
                        })
                }
                _ => None,
            };
            if let Some((_, _, body, local, missing_box)) = selected {
                if let Err(replacement) = self.expr_unwind_pending(pending) {
                    result = Err(replacement);
                    continue;
                }
                self.pending_exception = None;
                self.interpreted_handler_deactivate(scope)?;
                result = if missing_box {
                    Err(managed(
                        "System.NullReferenceException",
                        "uninitialized captured catch local in the fixed interpreted profile",
                    )
                    .into())
                } else {
                    self.expr_eval(&body, &local, depth + 1)
                };
                break;
            }
            result = Err(EvalError::Unwind { error, cleanups: pending });
            break;
        }
        self.interpreted_handler_deactivate(scope)?;
        match result {
            Err(EvalError::Trap(error)) | Err(EvalError::Unwind { error, cleanups: _ })
                if !matches!(error, Trap::Exception(_) | Trap::Error(Error::Managed { .. } | Error::ManagedObject(_))) =>
            {
                return Err(error.into());
            }
            _ => {}
        }
        if matches!(result, Err(EvalError::Trap(_)) | Err(EvalError::Unwind { .. })) {
            let (error, mut cleanups) = match result {
                Err(EvalError::Trap(error)) => (error, Vec::new()),
                Err(EvalError::Unwind { error, cleanups }) => (error, cleanups),
                _ => unreachable!(),
            };
            let cleanup = if !matches!(children[1], Value::Null) {
                &children[1]
            } else {
                &children[2]
            };
            if !matches!(cleanup, Value::Null) {
                cleanups.push(PendingCleanup {
                    node: cleanup.clone(),
                    environment: environment.clone(),
                    depth,
                });
            }
            return Err(EvalError::Unwind { error, cleanups });
        }
        match &result {
            Ok(value) => self.transient_roots.push(value.clone()),
            Err(EvalError::Jump { target, value }) => {
                self.transient_roots.extend([target.clone(), value.clone()]);
            }
            _ => {}
        }
        if !matches!(children[1], Value::Null) {
            self.expr_eval(&children[1], environment, depth + 1)?;
        }
        let ty = self.expr_type(node, "try")?;
        result.map(|value| {
            if ty == TypeHandle::builtin(1) {
                Value::Null
            } else {
                value
            }
        })
    }
}
