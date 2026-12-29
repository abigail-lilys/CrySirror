//! Executable expression trees. Nodes and captured cells are ordinary traced
//! managed objects; an interpreted delegate retains its immutable graph and
//! lexical environment. No expression is executed by returning a canned value.
use super::*;
mod control;
mod evaluate;
mod execution_nodes;
mod kinds;
mod nodes;
mod interpreter_profile;
mod initializers;
#[cfg(test)]
mod tests_dev25;
#[cfg(test)]
mod tests_dev26r;
use kinds::*;

const EXPR: &str = "System.Linq.Expressions.Expression";
const PARAM: &str = "System.Linq.Expressions.ParameterExpression";
const K_KIND: u32 = 0xf625_0001;
const K_TYPE: u32 = 0xf625_0002;
const K_CHILDREN: u32 = 0xf625_0003;
const K_VALUE: u32 = 0xf625_0004;
const K_MEMBER: u32 = 0xf625_0005;
const K_PARAMETERS: u32 = 0xf625_0006;
const K_NAME: u32 = 0xf625_0007;
const K_FLAGS: u32 = 0xf625_0008;
const K_ENVIRONMENT: u32 = 0xf625_0009;
const K_GRAPH: u32 = 0xf625_000a;
const K_READONLY_CHILDREN: u32 = 0xf625_000b;
const K_READONLY_PARAMETERS: u32 = 0xf625_000c;
const K_TARGET_TYPE: u32 = 0xf625_000d;
const K_CELL_BASE: u32 = 0xf626_0000;
const K_LABEL: u32 = 0xf625_0011;
const K_CONTINUE: u32 = 0xf625_0012;
const K_HANDLERS: u32 = 0xf625_0013;
const K_READONLY_HANDLERS: u32 = 0xf625_0014;
const K_EXCEPTION: u32 = 0xf625_0015;
const K_INTERPRET: u32 = 0xf625_0016;
const K_PROFILE_STACK: u32 = 0xf625_0017;
const K_PROFILE_PENDING: u32 = 0xf625_0018;
const DELEGATE_TOKEN: u32 = 0xfd25_0001;
const INTERNAL: &str = "UnityClr.ExpressionDelegate";

fn expression_unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "expression member/signature {} {:?}",
        e.name, e.signature
    ))
    .into()
}

