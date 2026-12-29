//! Streaming LINQ-to-Objects intrinsics. Plans and cursors are managed heap
//! objects: sources, delegates, current values and distinct history are GC roots.
//! This deliberately does not implement IQueryable or expression trees.
use super::*;
mod advanced;
mod completion;
mod classic;
mod modern_sequence;
mod sequence;

const OP: u32 = 0xfa10_0001;
const SOURCE: u32 = 0xfa10_0002;
const SECOND: u32 = 0xfa10_0003;
const FUNCTION: u32 = 0xfa10_0004;
const RESULT_FUNCTION: u32 = 0xfa10_0005;
const NUMBER: u32 = 0xfa10_0006;
const INPUT_TYPE: u32 = 0xfa10_0007;
const INNER_TYPE: u32 = 0xfa10_0008;
const INDEXED: u32 = 0xfa10_0009;
const COMPARER: u32 = 0xfa10_000a;
const PLAN: u32 = 0xfa10_0010;
const ENUMERATOR: u32 = 0xfa10_0011;
const INNER_ENUMERATOR: u32 = 0xfa10_0012;
const CURRENT: u32 = 0xfa10_0013;
const INDEX: u32 = 0xfa10_0014;
const PHASE: u32 = 0xfa10_0015;
const DONE: u32 = 0xfa10_0016;
const OUTER: u32 = 0xfa10_0017;
const SEEN: u32 = 0xfa10_0018;
const SEEN_HASHES: u32 = 0xfa10_0019;

const EMPTY: i32 = 0;
const RANGE: i32 = 1;
const REPEAT: i32 = 2;
const WHERE: i32 = 3;
const SELECT: i32 = 4;
const TAKE: i32 = 5;
const SKIP: i32 = 6;
const CONCAT: i32 = 7;
const SELECT_MANY: i32 = 8;
const DISTINCT: i32 = 9;
const DEFAULT_IF_EMPTY: i32 = 10;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn sig(parameters: Vec<TypeSig>, result: TypeSig) -> MethodSig {
    MethodSig {
        has_this: true,
        explicit_this: false,
        generic_arity: 0,
        params: parameters,
        return_type: result,
        calling_convention: 0,
        sentinel: None,
    }
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("LINQ Enumerable::{} {:?}", e.name, e.signature)).into()
}
fn not_null(value: &Value, name: &str) -> Result<()> {
    if matches!(value, Value::Null) {
        Err(managed("System.ArgumentNullException", name))
    } else {
        Ok(())
    }
}
fn no_elements() -> Error {
    managed(
        "System.InvalidOperationException",
        "Sequence contains no matching element",
    )
}
fn overflow() -> Error {
    managed("System.OverflowException", "LINQ arithmetic overflow")
}

impl Runtime {
    pub(crate) fn linq_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let enumerable = !e.signature.has_this
            && self.base_type_name(&e.owner).ok().as_deref() == Some("System.Linq.Enumerable");
        let comparer = self.base_type_name(&e.owner).ok().as_deref()
            == Some("System.Collections.Generic.Comparer`1");
        let native = if e.signature.has_this {
            let value = self.deref(args.first()?).ok()?;
            let ty = self.value_type(&value).ok()?;
            ty.is_builtin()
                && matches!(
                    self.base_type_name(&ty).ok().as_deref(),
                    Some(
                        "UnityClr.LinqEnumerable`1"
                            | "UnityClr.LinqOrdered`1"
                            | "UnityClr.LinqEnumerator`1"
                            | "UnityClr.LinqGrouping`2"
                            | "UnityClr.LinqLookup`2"
                            | "UnityClr.LinqComparer`1"
                    )
                )
        } else {
            false
        };
        // Object slots inherited by managed query objects stay on Object's
        // normal route instead of being mistaken for iterator operations.
        if native && self.base_type_name(&e.owner).ok().as_deref() == Some("System.Object") {
            return None;
        }
        if !enumerable && !native && !comparer {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = if comparer {
            self.linq_comparer_call(e, args)
        } else if enumerable {
            self.linq_enumerable_call(e, args).map(Some)
        } else {
            self.linq_cursor_call(e, args)
        };
        self.transient_roots.truncate(mark);
        Some(result)
    }

