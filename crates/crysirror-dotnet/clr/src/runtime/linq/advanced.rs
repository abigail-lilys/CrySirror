//! Buffered ordering/grouping and streaming joins. Every retained managed
//! value lives in a traced object or an explicit transient root. Sorting caches
//! each key once, uses a stable fallible merge, and meters native comparisons.
use super::*;
use std::cmp::Ordering;

const ORDER: i32 = 11;
const GROUP: i32 = 12;
const JOIN: i32 = 13;
const GROUP_JOIN: i32 = 14;
pub(super) const REVERSE: i32 = 15;
const BUFFER: i32 = 16;
pub(super) const KEY_TYPE: u32 = 0xfa10_0101;
const ELEMENT_TYPE: u32 = 0xfa10_0102;
const ELEMENT_SELECTOR: u32 = 0xfa10_0103;
pub(super) const INNER_KEY_SELECTOR: u32 = 0xfa10_0104;
const KEY: u32 = 0xfa10_0105;
pub(super) const DATA: u32 = 0xfa10_0106;
const HASH: u32 = 0xfa10_0108;
const PARENT: u32 = 0xfa10_010a;
pub(super) const GROUP_INDEX: u32 = 0xfa10_010b;
const BUCKETS: u32 = 0xfa10_010c;
const HASH_NEXT: u32 = 0xfa10_010d;

pub(super) fn has_finally(op: i32) -> bool {
    matches!(op, ORDER | GROUP | JOIN | GROUP_JOIN | REVERSE)
}