impl Runtime {
    fn expr_work(&mut self, count: usize) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add(count as u64)
            .ok_or_else(|| Error::ResourceLimit("expression work overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(
                Error::ResourceLimit("maximum expression execution count exceeded".into()).into(),
            );
        }
        self.thread_safepoint()?;
        Ok(())
    }

    fn expr_error(&mut self, kind: &str, message: &str, parameter: Option<&str>) -> Trap {
        self.reflection_instantiation_error(kind, message, parameter)
    }

    fn expr_null(&mut self, parameter: &str) -> Trap {
        self.expr_error(
            "System.ArgumentNullException",
            "Value cannot be null.",
            Some(parameter),
        )
    }

    fn expr_get(&self, node: &Value, token: u32) -> Result<Value> {
        let object = node.as_object()?;
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&field(ty, token))
                .cloned()
                .ok_or_else(|| invalid("expression node field is absent")),
            _ => Err(invalid("expression node storage")),
        }
    }

    fn expr_put(&mut self, node: &Value, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(node.as_object()?)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("expression node storage")),
        }
    }

    fn expr_kind(&self, node: &Value) -> Result<i32> {
        self.expr_get(node, K_KIND)?.as_i32()
    }

    fn expr_type(&mut self, node: &Value, parameter: &str) -> VmResult<TypeHandle> {
        if matches!(node, Value::Null) {
            return Err(self.expr_null(parameter));
        }
        let expected = self.builtin_type(EXPR);
        if !self.assignable(node, &expected)? {
            return Err(self.expr_error(
                "System.ArgumentException",
                "Expression node required.",
                Some(parameter),
            ));
        }
        match self.expr_get(node, K_TYPE)? {
            Value::Token(RuntimeToken::Type(ty)) => Ok(std::sync::Arc::unwrap_or_clone(ty)),
            _ => Err(invalid("expression static type is absent").into()),
        }
    }

    fn expr_valid_type(
        &mut self,
        value: &Value,
        parameter: &str,
        allow_void: bool,
        allow_byref: bool,
    ) -> VmResult<TypeHandle> {
        if matches!(value, Value::Null) {
            return Err(self.expr_null(parameter));
        }
        let ty = self.reflected_type(value)?;
        if !allow_void && ty == TypeHandle::builtin(1)
            || self.reflection_contains_generic_parameters(&ty)?
            || self.generic_type_is_byref_like(&ty)?
            || matches!(
                self.compound_elements.get(&ty),
                Some((_, CompoundTypeKind::Pointer))
            )
            || !allow_byref
                && matches!(
                    self.compound_elements.get(&ty),
                    Some((_, CompoundTypeKind::ByRef))
                )
        {
            return Err(self.expr_error(
                "System.ArgumentException",
                "Expression type is not permitted.",
                Some(parameter),
            ));
        }
        Ok(ty)
    }

    fn expr_reference_assignable(
        &mut self,
        target: &TypeHandle,
        source: &TypeHandle,
    ) -> Result<bool> {
        Ok(target == source
            || !self.is_value_type(target)?
                && !self.is_value_type(source)?
                && self.type_assignable(source, target)?)
    }

    fn expr_allocate(
        &mut self,
        name: &str,
        generic: &[TypeHandle],
        fields: Vec<(u32, Value)>,
    ) -> Result<Value> {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (generic.to_vec()).into();
        self.validate_constructed_type(&ty)?;
        let fields = fields
            .into_iter()
            .map(|(token, value)| (field(&ty, token), value))
            .collect();
        Ok(Value::Object(
            self.heap.allocate(ObjectData::Instance { ty, fields })?,
        ))
    }

    fn expr_array(&mut self, element_name: &str, values: Vec<Value>) -> Result<Value> {
        let element = self.builtin_type(element_name);
        Ok(Value::Object(self.make_array(element, values)?))
    }

    fn expr_node(
        &mut self,
        name: &str,
        generic: &[TypeHandle],
        kind: i32,
        ty: TypeHandle,
        children: Vec<Value>,
        mut fields: Vec<(u32, Value)>,
    ) -> Result<Value> {
        let children = self.expr_array(EXPR, children)?;
        self.transient_roots.push(children.clone());
        fields.extend([
            (K_KIND, Value::I32(kind)),
            (K_TYPE, Value::Token(RuntimeToken::Type(ty.into()))),
            (K_CHILDREN, children),
        ]);
        self.expr_allocate(name, generic, fields)
    }

    fn expr_values(
        &mut self,
        input: &Value,
        element_name: &str,
        null_empty: bool,
        parameter: &str,
    ) -> VmResult<Vec<Value>> {
        if matches!(input, Value::Null) {
            return if null_empty {
                Ok(Vec::new())
            } else {
                Err(self.expr_null(parameter))
            };
        }
        if let Ok(values) = self.array_elements(input) {
            self.expr_work(values.len())?;
            return Ok(values);
        }
        let element = self.builtin_type(element_name);
        let iterator = self.linq_enumerator(input.clone(), &element)?;
        self.transient_roots.push(iterator.clone());
        let result = (|| {
            let mut values = Vec::new();
            while self.linq_next(&iterator)? {
                self.expr_work(1)?;
                let value = self.linq_current(&iterator, &element)?;
                self.transient_roots.push(value.clone());
                values
                    .try_reserve(1)
                    .map_err(|_| managed("System.OutOfMemoryException", "expression sequence"))?;
                values.push(value);
            }
            Ok(values)
        })();
        self.complete_with_cleanup(result, &[iterator.clone()], |runtime| {
            runtime.linq_dispose(iterator)
        })
    }

    fn expr_readonly(
        &mut self,
        node: &Value,
        source: u32,
        cache: u32,
        element: &str,
    ) -> Result<Value> {
        if let Ok(value) = self.expr_get(node, cache) {
            return Ok(value);
        }
        let array = self.expr_get(node, source)?;
        let ty = self.builtin_type(element);
        let value = self.array_readonly_wrapper(array.as_object()?, &ty)?;
        self.expr_put(node, cache, value.clone())?;
        Ok(value)
    }

    fn expr_shape(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<(Vec<String>, TypeHandle)> {
        if e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity as usize != e.method_args.len()
            || args.len() != e.signature.params.len() + usize::from(e.signature.has_this)
            || !e
                .signature
                .params
                .iter()
                .chain(std::iter::once(&e.signature.return_type))
                .all(|sig| self.linq_signature_type_kind(e, sig, 0))
        {
            return Err(expression_unsupported(e));
        }
        let mut parameters = Vec::new();
        for sig in &e.signature.params {
            let ty = self.resolve_sig(e.assembly, sig, &e.owner.generic_args, &e.method_args)?;
            parameters.push(self.type_name(&ty)?);
        }
        let result = self.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &e.method_args,
        )?;
        Ok((parameters, result))
    }

    fn expr_compile(
        &mut self,
        lambda: &Value,
        environment: Value,
        interpret: bool,
    ) -> VmResult<Value> {
        if self.expr_kind(lambda)? != LAMBDA {
            return Err(invalid("compiled expression is not a lambda").into());
        }
        let delegate_type = self.expr_type(lambda, "lambda")?;
        // The outer Compile validates nested lambdas with their lexical scope.
        // At run time a nested lambda closes over the existing environment.
        if matches!(environment, Value::Null) {
            self.expr_validate_scope(lambda, &HashSet::default(), 0)?;
            self.expr_validate_control(lambda, &HashSet::default(), false, 0)?;
        }
        let closure = self.expr_allocate(
            "UnityClr.ExpressionClosure",
            &[],
            vec![
                (K_GRAPH, lambda.clone()),
                (K_ENVIRONMENT, environment),
                (K_INTERPRET, Value::I32(i32::from(interpret))),
            ],
        )?;
        self.transient_roots.push(closure.clone());
        Ok(Value::Object(self.heap.allocate(ObjectData::Delegate {
            ty: delegate_type.clone(),
            invocations: vec![DelegateTarget {
                method: MethodHandle {
                    assembly: usize::MAX,
                    token: DELEGATE_TOKEN,
                    type_args: (vec![delegate_type]).into(),
                    method_args: (Vec::new()).into(),
                },
                target: closure,
            }],
        })?))
    }

    pub(super) fn expression_delegate_target(
        &mut self,
        invocation: &DelegateTarget,
        args: &[Value],
    ) -> Option<VmResult<(CallTarget, Vec<Value>)>> {
        if invocation.method.assembly != usize::MAX || invocation.method.token != DELEGATE_TOKEN {
            return None;
        }
        Some((|| {
            let delegate = invocation
                .method
                .type_args
                .first()
                .ok_or_else(|| invalid("interpreted delegate type missing"))?;
            if invocation.method.type_args.len() != 1 || !invocation.method.method_args.is_empty() {
                return Err(invalid("interpreted delegate descriptor").into());
            }
            let (parameters, result) = self.reflection_delegate_signature(delegate)?;
            if parameters.len() != args.len() {
                return Err(argument("interpreted delegate argument count").into());
            }
            let count = parameters.len();
            let mut types = parameters;
            types.push(result);
            let call = ExternalMethod {
                assembly: usize::MAX,
                method_token: Some(DELEGATE_TOKEN),
                owner: self.builtin_type(INTERNAL),
                name: "Invoke".into(),
                method_args: types,
                signature: MethodSig {
                    has_this: true,
                    explicit_this: false,
                    calling_convention: 0,
                    sentinel: None,
                    generic_arity: 0,
                    params: (0..count).map(|i| TypeSig::MVar(i as u32)).collect(),
                    return_type: TypeSig::MVar(count as u32),
                },
            };
            let mut values = vec![invocation.target.clone()];
            values.extend_from_slice(args);
            Ok((CallTarget::External(std::sync::Arc::new(call)), values))
        })())
    }

    pub(super) fn expression_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        if !owner.starts_with("System.Linq.Expressions.") && owner != INTERNAL {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = (|| {
            self.expr_work(1)?;
            if owner == INTERNAL {
                if e.assembly != usize::MAX
                    || e.method_token != Some(DELEGATE_TOKEN)
                    || e.name != "Invoke"
                    || !e.signature.has_this
                    || e.signature.explicit_this
                    || e.signature.calling_convention != 0
                    || e.signature.sentinel.is_some()
                    || e.signature.generic_arity != 0
                    || args.len() != e.signature.params.len() + 1
                    || e.method_args.len() != args.len()
                    || e.signature.return_type != TypeSig::MVar(e.signature.params.len() as u32)
                    || !e
                        .signature
                        .params
                        .iter()
                        .enumerate()
                        .all(|(i, ty)| ty == &TypeSig::MVar(i as u32))
                {
                    return Err(expression_unsupported(e));
                }
                let graph = self.expr_get(&args[0], K_GRAPH)?;
                let delegate = self.expr_type(&graph, "lambda")?;
                let (mut parameters, returned) = self.reflection_delegate_signature(&delegate)?;
                parameters.push(returned);
                if parameters != e.method_args {
                    return Err(expression_unsupported(e));
                }
                return self.expr_invoke(&args[0], &args[1..]);
            }
            let (parameters, result) = self.expr_shape(e, args)?;
            let parameters = parameters.iter().map(String::as_str).collect::<Vec<_>>();
            if !e.signature.has_this {
                if owner != EXPR || !e.owner.generic_args.is_empty() {
                    return Err(expression_unsupported(e));
                }
                return self.expr_factory(e, args, &parameters, &result).map(Some);
            }
            self.expr_member(e, args, &parameters, &result)
        })();
        self.transient_roots.truncate(mark);
        Some(result)
    }
}