    fn linq_get(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => Ok(fields
                .get(&field(ty, token))
                .cloned()
                .unwrap_or(Value::Null)),
            _ => Err(invalid("LINQ state must be a managed instance")),
        }
    }
    fn linq_put(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("LINQ state must be a managed instance")),
        }
    }
    fn linq_number(&self, object: ObjectRef, token: u32) -> Result<i32> {
        self.linq_get(object, token)?.as_i32()
    }
    fn linq_type(&self, object: ObjectRef, token: u32) -> Result<TypeHandle> {
        match self.linq_get(object, token)? {
            Value::Token(RuntimeToken::Type(ty)) => Ok(std::sync::Arc::unwrap_or_clone(ty)),
            _ => Err(invalid("LINQ element type is missing")),
        }
    }
    fn linq_object(
        &mut self,
        name: &str,
        element: TypeHandle,
        values: Vec<(u32, Value)>,
    ) -> Result<ObjectRef> {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (vec![element]).into();
        let fields = values
            .into_iter()
            .map(|(k, v)| (field(&ty, k), v))
            .collect();
        self.heap.allocate(ObjectData::Instance { ty, fields })
    }
    fn linq_plan(
        &mut self,
        op: i32,
        output: TypeHandle,
        input: TypeHandle,
        mut values: Vec<(u32, Value)>,
    ) -> Result<Value> {
        values.push((OP, Value::I32(op)));
        values.push((INPUT_TYPE, Value::Token(RuntimeToken::Type(input.into()))));
        values.push((INDEXED, Value::I32(0)));
        Ok(Value::Object(self.linq_object(
            "UnityClr.LinqEnumerable`1",
            output,
            values,
        )?))
    }
    fn linq_parameter_type(&mut self, e: &ExternalMethod, n: usize) -> Result<TypeHandle> {
        self.resolve_sig(
            e.assembly,
            &e.signature.params[n],
            &e.owner.generic_args,
            &e.method_args,
        )
    }
    fn linq_generic(&self, e: &ExternalMethod, n: usize) -> VmResult<TypeHandle> {
        e.method_args.get(n).cloned().ok_or_else(|| unsupported(e))
    }

    /// Interface slots have no parameters except comparer Equals. The loader's
    /// slot identity compares resolved parameter types; return values are used
    /// here only for stack/boxing contracts.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn linq_interface(
        &mut self,
        receiver: Value,
        owner_name: &str,
        type_args: Vec<TypeHandle>,
        name: &str,
        parameters: Vec<TypeSig>,
        result: TypeSig,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let mut owner = self.builtin_type(owner_name);
        owner.generic_args = (type_args).into();
        // Arrays and immutable collections use the fully resolved private
        // bridge. Keep older native adapters on their existing descriptors;
        // their erased internal return is separate from guest MemberRefs.
        // This descriptor is internal (no image or MemberRef); MVar carries an
        // already resolved return identity without inventing a metadata token.
        let enumerable_iterator = name == "GetEnumerator"
            && parameters.is_empty()
            && args.is_empty()
            && (owner_name == "System.Collections.IEnumerable" && owner.generic_args.is_empty()
                || owner_name == "System.Collections.Generic.IEnumerable`1"
                    && owner.generic_args.len() == 1)
            && self
                .deref(&receiver)
                .ok()
                .and_then(|value| self.value_type(&value).ok())
                .is_some_and(|ty| {
                    self.array_types.contains_key(&ty)
                        || self.collection_native_base(&ty).ok()
                            .and_then(|base| self.base_type_name(&base).ok())
                            .is_some_and(|name| matches!(name.as_str(),
                                "System.Collections.ObjectModel.Collection`1"
                                | "System.Collections.ObjectModel.ObservableCollection`1"
                                | "System.Collections.ObjectModel.ReadOnlyObservableCollection`1"))
                        || immutable_collections::uses_exact_enumerable_bridge(self, &ty)
                        || ty.is_builtin()
                            && self.base_type_name(&ty).ok().is_some_and(|name| {
                                matches!(
                                    name.as_str(),
                                    "System.Text.RegularExpressions.MatchCollection"
                                        | "System.Text.RegularExpressions.GroupCollection"
                                        | "System.Text.RegularExpressions.CaptureCollection"
                                        | "System.ArraySegment`1"
                                        | "System.Runtime.InteropServices.MemoryMarshal+Enumerable`1"
                                        | "UnityClr.LoadContextAllIterator"
                                        | "System.String"
                                )
                            })
                });
        let (result, method_args) = if enumerable_iterator {
            let mut iterator =
                self.builtin_type(if owner_name == "System.Collections.IEnumerable" {
                    "System.Collections.IEnumerator"
                } else {
                    "System.Collections.Generic.IEnumerator`1"
                });
            iterator.generic_args = owner.generic_args.clone();
            (TypeSig::MVar(0), vec![iterator])
        } else {
            (result, vec![])
        };
        let method = ExternalMethod {
            owner,
            name: name.into(),
            signature: sig(parameters, result),
            assembly: usize::MAX,
            method_args,
            method_token: None,
        };
        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), &receiver)?;
        let receiver = if let CallTarget::Managed(method) = &target {
            let owner = TypeHandle {
                assembly: method.assembly,
                token: self.assembly(method.assembly)?.method(method.token)?.owner,
                generic_args: (method.type_args.clone()).into(),
            };
            if self.is_value_type(&owner)? {
                match &receiver {
                    Value::Object(object)
                        if matches!(self.heap.get(*object)?, ObjectData::Boxed { .. }) =>
                    {
                        Value::ByRef(ManagedByRef::Boxed(*object))
                    }
                    _ => receiver,
                }
            } else {
                receiver
            }
        } else {
            receiver
        };
        let mut call_args = vec![receiver];
        call_args.extend_from_slice(args);
        self.invoke_target(target, call_args)
    }
    pub(crate) fn linq_enumerator(
        &mut self,
        source: Value,
        element: &TypeHandle,
    ) -> VmResult<Value> {
        self.linq_interface(
            source,
            "System.Collections.Generic.IEnumerable`1",
            vec![element.clone()],
            "GetEnumerator",
            vec![],
            TypeSig::Object,
            &[],
        )?
        .ok_or_else(|| invalid("GetEnumerator returned void").into())
    }
    pub(crate) fn linq_next(&mut self, enumerator: &Value) -> VmResult<bool> {
        Ok(self
            .linq_interface(
                enumerator.clone(),
                "System.Collections.IEnumerator",
                vec![],
                "MoveNext",
                vec![],
                TypeSig::Bool,
                &[],
            )?
            .ok_or_else(|| invalid("MoveNext returned void"))?
            .as_i32()?
            != 0)
    }
    pub(crate) fn linq_current(
        &mut self,
        enumerator: &Value,
        element: &TypeHandle,
    ) -> VmResult<Value> {
        self.linq_interface(
            enumerator.clone(),
            "System.Collections.Generic.IEnumerator`1",
            vec![element.clone()],
            "get_Current",
            vec![],
            TypeSig::Var(0),
            &[],
        )?
        .ok_or_else(|| invalid("Current returned void").into())
    }
    pub(crate) fn linq_dispose(&mut self, enumerator: Value) -> VmResult<()> {
        if !matches!(enumerator, Value::Null) {
            self.linq_interface(
                enumerator,
                "System.IDisposable",
                vec![],
                "Dispose",
                vec![],
                TypeSig::Void,
                &[],
            )?;
        }
        Ok(())
    }
    pub(crate) fn linq_delegate(&mut self, delegate: Value, args: &[Value]) -> VmResult<Value> {
        let owner = self.value_type(&delegate)?;
        let method = ExternalMethod {
            owner,
            name: "Invoke".into(),
            signature: sig(vec![TypeSig::Object; args.len()], TypeSig::Object),
            assembly: usize::MAX,
            method_args: vec![],
            method_token: None,
        };
        let mark = self.transient_roots.len();
        self.transient_roots.push(delegate.clone());
        self.transient_roots.extend_from_slice(args);
        let mut values = vec![delegate];
        values.extend_from_slice(args);
        let result = self
            .delegate_call(&method, &values)
            .and_then(|v| v.ok_or_else(|| invalid("LINQ delegate returned void").into()));
        self.transient_roots.truncate(mark);
        result
    }

    pub(crate) fn linq_equal(
        &mut self, element: &TypeHandle, left: &Value, right: &Value, comparer: &Value,
    ) -> VmResult<bool> {
        if matches!(comparer, Value::Null) && *element == TypeHandle::builtin(8)
            && let (Value::I32(a), Value::I32(b)) = (left, right)
        {
            return Ok(a == b);
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend([left.clone(), right.clone(), comparer.clone()]);
        let result = (|| {
            if !matches!(comparer, Value::Null) {
                return Ok(self.linq_interface(comparer.clone(), "System.Collections.Generic.IEqualityComparer`1",
                    vec![element.clone()], "Equals", vec![TypeSig::Var(0), TypeSig::Var(0)], TypeSig::Bool,
                    &[left.clone(), right.clone()])?.ok_or_else(|| invalid("comparer returned void"))?.as_i32()? != 0);
            }
            if let Some(inner) = self.nullable_inner(element)? {
                let (lh, l) = self.nullable_parts(left)?;
                let (rh, r) = self.nullable_parts(right)?;
                return if lh && rh { self.linq_equal(&inner, &l, &r, &Value::Null) } else { Ok(lh == rh) };
            }
            if matches!(left, Value::Null) || matches!(right, Value::Null) {
                return Ok(matches!((left, right), (Value::Null, Value::Null)));
            }
            if !element.is_builtin() || *element == TypeHandle::builtin(28)
                || self.base_type_name(element)? == "System.Security.PermissionSet" {
                let mut equatable = self.builtin_type("System.IEquatable`1");
                equatable.generic_args = (vec![element.clone()]).into();
                let receiver = self.box_for_type(left.clone(), element)?;
                self.transient_roots.push(receiver.clone());
                if self.type_assignable(element, &equatable)? {
                    return Ok(self.linq_interface(receiver, "System.IEquatable`1", vec![element.clone()],
                        "Equals", vec![TypeSig::Var(0)], TypeSig::Bool, std::slice::from_ref(right))?
                        .ok_or_else(|| invalid("Equals returned void"))?.as_i32()? != 0);
                }
                let other = self.box_for_type(right.clone(), element)?;
                self.transient_roots.push(other.clone());
                return self.comparer_object_equal(&receiver, &other);
            }
            self.intrinsic_equal(left, right)
        })();
        self.transient_roots.truncate(mark);
        result
    }
    pub(crate) fn linq_hash(
        &mut self,
        element: &TypeHandle,
        value: &Value,
        comparer: &Value,
    ) -> VmResult<i32> {
        if matches!(value, Value::Null)
            || self.nullable_inner(element)?.is_some() && !self.nullable_parts(value)?.0
        {
            return Ok(0);
        }
        if matches!(comparer, Value::Null) {
            if *element == TypeHandle::builtin(8) && let Value::I32(key) = value {
                return Ok(*key);
            }
            return self.modern_hash(value, element);
        }
        Ok(self
            .linq_interface(
                comparer.clone(),
                "System.Collections.Generic.IEqualityComparer`1",
                vec![element.clone()],
                "GetHashCode",
                vec![TypeSig::Var(0)],
                TypeSig::I4,
                std::slice::from_ref(value),
            )?
            .ok_or_else(|| invalid("comparer hash returned void"))?
            .as_i32()?)
    }

    fn linq_enumerable_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Value> {
        if let Some(result) = self.linq_completion_enumerable(e, args) {
            return result;
        }
        if let Some(result) = self.linq_modern_enumerable(e, args) {
            return result;
        }
        if let Some(result) = self.linq_sequence_enumerable(e, args) {
            return result;
        }
        if self.game_host {
            self.linq_classic_signature(e, args)?;
        }
        if let Some(result) = self.linq_advanced_enumerable(e, args) {
            return result;
        }
        match (e.name.as_str(), args.len()) {
            ("AsEnumerable", 1) => return Ok(args[0].clone()),
            ("Empty", 0) => {
                let t = self.linq_generic(e, 0)?;
                return Ok(self.arr_empty(&t)?);
            }
            ("Range", 2) => {
                let start = args[0].as_i32()?;
                let count = args[1].as_i32()?;
                if count < 0 || i64::from(start) + i64::from(count) - 1 > i64::from(i32::MAX) {
                    return Err(managed("System.ArgumentOutOfRangeException", "count").into());
                }
                return Ok(self.linq_plan(
                    RANGE,
                    TypeHandle::builtin(8),
                    TypeHandle::builtin(8),
                    vec![(SOURCE, Value::I32(start)), (NUMBER, Value::I32(count))],
                )?);
            }
            ("Repeat", 2) => {
                let t = self.linq_generic(e, 0)?;
                let count = args[1].as_i32()?;
                if count < 0 {
                    return Err(managed("System.ArgumentOutOfRangeException", "count").into());
                }
                return Ok(self.linq_plan(
                    REPEAT,
                    t.clone(),
                    t,
                    vec![(SOURCE, args[0].clone()), (NUMBER, Value::I32(count))],
                )?);
            }
            _ => {}
        }
        let supported = matches!(
            e.name.as_str(),
            "Where"
                | "Select"
                | "Take"
                | "Skip"
                | "Concat"
                | "SelectMany"
                | "Distinct"
                | "DefaultIfEmpty"
                | "Any"
                | "All"
                | "Count"
                | "LongCount"
                | "First"
                | "FirstOrDefault"
                | "Single"
                | "SingleOrDefault"
                | "Last"
                | "LastOrDefault"
                | "ElementAt"
                | "ElementAtOrDefault"
                | "ToArray"
                | "ToList"
                | "Contains"
                | "Aggregate"
                | "Sum"
                | "Average"
                | "Min"
                | "Max"
        );
        if !supported || args.is_empty() {
            return Err(unsupported(e));
        }
        not_null(&args[0], "source")?;
        let source_type = self.linq_parameter_type(e, 0)?;
        let input = source_type
            .generic_args
            .first()
            .cloned()
            .ok_or_else(|| unsupported(e))?;
        match (e.name.as_str(), args.len()) {
            ("Where" | "Select", 2) => {
                not_null(
                    &args[1],
                    if e.name == "Where" {
                        "predicate"
                    } else {
                        "selector"
                    },
                )?;
                let function_type = self.linq_parameter_type(e, 1)?;
                let indexed = match self.base_type_name(&function_type)?.as_str() {
                    "System.Func`2" => false,
                    "System.Func`3" => true,
                    _ => return Err(unsupported(e)),
                };
                let output = if e.name == "Where" {
                    input.clone()
                } else {
                    self.linq_generic(e, 1)?
                };
                let result = self.linq_plan(
                    if e.name == "Where" { WHERE } else { SELECT },
                    output,
                    input,
                    vec![(SOURCE, args[0].clone()), (FUNCTION, args[1].clone())],
                )?;
                self.linq_put(result.as_object()?, INDEXED, Value::I32(i32::from(indexed)))?;
                Ok(result)
            }
            ("Take" | "Skip", 2) if matches!(e.signature.params[1], TypeSig::I4) => {
                let count = args[1].as_i32()?.max(0);
                Ok(self.linq_plan(
                    if e.name == "Take" { TAKE } else { SKIP },
                    input.clone(),
                    input,
                    vec![(SOURCE, args[0].clone()), (NUMBER, Value::I32(count))],
                )?)
            }
            ("Concat", 2) => {
                not_null(&args[1], "second")?;
                Ok(self.linq_plan(
                    CONCAT,
                    input.clone(),
                    input,
                    vec![(SOURCE, args[0].clone()), (SECOND, args[1].clone())],
                )?)
            }
            ("SelectMany", 2 | 3) => {
                not_null(&args[1], "selector")?;
                if args.len() == 3 {
                    not_null(&args[2], "resultSelector")?;
                }
                let function_type = self.linq_parameter_type(e, 1)?;
                let indexed = match self.base_type_name(&function_type)?.as_str() {
                    "System.Func`2" => false,
                    "System.Func`3" => true,
                    _ => return Err(unsupported(e)),
                };
                let inner = self.linq_generic(e, 1)?;
                let output = if args.len() == 3 {
                    self.linq_generic(e, 2)?
                } else {
                    inner.clone()
                };
                let result = self.linq_plan(
                    SELECT_MANY,
                    output,
                    input,
                    vec![
                        (SOURCE, args[0].clone()),
                        (FUNCTION, args[1].clone()),
                        (INNER_TYPE, Value::Token(RuntimeToken::Type(inner.into()))),
                        (RESULT_FUNCTION, args.get(2).cloned().unwrap_or(Value::Null)),
                    ],
                )?;
                self.linq_put(result.as_object()?, INDEXED, Value::I32(i32::from(indexed)))?;
                Ok(result)
            }
            ("Distinct", 1 | 2) => Ok(self.linq_plan(
                DISTINCT,
                input.clone(),
                input,
                vec![
                    (SOURCE, args[0].clone()),
                    (COMPARER, args.get(1).cloned().unwrap_or(Value::Null)),
                ],
            )?),
            ("DefaultIfEmpty", 1 | 2) => {
                let default = match args.get(1) {
                    Some(v) => v.clone(),
                    None => self.default_value(&input)?,
                };
                Ok(self.linq_plan(
                    DEFAULT_IF_EMPTY,
                    input.clone(),
                    input,
                    vec![(SOURCE, args[0].clone()), (SECOND, default)],
                )?)
            }
            _ => self.linq_terminal(e, args, &input),
        }
    }

    fn linq_cursor_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        let object = self.deref(&args[0])?.as_object()?;
        let ty = self.object_type_data(self.heap.get(object)?);
        if let Some(result) = self.linq_advanced_object(e, args, object, &ty) {
            return result;
        }
        let element = ty.generic_args[0].clone();
        match (
            self.base_type_name(&ty)?.as_str(),
            e.name.as_str(),
            args.len(),
        ) {
            ("UnityClr.LinqEnumerable`1" | "UnityClr.LinqOrdered`1", "GetEnumerator", 1) => {
                let current = self.default_value(&element)?;
                let cursor = self.linq_object(
                    "UnityClr.LinqEnumerator`1",
                    element,
                    vec![
                        (PLAN, Value::Object(object)),
                        (CURRENT, current),
                        (INDEX, Value::I32(-1)),
                        (PHASE, Value::I32(0)),
                        (DONE, Value::I32(0)),
                    ],
                )?;
                Ok(Some(Value::Object(cursor)))
            }
            ("UnityClr.LinqEnumerator`1", "MoveNext", 1) => {
                let plan = self.linq_get(object, PLAN)?.as_object()?;
                let op = self.linq_number(plan, OP)?;
                let indexed = self.linq_number(plan, INDEXED)? != 0;
                let iterator_finally = (matches!(op, WHERE | SELECT) && indexed)
                    || (op == SELECT_MANY && !self.linq_single_selector(plan)?)
                    || advanced::has_finally(op)
                    || modern_sequence::has_finally(op)
                    || completion::has_finally(op)
                    || sequence::has_finally(op);
                let moved = self.linq_move_next(object);
                let moved = if moved.is_err() && iterator_finally {
                    // Yield-generated overloads have a fault/finally cleanup on
                    // MoveNext itself, even when a caller neglects Dispose.
                    self.complete_with_cleanup(moved, &[Value::Object(object)], |runtime| {
                        runtime.linq_cursor_dispose(object)
                    })
                } else {
                    moved
                }?;
                Ok(Some(Value::I32(i32::from(moved))))
            }
            ("UnityClr.LinqEnumerator`1", "get_Current", 1) => {
                let value = self.linq_get(object, CURRENT)?;
                Ok(Some(
                    if self.base_type_name(&e.owner)? == "System.Collections.IEnumerator" {
                        self.box_for_type(value, &element)?
                    } else {
                        value
                    },
                ))
            }
            ("UnityClr.LinqEnumerator`1", "Dispose", 1) => {
                self.linq_cursor_dispose(object)?;
                Ok(None)
            }
            ("UnityClr.LinqEnumerator`1", "Reset", 1) => Err(managed(
                "System.NotSupportedException",
                "LINQ enumerators cannot be reset",
            )
            .into()),
            _ => Err(unsupported(e)),
        }
    }
    fn linq_single_selector(&self, plan: ObjectRef) -> Result<bool> {
        Ok(self.linq_number(plan, OP)? == SELECT_MANY
            && self.linq_number(plan, INDEXED)? == 0
            && matches!(self.linq_get(plan, RESULT_FUNCTION)?, Value::Null))
    }
    fn linq_cursor_dispose(&mut self, cursor: ObjectRef) -> VmResult<()> {
        if self.linq_number(cursor, DONE)? != 0 {
            return Ok(());
        }
        self.linq_put(cursor, DONE, Value::I32(1))?;
        let inner = self.linq_get(cursor, INNER_ENUMERATOR)?;
        let outer = self.linq_get(cursor, ENUMERATOR)?;
        let third = self.linq_get(cursor, modern_sequence::THIRD_ENUMERATOR)?;
        // The single-selector implementation releases sequentially. The
        // indexed/result-selector overloads use nested foreach finally blocks,
        // releasing the outer source even when inner Dispose throws.
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([inner.clone(), outer.clone(), third.clone()]);
        self.linq_put(cursor, INNER_ENUMERATOR, Value::Null)?;
        self.linq_put(cursor, ENUMERATOR, Value::Null)?;
        self.linq_put(cursor, modern_sequence::THIRD_ENUMERATOR, Value::Null)?;
        let first = self.linq_dispose(third);
        let first = self.complete_with_cleanup(first, std::slice::from_ref(&inner), |runtime| {
            runtime.linq_dispose(inner.clone())
        });
        let plan = self.linq_get(cursor, PLAN)?.as_object()?;
        let result = if self.linq_single_selector(plan)? {
            first.and_then(|_| self.linq_dispose(outer.clone()))
        } else {
            self.complete_with_cleanup(first, std::slice::from_ref(&outer), |runtime| {
                if sequence::raw_iterator(runtime.linq_number(plan, OP)?) {
                    runtime.linq_raw_dispose(outer.clone())
                } else {
                    runtime.linq_dispose(outer.clone())
                }
            })
        };
        self.transient_roots.truncate(mark);
        let ty = self.object_type_data(self.heap.get(cursor)?);
        let default = self.default_value(&ty.generic_args[0])?;
        self.linq_put(cursor, CURRENT, default)?;
        self.linq_put(cursor, OUTER, Value::Null)?;
        self.linq_put(cursor, SEEN, Value::Null)?;
        self.linq_put(cursor, SEEN_HASHES, Value::Null)?;
        self.linq_advanced_dispose(cursor)?;
        self.linq_put(cursor, modern_sequence::BUFFER_DATA, Value::Null)?;
        self.linq_completion_dispose(cursor)?;
        result
    }
    fn linq_source_cursor(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        input: &TypeHandle,
    ) -> VmResult<Value> {
        let mut enumerator = self.linq_get(cursor, ENUMERATOR)?;
        if matches!(enumerator, Value::Null) {
            enumerator = self.linq_enumerator(self.linq_get(plan, SOURCE)?, input)?;
            self.linq_put(cursor, ENUMERATOR, enumerator.clone())?;
        }
        Ok(enumerator)
    }
    fn linq_yield(&mut self, cursor: ObjectRef, value: Value) -> VmResult<bool> {
        self.linq_put(cursor, CURRENT, value)?;
        Ok(true)
    }
    fn linq_increment(&mut self, cursor: ObjectRef) -> VmResult<i32> {
        let index = self
            .linq_number(cursor, INDEX)?
            .checked_add(1)
            .ok_or_else(overflow)?;
        self.linq_put(cursor, INDEX, Value::I32(index))?;
        Ok(index)
    }

    fn linq_move_next(&mut self, cursor: ObjectRef) -> VmResult<bool> {
        if self.linq_number(cursor, DONE)? != 0 {
            return Ok(false);
        }
        let plan = self.linq_get(cursor, PLAN)?.as_object()?;
        let op = self.linq_number(plan, OP)?;
        let input = self.linq_type(plan, INPUT_TYPE)?;
        if let Some(result) = self.linq_completion_move(cursor, plan, op, &input) {
            return result;
        }
        if let Some(result) = self.linq_modern_move(cursor, plan, op, &input) {
            return result;
        }
        if let Some(result) = self.linq_sequence_move(cursor, plan, op, &input) {
            return result;
        }
        if let Some(result) = self.linq_advanced_move(cursor, plan, op, &input) {
            return result;
        }
        if op == EMPTY {
            self.linq_cursor_dispose(cursor)?;
            return Ok(false);
        }
        if op == RANGE || op == REPEAT {
            let index = self.linq_number(cursor, INDEX)?;
            let count = self.linq_number(plan, NUMBER)?;
            if i64::from(index) + 1 < i64::from(count) {
                let next = self.linq_increment(cursor)?;
                let value = if op == RANGE {
                    Value::I32(self.linq_get(plan, SOURCE)?.as_i32()? + next)
                } else {
                    self.linq_get(plan, SOURCE)?
                };
                return self.linq_yield(cursor, value);
            }
            self.linq_cursor_dispose(cursor)?;
            return Ok(false);
        }
        if op == TAKE
            && i64::from(self.linq_number(cursor, INDEX)?) + 1
                >= i64::from(self.linq_number(plan, NUMBER)?)
        {
            self.linq_cursor_dispose(cursor)?;
            return Ok(false);
        }
        let mut enumerator = self.linq_source_cursor(cursor, plan, &input)?;
        if op == SKIP && self.linq_number(cursor, PHASE)? == 0 {
            self.linq_put(cursor, PHASE, Value::I32(1))?;
            for _ in 0..self.linq_number(plan, NUMBER)? {
                if !self.linq_next(&enumerator)? {
                    self.linq_cursor_dispose(cursor)?;
                    return Ok(false);
                }
            }
        }
        if op == SELECT_MANY {
            let inner_type = self.linq_type(plan, INNER_TYPE)?;
            loop {
                let inner = self.linq_get(cursor, INNER_ENUMERATOR)?;
                if !matches!(inner, Value::Null) {
                    if self.linq_next(&inner)? {
                        let value = self.linq_current(&inner, &inner_type)?;
                        self.linq_put(cursor, CURRENT, value.clone())?;
                        let selector = self.linq_get(plan, RESULT_FUNCTION)?;
                        let value = if matches!(selector, Value::Null) {
                            value
                        } else {
                            self.linq_delegate(selector, &[self.linq_get(cursor, OUTER)?, value])?
                        };
                        return self.linq_yield(cursor, value);
                    }
                    self.linq_put(cursor, INNER_ENUMERATOR, Value::Null)?;
                    self.linq_dispose(inner)?;
                }
                if !self.linq_next(&enumerator)? {
                    self.linq_cursor_dispose(cursor)?;
                    return Ok(false);
                }
                let outer = self.linq_current(&enumerator, &input)?;
                self.linq_put(cursor, OUTER, outer.clone())?;
                let mut values = vec![outer];
                if self.linq_number(plan, INDEXED)? != 0 {
                    values.push(Value::I32(self.linq_increment(cursor)?));
                }
                let inner_source = self.linq_delegate(self.linq_get(plan, FUNCTION)?, &values)?;
                // A null projected sequence fails when enumerated, not when the query is created.
                let mark = self.transient_roots.len();
                self.transient_roots.push(inner_source.clone());
                let inner = self.linq_enumerator(inner_source, &inner_type);
                self.transient_roots.truncate(mark);
                self.linq_put(cursor, INNER_ENUMERATOR, inner?)?;
            }
        }
        loop {
            if !self.linq_next(&enumerator)? {
                if op == CONCAT && self.linq_number(cursor, PHASE)? == 0 {
                    self.linq_put(cursor, PHASE, Value::I32(1))?;
                    self.linq_put(cursor, ENUMERATOR, Value::Null)?;
                    self.linq_dispose(enumerator)?;
                    enumerator = self.linq_enumerator(self.linq_get(plan, SECOND)?, &input)?;
                    self.linq_put(cursor, ENUMERATOR, enumerator.clone())?;
                    continue;
                }
                if op == DEFAULT_IF_EMPTY && self.linq_number(cursor, PHASE)? == 0 {
                    self.linq_put(cursor, PHASE, Value::I32(1))?;
                    return self.linq_yield(cursor, self.linq_get(plan, SECOND)?);
                }
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            let value = self.linq_current(&enumerator, &input)?;
            // Current keeps even a freshly allocated value from a user-defined
            // enumerator alive while predicates/comparers execute managed code.
            self.linq_put(cursor, CURRENT, value.clone())?;
            match op {
                WHERE | SELECT => {
                    let mut values = vec![value.clone()];
                    if self.linq_number(plan, INDEXED)? != 0 {
                        values.push(Value::I32(self.linq_increment(cursor)?));
                    }
                    let projected = self.linq_delegate(self.linq_get(plan, FUNCTION)?, &values)?;
                    if op == SELECT {
                        return self.linq_yield(cursor, projected);
                    }
                    if projected.as_i32()? != 0 {
                        return Ok(true);
                    }
                }
                DISTINCT => {
                    let mut seen = self.linq_get(cursor, SEEN)?;
                    if matches!(seen, Value::Null) {
                        seen = Value::Object(self.heap.allocate(ObjectData::Array {
                            element_type: input.clone(),
                            lengths: vec![0],
                            lower_bounds: vec![0],
                            elements: Elements::new(),
                        })?);
                        self.linq_put(cursor, SEEN, seen.clone())?;
                        let hashes = self.heap.allocate(ObjectData::Array {
                            element_type: TypeHandle::builtin(8),
                            lengths: vec![0],
                            lower_bounds: vec![0],
                            elements: Elements::new(),
                        })?;

                        self.linq_put(cursor, SEEN_HASHES, Value::Object(hashes))?;
                    }
                    let seen_ref = seen.as_object()?;
                    let previous = match self.heap.get(seen_ref)? {
                        ObjectData::Array { elements, .. } => elements.to_vec(),
                        _ => return Err(invalid("LINQ distinct history is invalid").into()),
                    };
                    let comparer = self.linq_get(plan, COMPARER)?;
                    let hash = self.linq_hash(&input, &value, &comparer)?;
                    let hashes_ref = self.linq_get(cursor, SEEN_HASHES)?.as_object()?;
                    let hashes = match self.heap.get(hashes_ref)? {
                        ObjectData::Array { elements, .. } => elements.to_vec(),
                        _ => return Err(invalid("LINQ distinct hashes are invalid").into()),
                    };
                    let mut duplicate = false;
                    for (item, previous_hash) in previous.iter().zip(hashes.iter()) {
                        if previous_hash.as_i32()? == hash
                            && self.linq_equal(&input, &item, &value, &comparer)?
                        {
                            duplicate = true;
                            break;
                        }
                    }
                    if !duplicate {
                        if let ObjectData::Array {
                            elements, lengths, ..
                        } = self.heap.get_mut(seen_ref)?
                        {
                            elements.push(value)?;
                            lengths[0] = elements.len();
                        }
                        if let ObjectData::Array {
                            elements, lengths, ..
                        } = self.heap.get_mut(hashes_ref)?
                        {
                            elements.push(Value::I32(hash))?;
                            lengths[0] = elements.len();
                        }
                        return Ok(true);
                    }
                }
                TAKE => {
                    self.linq_increment(cursor)?;
                    return Ok(true);
                }
                DEFAULT_IF_EMPTY => {
                    self.linq_put(cursor, PHASE, Value::I32(1))?;
                    return Ok(true);
                }
                SKIP | CONCAT => return Ok(true),
                _ => return Err(invalid("invalid LINQ plan operation").into()),
            }
        }
    }

    fn linq_terminal(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        input: &TypeHandle,
    ) -> VmResult<Value> {
        let name = e.name.as_str();
        let sequence_end = matches!(
            name,
            "First" | "FirstOrDefault" | "Single" | "SingleOrDefault" | "Last" | "LastOrDefault"
        );
        let predicate = if matches!(name, "Any" | "Count" | "LongCount") || sequence_end {
            if args.len() == 2 {
                let t = self.linq_parameter_type(e, 1)?;
                if self.base_type_name(&t)? != "System.Func`2" {
                    return Err(unsupported(e));
                }
                not_null(&args[1], "predicate")?;
                Some(args[1].clone())
            } else if args.len() == 1 {
                None
            } else {
                return Err(unsupported(e));
            }
        } else if name == "All" && args.len() == 2 {
            not_null(&args[1], "predicate")?;
            Some(args[1].clone())
        } else {
            None
        };
        let numeric = matches!(name, "Sum" | "Average" | "Min" | "Max");
        let mut number_type = input.clone();
        let mut selector = None;
        if numeric {
            if args.len() == 2 {
                not_null(&args[1], "selector")?;
                let t = self.linq_parameter_type(e, 1)?;
                if self.base_type_name(&t)? != "System.Func`2" {
                    return Err(unsupported(e));
                }
                number_type = t
                    .generic_args
                    .last()
                    .cloned()
                    .ok_or_else(|| unsupported(e))?;
                selector = Some(args[1].clone());
            } else if args.len() != 1 {
                return Err(unsupported(e));
            }
            if number_type != TypeHandle::builtin(8) && number_type != TypeHandle::builtin(10) {
                return Err(unsupported(e));
            }
        }
        let aggregate = name == "Aggregate";
        let mut aggregate_function = None;
        let mut aggregate_result = None;
        let mut accumulated = self.default_value(input)?;
        let mut found = false;
        if aggregate {
            let function_index = match args.len() {
                2 => 1,
                3 | 4 => 2,
                _ => return Err(unsupported(e)),
            };
            not_null(&args[function_index], "func")?;
            aggregate_function = Some(args[function_index].clone());
            if function_index == 2 {
                accumulated = args[1].clone();
                found = true;
            }
            if args.len() == 4 {
                not_null(&args[3], "resultSelector")?;
                aggregate_result = Some(args[3].clone());
            }
        }
        let element_at = matches!(name, "ElementAt" | "ElementAtOrDefault");
        let requested_index = if element_at {
            if args.len() != 2 || !matches!(e.signature.params[1], TypeSig::I4) {
                return Err(unsupported(e));
            }
            let n = args[1].as_i32()?;
            if n < 0 {
                return if name == "ElementAtOrDefault" {
                    Ok(self.default_value(input)?)
                } else {
                    Err(managed("System.ArgumentOutOfRangeException", "index").into())
                };
            }
            n
        } else {
            0
        };
        let contains = name == "Contains";
        if contains && !(2..=3).contains(&args.len()) {
            return Err(unsupported(e));
        }
        let materialize = matches!(name, "ToArray" | "ToList");
        if materialize && args.len() != 1 {
            return Err(unsupported(e));
        }
        if !sequence_end
            && predicate.is_none()
            && !matches!(name, "Any" | "Count" | "LongCount")
            && !numeric
            && !aggregate
            && !element_at
            && !contains
            && !materialize
        {
            return Err(unsupported(e));
        }
        // Count and the default Contains overload honor user ICollection<T>
        // implementations. Supplying a comparer explicitly requests LINQ's own
        // equality loop. Builtin collections use the same typed equality loop.
        if (name == "Count" && args.len() == 1) || (contains && args.len() == 2) {
            let actual = self.value_type(&args[0])?;
            let mut collection = self.builtin_type("System.Collections.Generic.ICollection`1");
            collection.generic_args = (vec![input.clone()]).into();
            if (!contains || !actual.is_builtin()) && self.type_assignable(&actual, &collection)? {
                let result = if contains {
                    self.linq_interface(
                        args[0].clone(),
                        "System.Collections.Generic.ICollection`1",
                        vec![input.clone()],
                        "Contains",
                        vec![TypeSig::Var(0)],
                        TypeSig::Bool,
                        &[args[1].clone()],
                    )?
                } else {
                    self.linq_interface(
                        args[0].clone(),
                        "System.Collections.Generic.ICollection`1",
                        vec![input.clone()],
                        "get_Count",
                        vec![],
                        TypeSig::I4,
                        &[],
                    )?
                };
                return result.ok_or_else(|| invalid("collection method returned void").into());
            }
        }
        if (name == "Count" && args.len() == 1) || (contains && args.len() == 2) {
            if let Some(source) = self.linq_shuffle_source(&args[0])? {
                let mut forwarded = args.to_vec();
                forwarded[0] = source;
                return self.linq_terminal(e, &forwarded, input);
            }
        }
        if name == "Any" && args.len() == 1 {
            if let Some(source) = self.linq_shuffle_source(&args[0])? {
                if let Some(count) = self.linq_completion_count(&source, input)? {
                    return Ok(Value::I32(i32::from(count != 0)));
                }
            }
        }
        let enumerator = self.linq_enumerator(args[0].clone(), input)?;
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([enumerator.clone(), accumulated.clone(), Value::Null]);
        let acc_root = mark + 1;
        let current_root = mark + 2;
        let mut values = Vec::new();
        let mut count = 0i64;
        let mut sum = 0i64;
        let mut extremum = 0i64;
        let mut index = 0i64;
        let result: VmResult<Value> = (|| {
            while self.linq_next(&enumerator)? {
                if element_at && index != i64::from(requested_index) {
                    index += 1;
                    continue;
                }
                let needs_current =
                    predicate.is_some() || !matches!(name, "Any" | "Count" | "LongCount");
                let mut value = if needs_current {
                    self.linq_current(&enumerator, input)?
                } else {
                    Value::Null
                };
                self.transient_roots[current_root] = value.clone();
                let matches = if let Some(predicate) = &predicate {
                    self.linq_delegate(predicate.clone(), std::slice::from_ref(&value))?
                        .as_i32()?
                        != 0
                } else {
                    true
                };
                if name == "All" {
                    if !matches {
                        return Ok(Value::I32(0));
                    }
                    continue;
                }
                if !matches {
                    continue;
                }
                if name == "Any" {
                    return Ok(Value::I32(1));
                }
                if name == "Count" || name == "LongCount" {
                    count = count.checked_add(1).ok_or_else(overflow)?;
                    if name == "Count" && count > i64::from(i32::MAX) {
                        return Err(overflow().into());
                    }
                    continue;
                }
                if sequence_end {
                    if name.starts_with("First") {
                        return Ok(value);
                    }
                    if name.starts_with("Single") && found {
                        return Err(managed(
                            "System.InvalidOperationException",
                            "Sequence contains more than one matching element",
                        )
                        .into());
                    }
                    found = true;
                    accumulated = value;
                    self.transient_roots[acc_root] = accumulated.clone();
                    continue;
                }
                if element_at {
                    if index == i64::from(requested_index) {
                        return Ok(value);
                    }
                    index += 1;
                    continue;
                }
                if contains {
                    if self.linq_equal(
                        input,
                        &value,
                        &args[1],
                        args.get(2).unwrap_or(&Value::Null),
                    )? {
                        return Ok(Value::I32(1));
                    }
                    continue;
                }
                if materialize {
                    self.transient_roots.push(value.clone());
                    values.push(value);
                    continue;
                }
                if aggregate {
                    accumulated = if found {
                        self.linq_delegate(
                            aggregate_function.clone().unwrap(),
                            &[accumulated.clone(), value],
                        )?
                    } else {
                        found = true;
                        value
                    };
                    self.transient_roots[acc_root] = accumulated.clone();
                    continue;
                }
                if let Some(selector) = &selector {
                    value = self.linq_delegate(selector.clone(), &[value])?;
                }
                let number = if number_type == TypeHandle::builtin(8) {
                    i64::from(value.as_i32()?)
                } else {
                    value.as_i64()?
                };
                if name == "Min" || name == "Max" {
                    extremum = if !found
                        || (name == "Min" && number < extremum)
                        || (name == "Max" && number > extremum)
                    {
                        number
                    } else {
                        extremum
                    };
                } else {
                    sum = sum.checked_add(number).ok_or_else(overflow)?;
                    if name == "Sum"
                        && number_type == TypeHandle::builtin(8)
                        && i32::try_from(sum).is_err()
                    {
                        return Err(overflow().into());
                    }
                }
                count = count.checked_add(1).ok_or_else(overflow)?;
                found = true;
            }
            match name {
                "Any" | "Contains" => Ok(Value::I32(0)),
                "All" => Ok(Value::I32(1)),
                "Count" => Ok(Value::I32(count as i32)),
                "LongCount" => Ok(Value::I64(count)),
                "ElementAt" => Err(managed("System.ArgumentOutOfRangeException", "index").into()),
                "ElementAtOrDefault" => Ok(self.default_value(input)?),
                "First" | "Single" | "Last" | "FirstOrDefault" | "SingleOrDefault"
                | "LastOrDefault" => {
                    if found {
                        Ok(accumulated.clone())
                    } else if name.ends_with("OrDefault") {
                        Ok(self.default_value(input)?)
                    } else {
                        Err(no_elements().into())
                    }
                }
                "Aggregate" => {
                    if found {
                        Ok(accumulated.clone())
                    } else {
                        Err(no_elements().into())
                    }
                }
                "Average" => {
                    if count == 0 {
                        Err(no_elements().into())
                    } else {
                        Ok(Value::F64(sum as f64 / count as f64))
                    }
                }
                "Sum" | "Min" | "Max" => {
                    if name != "Sum" && !found {
                        return Err(no_elements().into());
                    }
                    let n = if name == "Sum" { sum } else { extremum };
                    Ok(if number_type == TypeHandle::builtin(8) {
                        Value::I32(n as i32)
                    } else {
                        Value::I64(n)
                    })
                }
                "ToArray" | "ToList" => Ok(Value::Null),
                _ => Err(unsupported(e)),
            }
        })();
        // Like a managed using/finally, Dispose runs on normal completion,
        // short circuit and faults. Preserve first-pass exception/filter state:
        // no artificial catch boundary is inserted around the enumeration.
        if let Ok(value) = &result {
            self.transient_roots.push(value.clone());
        }
        if let Err(Trap::Exception(object)) = &result {
            self.transient_roots.push(Value::Object(*object));
        }
        let result = self
            .complete_with_cleanup(result, std::slice::from_ref(&enumerator), |runtime| {
                runtime.linq_dispose(enumerator.clone())
            })
            .and_then(|value| {
                if let Some(selector) = aggregate_result {
                    return self.linq_delegate(selector, &[value]);
                }
                if name == "ToArray" {
                    return Ok(Value::Object(self.heap.allocate(ObjectData::Array {
                        element_type: input.clone(),
                        lengths: vec![values.len()],
                        lower_bounds: vec![0],
                        elements: values.into(),
                    })?));
                }
                if name == "ToList" {
                    let mut ty = self.builtin_type("System.Collections.Generic.List`1");
                    ty.generic_args = (vec![input.clone()]).into();
                    let list = Value::Object(self.heap.allocate(ObjectData::Instance {
                        ty,
                        fields: crate::value::FieldMap::new(),
                    })?);
                    self.transient_roots.push(list.clone());
                    self.linq_interface(
                        list.clone(),
                        "System.Collections.Generic.List`1",
                        vec![input.clone()],
                        ".ctor",
                        vec![],
                        TypeSig::Void,
                        &[],
                    )?;
                    for value in values {
                        self.linq_interface(
                            list.clone(),
                            "System.Collections.Generic.List`1",
                            vec![input.clone()],
                            "Add",
                            vec![TypeSig::Var(0)],
                            TypeSig::Void,
                            &[value],
                        )?;
                    }
                    return Ok(list);
                }
                Ok(value)
            });
        self.transient_roots.truncate(mark);
        result
    }
}