impl Runtime {
    pub(super) fn linq_work(&mut self) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("LINQ execution budget overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(Error::ResourceLimit("LINQ exhausted the execution budget".into()).into());
        }
        self.thread_safepoint()?;
        Ok(())
    }

    pub(super) fn linq_array(&mut self, ty: TypeHandle, elements: Vec<Value>) -> Result<Value> {
        Ok(Value::Object(self.heap.allocate(ObjectData::Array {
            element_type: ty,
            lengths: vec![elements.len()],
            lower_bounds: vec![0],
            elements: elements.into(),
        })?))
    }
    pub(super) fn linq_items(&self, value: &Value) -> Result<Vec<Value>> {
        match self.heap.get(value.as_object()?)? {
            ObjectData::Array { elements, .. } => Ok(elements.to_vec()),
            _ => Err(invalid("LINQ buffer is not an array")),
        }
    }
    pub(super) fn linq_len(&self, value: &Value) -> Result<usize> {
        match self.heap.get(value.as_object()?)? {
            ObjectData::Array { elements, .. } => Ok(elements.len()),
            _ => Err(invalid("LINQ buffer is not an array")),
        }
    }
    pub(super) fn linq_at(&self, value: &Value, index: usize) -> Result<Value> {
        match self.heap.get(value.as_object()?)? {
            ObjectData::Array { elements, .. } => elements
                .get(index)
                
                .ok_or_else(|| invalid("LINQ buffer index is invalid")),
            _ => Err(invalid("LINQ buffer is not an array")),
        }
    }
    pub(super) fn linq_set(&mut self, value: &Value, index: usize, item: Value) -> Result<()> {
        match self.heap.get_mut(value.as_object()?)? {
            ObjectData::Array { elements, .. } => {
                elements.set(index, item).map_err(|_| invalid("LINQ buffer index is invalid"))?;
                Ok(())
            }
            _ => Err(invalid("LINQ buffer is not an array")),
        }
    }
    pub(super) fn linq_push(&mut self, array: &Value, value: Value) -> Result<()> {
        match self.heap.get_mut(array.as_object()?)? {
            ObjectData::Array {
                elements, lengths, ..
            } => {
                elements.try_reserve(1).map_err(|_| {
                    managed(
                        "System.OutOfMemoryException",
                        "LINQ buffer allocation failed",
                    )
                })?;
                elements.push(value)?;
                lengths[0] = elements.len();
                Ok(())
            }
            _ => Err(invalid("LINQ buffer is not an array")),
        }
    }
    fn linq_advanced_instance(
        &mut self,
        name: &str,
        type_args: Vec<TypeHandle>,
        values: Vec<(u32, Value)>,
    ) -> Result<Value> {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (type_args).into();
        let fields = values
            .into_iter()
            .map(|(k, v)| (field(&ty, k), v))
            .collect();
        Ok(Value::Object(
            self.heap.allocate(ObjectData::Instance { ty, fields })?,
        ))
    }
    pub(super) fn linq_buffer_plan(&mut self, element: TypeHandle, data: Value) -> Result<Value> {
        self.linq_plan(BUFFER, element.clone(), element, vec![(DATA, data)])
    }
    fn linq_buffer_enumerator(&mut self, element: TypeHandle, data: Value) -> VmResult<Value> {
        let plan = self.linq_buffer_plan(element.clone(), data)?;
        let mark = self.transient_roots.len();
        self.transient_roots.push(plan.clone());
        let result = self.linq_enumerator(plan, &element);
        self.transient_roots.truncate(mark);
        result
    }
    pub(super) fn linq_materialize(
        &mut self,
        source: Value,
        input: &TypeHandle,
    ) -> VmResult<Value> {
        let buffer = self.linq_array(input.clone(), vec![])?;
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([source.clone(), buffer.clone()]);
        let result = (|| {
            let en = self.linq_enumerator(source, input)?;
            self.transient_roots.push(en.clone());
            let result = (|| {
                while self.linq_next(&en)? {
                    self.linq_work()?;
                    let value = self.linq_current(&en, input)?;
                    self.linq_push(&buffer, value)?;
                }
                Ok(buffer.clone())
            })();
            self.complete_with_cleanup(result, &[en.clone(), buffer.clone()], |rt| {
                rt.linq_dispose(en)
            })
        })();
        self.transient_roots.truncate(mark);
        result
    }

    pub(super) fn linq_comparer_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        self.comparers_call(e, args).ok_or_else(|| unsupported(e))?
    }
    pub(crate) fn linq_compare(
        &mut self,
        ty: &TypeHandle,
        left: &Value,
        right: &Value,
        comparer: &Value,
    ) -> VmResult<i32> {
        self.linq_work()?;
        if !matches!(comparer, Value::Null) {
            return Ok(self
                .linq_interface(
                    comparer.clone(),
                    "System.Collections.Generic.IComparer`1",
                    vec![ty.clone()],
                    "Compare",
                    vec![TypeSig::Var(0), TypeSig::Var(0)],
                    TypeSig::I4,
                    &[left.clone(), right.clone()],
                )?
                .ok_or_else(|| invalid("Compare returned void"))?
                .as_i32()?);
        }
        if let Some(inner) = self.nullable_inner(ty)? {
            let (ha, a) = self.nullable_parts(left)?;
            let (hb, b) = self.nullable_parts(right)?;
            return if ha && hb {
                self.linq_compare(&inner, &a, &b, &Value::Null)
            } else {
                Ok(ha.cmp(&hb) as i32)
            };
        }
        if matches!(left, Value::Null) || matches!(right, Value::Null) {
            return Ok((!matches!(left, Value::Null)).cmp(&!matches!(right, Value::Null)) as i32);
        }
        if let Some(storage) = self.enum_storage_type(ty)? {
            return self.linq_compare(&storage, left, right, &Value::Null);
        }
        if ty.is_builtin() {
            if let Some(order) = numeric::scalar_compare(ty.token, left, right)? {
                return Ok(if matches!(ty.token, 2..=7) {
                    left.as_i32()? - right.as_i32()?
                } else {
                    order as i32
                });
            }
            if ty.token == 14 {
                return self.globalization_compare_current_strings(left, right);
            }
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend([left.clone(), right.clone()]);
        let result = (|| {
            let mut comparable = self.builtin_type("System.IComparable`1");
            comparable.generic_args = (vec![ty.clone()]).into();
            let receiver = self.box_for_type(left.clone(), ty)?;
            self.transient_roots.push(receiver.clone());
            if self.type_assignable(ty, &comparable)? {
                return Ok(self
                    .linq_interface(
                        receiver,
                        "System.IComparable`1",
                        vec![ty.clone()],
                        "CompareTo",
                        vec![TypeSig::Var(0)],
                        TypeSig::I4,
                        std::slice::from_ref(right),
                    )?
                    .ok_or_else(|| invalid("CompareTo returned void"))?
                    .as_i32()?);
            }
            let other = self.box_for_type(right.clone(), ty)?;
            self.transient_roots.push(other.clone());
            // ObjectComparer uses reference identity only after the generic
            // IComparable<T> specialization has been ruled out.
            if matches!((&receiver,&other),(Value::Object(a),Value::Object(b)) if a==b) {
                return Ok(0);
            }
            let actual = self.value_type(&receiver)?;
            let right_type = self.value_type(&other)?;
            if actual == TypeHandle::builtin(14) && right_type == actual {
                return self.comparer_compare_default_objects(&receiver, &other);
            }
            if actual.is_builtin() && matches!(actual.token, 2..=13 | 24 | 25) {
                if actual != right_type {
                    return Err(managed(
                        "System.ArgumentException",
                        "Object must be of the same primitive type.",
                    )
                    .into());
                }
                let a = self.unbox_for_type(receiver, &actual)?;
                let b = self.unbox_for_type(other, &actual)?;
                return self.linq_compare(&actual, &a, &b, &Value::Null);
            }
            let comparable = self.builtin_type("System.IComparable");
            if self.type_assignable(&actual, &comparable)? {
                return Ok(self
                    .linq_interface(
                        receiver,
                        "System.IComparable",
                        vec![],
                        "CompareTo",
                        vec![TypeSig::Object],
                        TypeSig::I4,
                        &[other],
                    )?
                    .ok_or_else(|| invalid("CompareTo returned void"))?
                    .as_i32()?);
            }
            if self.type_assignable(&right_type, &comparable)? {
                if right_type.is_builtin() && matches!(right_type.token, 2..=13 | 24 | 25) {
                    return Err(managed(
                        "System.ArgumentException",
                        "Object must be of the same primitive type.",
                    )
                    .into());
                }
                return Ok(self
                    .linq_interface(
                        other,
                        "System.IComparable",
                        vec![],
                        "CompareTo",
                        vec![TypeSig::Object],
                        TypeSig::I4,
                        &[receiver],
                    )?
                    .ok_or_else(|| invalid("CompareTo returned void"))?
                    .as_i32()?
                    .wrapping_neg());
            }
            Err(managed(
                "System.ArgumentException",
                "At least one object must implement IComparable.",
            )
            .into())
        })();
        self.transient_roots.truncate(mark);
        result
    }

    pub(super) fn linq_advanced_enumerable(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Value>> {
        if !matches!(
            e.name.as_str(),
            "OrderBy"
                | "OrderByDescending"
                | "ThenBy"
                | "ThenByDescending"
                | "GroupBy"
                | "ToLookup"
                | "Join"
                | "GroupJoin"
                | "Reverse"
                | "SequenceEqual"
        ) {
            return None;
        }
        Some(self.linq_advanced_create(e, args))
    }
    pub(super) fn linq_order_plan(
        &mut self,
        source: Value,
        input: TypeHandle,
        key_type: TypeHandle,
        function: Value,
        comparer: Value,
        descending: bool,
        parent: Value,
    ) -> VmResult<Value> {
        self.linq_advanced_instance(
            "UnityClr.LinqOrdered`1",
            vec![input.clone()],
            vec![
                (OP, Value::I32(ORDER)),
                (INPUT_TYPE, Value::Token(RuntimeToken::Type(input.into()))),
                (INDEXED, Value::I32(0)),
                (SOURCE, source),
                (KEY_TYPE, Value::Token(RuntimeToken::Type(key_type.into()))),
                (FUNCTION, function),
                (COMPARER, comparer),
                (NUMBER, Value::I32(i32::from(descending))),
                (PARENT, parent),
            ],
        )
        .map_err(Into::into)
    }
    fn linq_advanced_create(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Value> {
        if args.is_empty() {
            return Err(unsupported(e));
        }
        not_null(
            &args[0],
            if matches!(e.name.as_str(), "Join" | "GroupJoin") {
                "outer"
            } else if e.name == "SequenceEqual" {
                "first"
            } else {
                "source"
            },
        )?;
        let input = self.linq_generic(e, 0)?;
        match (e.name.as_str(), args.len()) {
            ("OrderBy" | "OrderByDescending" | "ThenBy" | "ThenByDescending", 2 | 3) => {
                not_null(&args[1], "keySelector")?;
                let key = self.linq_generic(e, 1)?;
                let comparer = args.get(2).cloned().unwrap_or(Value::Null);
                let desc = e.name.ends_with("Descending");
                if e.name.starts_with("Then") {
                    let source_ty = self.value_type(&args[0])?;
                    if self.base_type_name(&source_ty)? == "UnityClr.LinqOrdered`1" {
                        let source = self.linq_get(args[0].as_object()?, SOURCE)?;
                        self.linq_order_plan(
                            source,
                            input,
                            key,
                            args[1].clone(),
                            comparer,
                            desc,
                            args[0].clone(),
                        )
                    } else {
                        let mut owner = self.builtin_type("System.Linq.IOrderedEnumerable`1");
                        owner.generic_args = (vec![input]).into();
                        fn remap(t: &TypeSig) -> TypeSig {
                            match t {
                                TypeSig::MVar(0) => TypeSig::Var(0),
                                TypeSig::MVar(1) => TypeSig::MVar(0),
                                TypeSig::GenericInst {
                                    is_value_type,
                                    base,
                                    args,
                                } => TypeSig::GenericInst {
                                    is_value_type: *is_value_type,
                                    base: *base,
                                    args: args.iter().map(remap).collect(),
                                },
                                _ => t.clone(),
                            }
                        }
                        let comparer_sig = if let Some(t) = e.signature.params.get(2) {
                            remap(t)
                        } else {
                            let base = self
                                .assembly(e.assembly)?
                                .type_refs
                                .iter()
                                .find(|t| {
                                    t.namespace == "System.Collections.Generic"
                                        && t.name == "IComparer`1"
                                })
                                .map(|t| t.token)
                                .ok_or_else(|| unsupported(e))?;
                            TypeSig::GenericInst {
                                is_value_type: false,
                                base,
                                args: vec![TypeSig::MVar(0)],
                            }
                        };
                        let mut signature = sig(
                            vec![remap(&e.signature.params[1]), comparer_sig, TypeSig::Bool],
                            TypeSig::Object,
                        );
                        signature.generic_arity = 1;
                        let method = ExternalMethod {
                            owner,
                            name: "CreateOrderedEnumerable".into(),
                            signature,
                            assembly: e.assembly,
                            method_args: vec![key],
                            method_token: None,
                        };
                        let target = self.virtual_target(CallTarget::External(std::sync::Arc::new(method)), &args[0])?;
                        self.invoke_target(
                            target,
                            vec![
                                args[0].clone(),
                                args[1].clone(),
                                comparer,
                                Value::I32(i32::from(desc)),
                            ],
                        )?
                        .ok_or_else(|| invalid("CreateOrderedEnumerable returned void").into())
                    }
                } else {
                    self.linq_order_plan(
                        args[0].clone(),
                        input,
                        key,
                        args[1].clone(),
                        comparer,
                        desc,
                        Value::Null,
                    )
                }
            }
            ("Reverse", 1) => Ok(self.linq_plan(
                REVERSE,
                input.clone(),
                input,
                vec![(SOURCE, args[0].clone())],
            )?),
            ("GroupBy" | "ToLookup", 2..=5) => {
                not_null(&args[1], "keySelector")?;
                let key = self.linq_generic(e, 1)?;
                let mut element = input.clone();
                let mut element_selector = Value::Null;
                let mut result_selector = Value::Null;
                let mut comparer = Value::Null;
                for i in 2..args.len() {
                    let t = self.linq_parameter_type(e, i)?;
                    match self.base_type_name(&t)?.as_str() {
                        "System.Func`2" if matches!(element_selector, Value::Null) => {
                            not_null(&args[i], "elementSelector")?;
                            element = t
                                .generic_args
                                .last()
                                .cloned()
                                .ok_or_else(|| unsupported(e))?;
                            element_selector = args[i].clone();
                        }
                        "System.Func`3" if e.name == "GroupBy" => {
                            not_null(&args[i], "resultSelector")?;
                            result_selector = args[i].clone();
                        }
                        "System.Collections.Generic.IEqualityComparer`1" => {
                            comparer = args[i].clone()
                        }
                        _ => return Err(unsupported(e)),
                    }
                }
                if e.name == "ToLookup" {
                    return self.linq_lookup_build(
                        args[0].clone(),
                        &input,
                        key,
                        element,
                        args[1].clone(),
                        element_selector,
                        comparer,
                        false,
                    );
                }
                let output = if matches!(result_selector, Value::Null) {
                    let mut t = self.builtin_type("System.Linq.IGrouping`2");
                    t.generic_args = (vec![key.clone(), element.clone()]).into();
                    t
                } else {
                    e.method_args
                        .last()
                        .cloned()
                        .ok_or_else(|| unsupported(e))?
                };
                Ok(self.linq_plan(
                    GROUP,
                    output,
                    input,
                    vec![
                        (SOURCE, args[0].clone()),
                        (FUNCTION, args[1].clone()),
                        (KEY_TYPE, Value::Token(RuntimeToken::Type(key.into()))),
                        (ELEMENT_TYPE, Value::Token(RuntimeToken::Type(element.into()))),
                        (ELEMENT_SELECTOR, element_selector),
                        (RESULT_FUNCTION, result_selector),
                        (COMPARER, comparer),
                    ],
                )?)
            }
            ("Join" | "GroupJoin", 5 | 6) => {
                for (i, name) in [
                    (1, "inner"),
                    (2, "outerKeySelector"),
                    (3, "innerKeySelector"),
                    (4, "resultSelector"),
                ] {
                    not_null(&args[i], name)?;
                }
                let inner = self.linq_generic(e, 1)?;
                let key = self.linq_generic(e, 2)?;
                let output = self.linq_generic(e, 3)?;
                Ok(self.linq_plan(
                    if e.name == "Join" { JOIN } else { GROUP_JOIN },
                    output,
                    input,
                    vec![
                        (SOURCE, args[0].clone()),
                        (SECOND, args[1].clone()),
                        (FUNCTION, args[2].clone()),
                        (INNER_KEY_SELECTOR, args[3].clone()),
                        (RESULT_FUNCTION, args[4].clone()),
                        (COMPARER, args.get(5).cloned().unwrap_or(Value::Null)),
                        (INNER_TYPE, Value::Token(RuntimeToken::Type(inner.into()))),
                        (KEY_TYPE, Value::Token(RuntimeToken::Type(key.into()))),
                    ],
                )?)
            }
            ("SequenceEqual", 2 | 3) => {
                not_null(&args[1], "second")?;
                self.linq_sequence_equal(args, &input)
                    .map(|v| Value::I32(i32::from(v)))
            }
            _ => Err(unsupported(e)),
        }
    }

    fn linq_sequence_equal(&mut self, args: &[Value], element: &TypeHandle) -> VmResult<bool> {
        let first = self.linq_enumerator(args[0].clone(), element)?;
        let mark = self.transient_roots.len();
        self.transient_roots.push(first.clone());
        let result = (|| {
            let second = self.linq_enumerator(args[1].clone(), element)?;
            self.transient_roots.push(second.clone());
            let result = (|| {
                while self.linq_next(&first)? {
                    if !self.linq_next(&second)? {
                        return Ok(false);
                    }
                    let a = self.linq_current(&first, element)?;
                    self.transient_roots.push(a.clone());
                    let b = self.linq_current(&second, element)?;
                    self.transient_roots.push(b.clone());
                    let equal =
                        self.linq_equal(element, &a, &b, args.get(2).unwrap_or(&Value::Null));
                    self.transient_roots.truncate(mark + 2);
                    if !equal? {
                        return Ok(false);
                    }
                }
                Ok(!self.linq_next(&second)?)
            })();
            self.complete_with_cleanup(result, std::slice::from_ref(&second), |rt| {
                rt.linq_dispose(second.clone())
            })
        })();
        let result = self.complete_with_cleanup(result, std::slice::from_ref(&first), |rt| {
            rt.linq_dispose(first.clone())
        });
        self.transient_roots.truncate(mark);
        result
    }

    pub(super) fn linq_lookup_build(
        &mut self,
        source: Value,
        input: &TypeHandle,
        key_type: TypeHandle,
        element: TypeHandle,
        key_selector: Value,
        element_selector: Value,
        comparer: Value,
        join: bool,
    ) -> VmResult<Value> {
        let mut grouping_type = self.builtin_type("System.Linq.IGrouping`2");
        grouping_type.generic_args = (vec![key_type.clone(), element.clone()]).into();
        let groups = self.linq_array(grouping_type, vec![])?;
        let buckets = self.linq_array(TypeHandle::builtin(28), vec![Value::Null; 7])?;
        let lookup = self.linq_advanced_instance(
            "UnityClr.LinqLookup`2",
            vec![key_type.clone(), element.clone()],
            vec![
                (DATA, groups.clone()),
                (COMPARER, comparer.clone()),
                (BUCKETS, buckets),
            ],
        )?;
        let mark = self.transient_roots.len();
        self.transient_roots.extend([
            lookup.clone(),
            source.clone(),
            key_selector.clone(),
            element_selector.clone(),
        ]);
        let result = (|| {
            let en = self.linq_enumerator(source, input)?;
            self.transient_roots.push(en.clone());
            let result = (|| {
                while self.linq_next(&en)? {
                    self.linq_work()?;
                    let item = self.linq_current(&en, input)?;
                    let item_mark = self.transient_roots.len();
                    self.transient_roots.push(item.clone());
                    let result: VmResult<()> = (|| {
                        let key =
                            self.linq_delegate(key_selector.clone(), std::slice::from_ref(&item))?;
                        self.transient_roots.push(key.clone());
                        if join
                            && (matches!(key, Value::Null)
                                || self.nullable_inner(&key_type)?.is_some()
                                    && !self.nullable_parts(&key)?.0)
                        {
                            return Ok(());
                        }
                        let hash = self.linq_hash(&key_type, &key, &comparer)? & 0x7fff_ffff;
                        let mut group = self.linq_lookup_find_hashed(
                            lookup.as_object()?,
                            &key,
                            key_type.clone(),
                            hash,
                        )?;
                        if matches!(group, Value::Null) {
                            let data = self.linq_array(element.clone(), vec![])?;
                            group = self.linq_advanced_instance(
                                "UnityClr.LinqGrouping`2",
                                vec![key_type.clone(), element.clone()],
                                vec![(KEY, key), (HASH, Value::I32(hash)), (DATA, data)],
                            )?;
                            self.linq_lookup_insert(lookup.as_object()?, group.clone())?;
                        }
                        let value = if matches!(element_selector, Value::Null) {
                            item
                        } else {
                            self.linq_delegate(element_selector.clone(), &[item])?
                        };
                        let data = self.linq_get(group.as_object()?, DATA)?;
                        self.linq_push(&data, value)?;
                        Ok(())
                    })();
                    self.transient_roots.truncate(item_mark);
                    result?;
                }
                Ok(lookup.clone())
            })();
            self.complete_with_cleanup(result, &[lookup.clone(), en.clone()], |rt| {
                rt.linq_dispose(en)
            })
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn linq_lookup_find_hashed(
        &mut self,
        lookup: ObjectRef,
        key: &Value,
        key_type: TypeHandle,
        hash: i32,
    ) -> VmResult<Value> {
        let _lookup_root = self.heap.root(lookup)?;
        let buckets = self.linq_get(lookup, BUCKETS)?;
        let mut group = self.linq_at(&buckets, hash as usize % self.linq_len(&buckets)?)?;
        let comparer = self.linq_get(lookup, COMPARER)?;
        while !matches!(group, Value::Null) {
            self.linq_work()?;
            let object = group.as_object()?;
            if self.linq_number(object, HASH)? == hash
                && self.linq_equal(&key_type, &self.linq_get(object, KEY)?, key, &comparer)?
            {
                return Ok(group);
            }
            group = self.linq_get(object, HASH_NEXT)?;
        }
        Ok(Value::Null)
    }
    fn linq_lookup_insert(&mut self, lookup: ObjectRef, group: Value) -> VmResult<()> {
        let groups = self.linq_get(lookup, DATA)?;
        let mut buckets = self.linq_get(lookup, BUCKETS)?;
        if self.linq_len(&groups)? == self.linq_len(&buckets)? {
            let length = self
                .linq_len(&buckets)?
                .checked_mul(2)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(overflow)?;
            let mut empty = Vec::new();
            empty.try_reserve_exact(length).map_err(|_| {
                managed(
                    "System.OutOfMemoryException",
                    "LINQ hash table allocation failed",
                )
            })?;
            empty.resize(length, Value::Null);
            buckets = self.linq_array(TypeHandle::builtin(28), empty)?;
            self.linq_put(lookup, BUCKETS, buckets.clone())?;
            // No managed callbacks run while the old chains are rebuilt.
            for old in self.linq_items(&groups)? {
                let object = old.as_object()?;
                let index = self.linq_number(object, HASH)? as usize % length;
                let next = self.linq_at(&buckets, index)?;
                self.linq_put(object, HASH_NEXT, next)?;
                self.linq_set(&buckets, index, old)?;
            }
        }
        let object = group.as_object()?;
        let index = self.linq_number(object, HASH)? as usize % self.linq_len(&buckets)?;
        let next = self.linq_at(&buckets, index)?;
        self.linq_put(object, HASH_NEXT, next)?;
        self.linq_set(&buckets, index, group.clone())?;
        self.linq_push(&groups, group)?;
        Ok(())
    }
    pub(super) fn linq_lookup_find(&mut self, lookup: ObjectRef, key: &Value) -> VmResult<Value> {
        let _lookup_root = self.heap.root(lookup)?;
        let ty = self.object_type_data(self.heap.get(lookup)?);
        let key_type = ty.generic_args[0].clone();
        let comparer = self.linq_get(lookup, COMPARER)?;
        let hash = self.linq_hash(&key_type, key, &comparer)? & 0x7fff_ffff;
        self.linq_lookup_find_hashed(lookup, key, key_type, hash)
    }

    pub(super) fn linq_advanced_object(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        object: ObjectRef,
        ty: &TypeHandle,
    ) -> Option<VmResult<Option<Value>>> {
        let name = self.base_type_name(ty).ok()?;
        if name == "UnityClr.LinqComparer`1" {
            return Some(self.linq_comparer_call(e, args));
        }
        if name == "UnityClr.LinqOrdered`1" && e.name == "CreateOrderedEnumerable" {
            return Some((|| {
                if args.len() != 4 {
                    return Err(unsupported(e));
                }
                not_null(&args[1], "keySelector")?;
                self.linq_order_plan(
                    self.linq_get(object, SOURCE)?,
                    ty.generic_args[0].clone(),
                    self.linq_generic(e, 0)?,
                    args[1].clone(),
                    args[2].clone(),
                    args[3].as_i32()? != 0,
                    args[0].clone(),
                )
                .map(Some)
            })());
        }
        if !matches!(
            name.as_str(),
            "UnityClr.LinqGrouping`2" | "UnityClr.LinqLookup`2"
        ) {
            return None;
        }
        Some((|| {
            let data = self.linq_get(object, DATA)?;
            match (name.as_str(), e.name.as_str(), args.len()) {
                ("UnityClr.LinqGrouping`2", "get_Key", 1) => Ok(Some(self.linq_get(object, KEY)?)),
                (_, "get_Count", 1) => Ok(Some(Value::I32(
                    i32::try_from(self.linq_len(&data)?).map_err(|_| overflow())?,
                ))),
                (_, "GetEnumerator", 1) => {
                    let element = if name == "UnityClr.LinqGrouping`2" {
                        ty.generic_args[1].clone()
                    } else {
                        let mut t = self.builtin_type("System.Linq.IGrouping`2");
                        t.generic_args = ty.generic_args.clone();
                        t
                    };
                    self.linq_buffer_enumerator(element, data).map(Some)
                }
                ("UnityClr.LinqLookup`2", "Contains" | "get_Item", 2) => {
                    let group = self.linq_lookup_find(object, &args[1])?;
                    if e.name == "Contains" {
                        return Ok(Some(Value::I32(i32::from(!matches!(group, Value::Null)))));
                    }
                    if matches!(group, Value::Null) {
                        let empty = self.linq_array(ty.generic_args[1].clone(), vec![])?;
                        Ok(Some(
                            self.linq_buffer_plan(ty.generic_args[1].clone(), empty)?,
                        ))
                    } else {
                        Ok(Some(group))
                    }
                }
                ("UnityClr.LinqGrouping`2", "get_IsReadOnly", 1) => Ok(Some(Value::I32(1))),
                ("UnityClr.LinqGrouping`2", "get_Item", 2) => {
                    let i = args[1].as_i32()?;
                    if i < 0 || i as usize >= self.linq_len(&data)? {
                        return Err(managed("System.ArgumentOutOfRangeException", "index").into());
                    }
                    Ok(Some(self.linq_at(&data, i as usize)?))
                }
                ("UnityClr.LinqGrouping`2", "Contains" | "IndexOf", 2) => {
                    for (i, item) in self.linq_items(&data)?.into_iter().enumerate() {
                        if self.linq_equal(&ty.generic_args[1], &item, &args[1], &Value::Null)? {
                            return Ok(Some(Value::I32(if e.name == "Contains" {
                                1
                            } else {
                                i as i32
                            })));
                        }
                    }
                    Ok(Some(Value::I32(if e.name == "Contains" { 0 } else { -1 })))
                }
                ("UnityClr.LinqGrouping`2", "CopyTo", 3) => {
                    not_null(&args[1], "array")?;
                    let owner = self.builtin_type("System.Array");
                    let mut signature = sig(
                        vec![
                            TypeSig::Object,
                            TypeSig::I4,
                            TypeSig::Object,
                            TypeSig::I4,
                            TypeSig::I4,
                        ],
                        TypeSig::Void,
                    );
                    signature.has_this = false;
                    let method = ExternalMethod {
                        owner,
                        name: "Copy".into(),
                        signature,
                        assembly: usize::MAX,
                        method_args: vec![],
                        method_token: None,
                    };
                    let count = i32::try_from(self.linq_len(&data)?).map_err(|_| overflow())?;
                    self.array_call(
                        &method,
                        &[
                            data,
                            Value::I32(0),
                            args[1].clone(),
                            args[2].clone(),
                            Value::I32(count),
                        ],
                    )
                }
                (
                    "UnityClr.LinqGrouping`2",
                    "Add" | "Clear" | "Remove" | "Insert" | "RemoveAt" | "set_Item",
                    _,
                ) => Err(managed("System.NotSupportedException", "Grouping is read-only").into()),
                _ => Err(unsupported(e)),
            }
        })())
    }

    pub(super) fn linq_advanced_dispose(&mut self, cursor: ObjectRef) -> Result<()> {
        self.linq_put(cursor, DATA, Value::Null)
    }
    pub(super) fn linq_advanced_move(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> Option<VmResult<bool>> {
        if !matches!(op, ORDER | GROUP | JOIN | GROUP_JOIN | REVERSE | BUFFER) {
            return None;
        }
        Some(self.linq_advanced_next(cursor, plan, op, input))
    }
    fn linq_advanced_next(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> VmResult<bool> {
        if matches!(op, JOIN | GROUP_JOIN) {
            return self.linq_join_next(cursor, plan, op, input);
        }
        if self.linq_number(cursor, PHASE)? == 0 {
            let data = match op {
                ORDER => self.linq_order_buffer(plan, input)?,
                REVERSE => {
                    let a = self.linq_materialize(self.linq_get(plan, SOURCE)?, input)?;
                    if let ObjectData::Array { elements, .. } = self.heap.get_mut(a.as_object()?)? {
                        elements.reverse(0, elements.len())?;
                    }
                    a
                }
                BUFFER => self.linq_get(plan, DATA)?,
                GROUP => {
                    let lookup = self.linq_lookup_build(
                        self.linq_get(plan, SOURCE)?,
                        input,
                        self.linq_type(plan, KEY_TYPE)?,
                        self.linq_type(plan, ELEMENT_TYPE)?,
                        self.linq_get(plan, FUNCTION)?,
                        self.linq_get(plan, ELEMENT_SELECTOR)?,
                        self.linq_get(plan, COMPARER)?,
                        false,
                    )?;
                    self.linq_get(lookup.as_object()?, DATA)?
                }
                _ => return Err(invalid("invalid buffered LINQ operation").into()),
            };
            self.linq_put(cursor, DATA, data)?;
            self.linq_put(cursor, PHASE, Value::I32(1))?;
        }
        let data = self.linq_get(cursor, DATA)?;
        let index = i64::from(self.linq_number(cursor, INDEX)?) + 1;
        if index >= self.linq_len(&data)? as i64 {
            self.linq_cursor_dispose(cursor)?;
            return Ok(false);
        }
        self.linq_increment(cursor)?;
        let mut value = self.linq_at(&data, index as usize)?;
        self.linq_put(cursor, CURRENT, value.clone())?;
        if op == GROUP {
            let selector = self.linq_get(plan, RESULT_FUNCTION)?;
            if !matches!(selector, Value::Null) {
                let group = value.as_object()?;
                value = self.linq_delegate(selector, &[self.linq_get(group, KEY)?, value])?;
            }
        }
        self.linq_yield(cursor, value)
    }

    fn linq_order_buffer(&mut self, plan: ObjectRef, input: &TypeHandle) -> VmResult<Value> {
        let buffer = self.linq_materialize(self.linq_get(plan, SOURCE)?, input)?;
        let mark = self.transient_roots.len();
        self.transient_roots.push(buffer.clone());
        let result = (|| {
            let elements = self.linq_items(&buffer)?;
            if elements.is_empty() {
                return Ok(buffer.clone());
            }
            let mut levels = vec![];
            let mut current = Value::Object(plan);
            while !matches!(current, Value::Null) {
                let object = current.as_object()?;
                levels.push(object);
                current = self.linq_get(object, PARENT)?;
            }
            levels.reverse();
            let mut keys = Vec::new();
            for &level in &levels {
                let key_type = self.linq_type(level, KEY_TYPE)?;
                let array = self.linq_array(key_type.clone(), vec![])?;
                self.transient_roots.push(array.clone());
                for element in &elements {
                    let function = self.linq_get(level, FUNCTION)?;
                    let key = if matches!(function, Value::Null) {
                        element.clone()
                    } else {
                        self.linq_delegate(function, std::slice::from_ref(element))?
                    };
                    self.linq_push(&array, key)?;
                }
                keys.push((
                    key_type,
                    self.linq_items(&array)?,
                    self.linq_get(level, COMPARER)?,
                    self.linq_number(level, NUMBER)? != 0,
                ));
            }
            let mut indices: Vec<usize> = (0..elements.len()).collect();
            let mut scratch = indices.clone();
            let mut width = 1usize;
            let sorted = self.with_exception_boundary(|rt| {
                while width < indices.len() {
                    let mut start = 0usize;
                    while start < indices.len() {
                        let middle = start.saturating_add(width).min(indices.len());
                        let end = middle.saturating_add(width).min(indices.len());
                        let (mut a, mut b) = (start, middle);
                        for slot in &mut scratch[start..end] {
                            let left = if a == middle {
                                false
                            } else if b == end {
                                true
                            } else {
                                let mut order = Ordering::Equal;
                                for (ty, values, comparer, desc) in &keys {
                                    order = rt
                                        .linq_compare(
                                            ty,
                                            &values[indices[a]],
                                            &values[indices[b]],
                                            comparer,
                                        )?
                                        .cmp(&0);
                                    if *desc {
                                        order = order.reverse();
                                    }
                                    if order != Ordering::Equal {
                                        break;
                                    }
                                }
                                order != Ordering::Greater
                            };
                            if left {
                                *slot = indices[a];
                                a += 1;
                            } else {
                                *slot = indices[b];
                                b += 1;
                            }
                        }
                        start = end;
                    }
                    std::mem::swap(&mut indices, &mut scratch);
                    width = width.saturating_mul(2);
                }
                Ok(())
            });
            if let Err(error) = sorted {
                return match self.normalize_trap(error) {
                    Trap::Exception(inner) => {
                        let ty = self.builtin_type("System.InvalidOperationException");
                        let o = self.heap.allocate(ObjectData::Exception {
                            ty,
                            message: "Failed to compare two elements in the array.".into(),
                            inner: Some(inner),
                            stack_trace: vec![],
                        })?;
                        Err(Trap::Exception(o))
                    }
                    error => Err(error),
                };
            }
            self.linq_array(
                input.clone(),
                indices.into_iter().map(|i| elements[i].clone()).collect(),
            )
            .map_err(Into::into)
        })();
        self.transient_roots.truncate(mark);
        result
    }

    fn linq_join_next(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> VmResult<bool> {
        let mark = self.transient_roots.len();
        let result = self.linq_join_next_inner(cursor, plan, op, input);
        self.transient_roots.truncate(mark);
        result
    }
    fn linq_join_next_inner(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> VmResult<bool> {
        let en = self.linq_source_cursor(cursor, plan, input)?;
        self.transient_roots.push(en.clone());
        let inner_type = self.linq_type(plan, INNER_TYPE)?;
        if self.linq_number(cursor, PHASE)? == 0 {
            if !self.linq_next(&en)? {
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            let lookup = self.linq_lookup_build(
                self.linq_get(plan, SECOND)?,
                &inner_type,
                self.linq_type(plan, KEY_TYPE)?,
                inner_type.clone(),
                self.linq_get(plan, INNER_KEY_SELECTOR)?,
                Value::Null,
                self.linq_get(plan, COMPARER)?,
                true,
            )?;
            self.linq_put(cursor, DATA, lookup.clone())?;
            self.linq_put(cursor, PHASE, Value::I32(1))?;
            self.linq_put(cursor, GROUP_INDEX, Value::I32(0))?;
            if op == JOIN && self.linq_len(&self.linq_get(lookup.as_object()?, DATA)?)? == 0 {
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
        }
        let lookup = self.linq_get(cursor, DATA)?.as_object()?;
        let _lookup_root = self.heap.root(lookup)?;
        let item_mark = self.transient_roots.len();
        loop {
            self.transient_roots.truncate(item_mark);
            let group = self.linq_get(cursor, SEEN)?;
            if op == JOIN && !matches!(group, Value::Null) {
                let data = self.linq_get(group.as_object()?, DATA)?;
                let index = self.linq_number(cursor, GROUP_INDEX)? as usize;
                if index < self.linq_len(&data)? {
                    self.linq_put(cursor, GROUP_INDEX, Value::I32((index + 1) as i32))?;
                    let result = self.linq_delegate(
                        self.linq_get(plan, RESULT_FUNCTION)?,
                        &[self.linq_get(cursor, OUTER)?, self.linq_at(&data, index)?],
                    )?;
                    return self.linq_yield(cursor, result);
                }
                self.linq_put(cursor, SEEN, Value::Null)?;
            }
            if self.linq_number(cursor, PHASE)? == 2 && !self.linq_next(&en)? {
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            self.linq_put(cursor, PHASE, Value::I32(2))?;
            let outer = self.linq_current(&en, input)?;
            self.linq_put(cursor, OUTER, outer.clone())?;
            self.transient_roots.push(outer.clone());
            let key =
                self.linq_delegate(self.linq_get(plan, FUNCTION)?, std::slice::from_ref(&outer))?;
            let mark = self.transient_roots.len();
            self.transient_roots.push(key.clone());
            let group = self.linq_lookup_find(lookup, &key);
            self.transient_roots.truncate(mark);
            let group = group?;
            if op == GROUP_JOIN {
                let matches = if matches!(group, Value::Null) {
                    let data = self.linq_array(inner_type.clone(), vec![])?;
                    self.linq_buffer_plan(inner_type.clone(), data)?
                } else {
                    group
                };
                let result =
                    self.linq_delegate(self.linq_get(plan, RESULT_FUNCTION)?, &[outer, matches])?;
                return self.linq_yield(cursor, result);
            }
            if !matches!(group, Value::Null) {
                let data = self.linq_get(group.as_object()?, DATA)?;
                let item = self.linq_at(&data, 0)?;
                self.linq_put(cursor, SEEN, group)?;
                self.linq_put(cursor, GROUP_INDEX, Value::I32(1))?;
                // A comparer may dispose this cursor reentrantly. Its cleanup
                // clears cursor fields, but the current iteration's locals and
                // retained lookup must survive until this MoveNext returns.
                let result =
                    self.linq_delegate(self.linq_get(plan, RESULT_FUNCTION)?, &[outer, item])?;
                return self.linq_yield(cursor, result);
            }
            self.linq_put(cursor, SEEN, Value::Null)?;
        }
    }
}
