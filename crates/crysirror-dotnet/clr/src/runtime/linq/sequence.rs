//! Additional deferred sequence operators. State and hash sets are managed
//! objects, and native locals are explicitly rooted across guest callbacks.
use super::*;

const TAKE_WHILE: i32 = 20;
const SKIP_WHILE: i32 = 21;
const CAST: i32 = 22;
const OF_TYPE: i32 = 23;
const ZIP: i32 = 24;
const APPEND: i32 = 25;
const PREPEND: i32 = 26;
const UNION: i32 = 27;
const INTERSECT: i32 = 28;
const EXCEPT: i32 = 29;

pub(super) fn has_finally(op: i32) -> bool {
    matches!(
        op,
        TAKE_WHILE | SKIP_WHILE | CAST | OF_TYPE | ZIP | INTERSECT | EXCEPT
    )
}

pub(super) fn raw_iterator(op: i32) -> bool {
    matches!(op, CAST | OF_TYPE)
}

impl Runtime {
    fn linq_sequence_generic_type(&mut self, name: &str, arguments: &[TypeHandle]) -> TypeHandle {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (arguments.to_vec()).into();
        ty
    }

    fn linq_sequence_signature(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<()> {
        let arity = if e.name == "Zip" { 3 } else { 1 };
        if e.signature.has_this
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || !e.owner.generic_args.is_empty()
            || e.signature.generic_arity != arity
            || e.method_args.len() != arity as usize
            || e.signature.params.len() != args.len()
        {
            return Err(unsupported(e));
        }
        let types = e
            .signature
            .params
            .iter()
            .map(|s| self.resolve_sig(e.assembly, s, &e.owner.generic_args, &e.method_args))
            .collect::<Result<Vec<_>>>()?;
        let result = self.resolve_sig(e.assembly, &e.signature.return_type, &[], &e.method_args)?;
        let input = e.method_args[0].clone();
        let sequence = self.linq_sequence_generic_type(
            "System.Collections.Generic.IEnumerable`1",
            std::slice::from_ref(&input),
        );
        let boolean = TypeHandle::builtin(2);
        let valid = match e.name.as_str() {
            "Cast" | "OfType" => {
                types == [self.builtin_type("System.Collections.IEnumerable")] && result == sequence
            }
            "TakeWhile" | "SkipWhile" => {
                let predicate = self
                    .linq_sequence_generic_type("System.Func`2", &[input.clone(), boolean.clone()]);
                let indexed = self.linq_sequence_generic_type(
                    "System.Func`3",
                    &[input, TypeHandle::builtin(8), boolean],
                );
                types.len() == 2
                    && types[0] == sequence
                    && (types[1] == predicate || types[1] == indexed)
                    && result == sequence
            }
            "Append" | "Prepend" => types == [sequence.clone(), input] && result == sequence,
            "Union" | "Intersect" | "Except" => {
                let comparer = self.linq_sequence_generic_type(
                    "System.Collections.Generic.IEqualityComparer`1",
                    &[input],
                );
                (types == [sequence.clone(), sequence.clone()]
                    || types == [sequence.clone(), sequence.clone(), comparer])
                    && result == sequence
            }
            "ToHashSet" => {
                let comparer = self.linq_sequence_generic_type(
                    "System.Collections.Generic.IEqualityComparer`1",
                    std::slice::from_ref(&input),
                );
                let set = self
                    .linq_sequence_generic_type("System.Collections.Generic.HashSet`1", &[input]);
                (types == [sequence.clone()] || types == [sequence, comparer]) && result == set
            }
            "Zip" => {
                let second = self.linq_sequence_generic_type(
                    "System.Collections.Generic.IEnumerable`1",
                    &[e.method_args[1].clone()],
                );
                let selector = self.linq_sequence_generic_type("System.Func`3", &e.method_args);
                let output = self.linq_sequence_generic_type(
                    "System.Collections.Generic.IEnumerable`1",
                    &[e.method_args[2].clone()],
                );
                types == [sequence, second, selector] && result == output
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(unsupported(e))
        }
    }

    pub(super) fn linq_sequence_enumerable(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Value>> {
        if !matches!(
            e.name.as_str(),
            "TakeWhile"
                | "SkipWhile"
                | "Cast"
                | "OfType"
                | "Zip"
                | "Append"
                | "Prepend"
                | "Union"
                | "Intersect"
                | "Except"
                | "ToHashSet"
        ) {
            return None;
        }
        Some((|| {
            self.linq_sequence_signature(e, args)?;
            not_null(&args[0], "source")?;
            let input = e.method_args[0].clone();
            match e.name.as_str() {
                "Cast" | "OfType" => {
                    if e.name == "Cast" {
                        let sequence = self.linq_sequence_generic_type(
                            "System.Collections.Generic.IEnumerable`1",
                            std::slice::from_ref(&input),
                        );
                        if self.assignable(&args[0], &sequence)? {
                            return Ok(args[0].clone());
                        }
                    }
                    Ok(self.linq_plan(
                        if e.name == "Cast" { CAST } else { OF_TYPE },
                        input.clone(),
                        input,
                        vec![(SOURCE, args[0].clone())],
                    )?)
                }
                "TakeWhile" | "SkipWhile" => {
                    not_null(&args[1], "predicate")?;
                    let function = self.linq_parameter_type(e, 1)?;
                    let indexed = function.generic_args.len() == 3;
                    let plan = self.linq_plan(
                        if e.name == "TakeWhile" {
                            TAKE_WHILE
                        } else {
                            SKIP_WHILE
                        },
                        input.clone(),
                        input,
                        vec![(SOURCE, args[0].clone()), (FUNCTION, args[1].clone())],
                    )?;
                    self.linq_put(plan.as_object()?, INDEXED, Value::I32(i32::from(indexed)))?;
                    Ok(plan)
                }
                "Zip" => {
                    not_null(&args[1], "second")?;
                    not_null(&args[2], "resultSelector")?;
                    Ok(self.linq_plan(
                        ZIP,
                        e.method_args[2].clone(),
                        input,
                        vec![
                            (SOURCE, args[0].clone()),
                            (SECOND, args[1].clone()),
                            (FUNCTION, args[2].clone()),
                            (
                                INNER_TYPE,
                                Value::Token(RuntimeToken::Type((e.method_args[1].clone()).into())),
                            ),
                        ],
                    )?)
                }
                "Append" | "Prepend" => Ok(self.linq_plan(
                    if e.name == "Append" { APPEND } else { PREPEND },
                    input.clone(),
                    input,
                    vec![(SOURCE, args[0].clone()), (SECOND, args[1].clone())],
                )?),
                "Union" | "Intersect" | "Except" => {
                    not_null(&args[1], "second")?;
                    let op = match e.name.as_str() {
                        "Union" => UNION,
                        "Intersect" => INTERSECT,
                        _ => EXCEPT,
                    };
                    Ok(self.linq_plan(
                        op,
                        input.clone(),
                        input,
                        vec![
                            (SOURCE, args[0].clone()),
                            (SECOND, args[1].clone()),
                            (COMPARER, args.get(2).cloned().unwrap_or(Value::Null)),
                        ],
                    )?)
                }
                "ToHashSet" => self.linq_sequence_to_set(
                    args[0].clone(),
                    &input,
                    args.get(1).cloned().unwrap_or(Value::Null),
                ),
                _ => unreachable!(),
            }
        })())
    }

    pub(super) fn linq_sequence_set_action(
        &mut self,
        set: Value,
        element: &TypeHandle,
        name: &str,
        value: Value,
    ) -> VmResult<bool> {
        Ok(self
            .linq_interface(
                set,
                "System.Collections.Generic.HashSet`1",
                vec![element.clone()],
                name,
                vec![TypeSig::Var(0)],
                TypeSig::Bool,
                &[value],
            )?
            .ok_or_else(|| invalid("HashSet operation returned void"))?
            .as_i32()?
            != 0)
    }

    pub(super) fn linq_sequence_to_set(
        &mut self,
        source: Value,
        input: &TypeHandle,
        comparer: Value,
    ) -> VmResult<Value> {
        self.collections_hash_set_from_source(input.clone(), source, comparer)
    }

    pub(super) fn linq_raw_dispose(&mut self, enumerator: Value) -> VmResult<()> {
        if matches!(enumerator, Value::Null) {
            return Ok(());
        }
        let disposable = self.builtin_type("System.IDisposable");
        if self.assignable(&enumerator, &disposable)? {
            self.linq_dispose(enumerator)?;
        }
        Ok(())
    }

    fn linq_sequence_cast(&mut self, value: Value, output: &TypeHandle) -> VmResult<Value> {
        if matches!(value, Value::Null) {
            if self.nullable_inner(output)?.is_some() {
                return Ok(self.unbox_for_type(value, output)?);
            }
            if self.is_value_type(output)? {
                return Err(managed(
                    "System.NullReferenceException",
                    "unboxing null in Enumerable.Cast",
                )
                .into());
            }
            return Ok(Value::Null);
        }
        if self.is_value_type(output)? {
            return Ok(self.unbox_for_type(value, output)?);
        }
        if !self.assignable(&value, output)? {
            return Err(managed(
                "System.InvalidCastException",
                "Enumerable.Cast element type mismatch",
            )
            .into());
        }
        Ok(value)
    }

    pub(super) fn linq_sequence_move(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> Option<VmResult<bool>> {
        if !(TAKE_WHILE..=EXCEPT).contains(&op) {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([Value::Object(cursor), Value::Object(plan)]);
        let result = self.linq_sequence_move_inner(cursor, plan, op, input);
        self.transient_roots.truncate(mark);
        Some(result)
    }

    fn linq_sequence_move_inner(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> VmResult<bool> {
        if op == APPEND && self.linq_number(cursor, PHASE)? == 2 {
            self.linq_cursor_dispose(cursor)?;
            return Ok(false);
        }
        if raw_iterator(op) {
            let mut en = self.linq_get(cursor, ENUMERATOR)?;
            if matches!(en, Value::Null) {
                en = self
                    .linq_interface(
                        self.linq_get(plan, SOURCE)?,
                        "System.Collections.IEnumerable",
                        vec![],
                        "GetEnumerator",
                        vec![],
                        TypeSig::Object,
                        &[],
                    )?
                    .ok_or_else(|| invalid("nongeneric GetEnumerator returned void"))?;
                self.linq_put(cursor, ENUMERATOR, en.clone())?;
            }
            self.transient_roots.push(en.clone());
            loop {
                self.linq_work()?;
                if !self.linq_next(&en)? {
                    self.linq_cursor_dispose(cursor)?;
                    return Ok(false);
                }
                let value = self
                    .linq_interface(
                        en.clone(),
                        "System.Collections.IEnumerator",
                        vec![],
                        "get_Current",
                        vec![],
                        TypeSig::Object,
                        &[],
                    )?
                    .ok_or_else(|| invalid("nongeneric Current returned void"))?;
                let mark = self.transient_roots.len();
                self.transient_roots.push(value.clone());
                let matches = op == CAST
                    || !matches!(value, Value::Null) && self.assignable(&value, input)?;
                let result = if matches {
                    Some(self.linq_sequence_cast(value, input))
                } else {
                    None
                };
                self.transient_roots.truncate(mark);
                if let Some(value) = result {
                    return self.linq_yield(cursor, value?);
                }
            }
        }
        if op == PREPEND && self.linq_number(cursor, PHASE)? == 0 {
            self.linq_put(cursor, PHASE, Value::I32(1))?;
            return self.linq_yield(cursor, self.linq_get(plan, SECOND)?);
        }
        if matches!(op, UNION | INTERSECT | EXCEPT) {
            return self.linq_sequence_set_move(cursor, plan, op, input);
        }
        let en = self.linq_source_cursor(cursor, plan, input)?;
        self.transient_roots.push(en.clone());
        if op == ZIP {
            let second_type = self.linq_type(plan, INNER_TYPE)?;
            let mut second = self.linq_get(cursor, INNER_ENUMERATOR)?;
            if matches!(second, Value::Null) {
                second = self.linq_enumerator(self.linq_get(plan, SECOND)?, &second_type)?;
                self.linq_put(cursor, INNER_ENUMERATOR, second.clone())?;
            }
            self.transient_roots.push(second.clone());
            if !self.linq_next(&en)? || !self.linq_next(&second)? {
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            let first_value = self.linq_current(&en, input)?;
            self.transient_roots.push(first_value.clone());
            let second_value = self.linq_current(&second, &second_type)?;
            self.transient_roots.push(second_value.clone());
            let result =
                self.linq_delegate(self.linq_get(plan, FUNCTION)?, &[first_value, second_value])?;
            return self.linq_yield(cursor, result);
        }
        loop {
            self.linq_work()?;
            if !self.linq_next(&en)? {
                if op == APPEND {
                    self.linq_put(cursor, ENUMERATOR, Value::Null)?;
                    self.linq_dispose(en.clone())?;
                    self.linq_put(cursor, PHASE, Value::I32(2))?;
                    return self.linq_yield(cursor, self.linq_get(plan, SECOND)?);
                }
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            let value = self.linq_current(&en, input)?;
            if matches!(op, APPEND | PREPEND)
                || op == SKIP_WHILE && self.linq_number(cursor, PHASE)? == 1
            {
                return self.linq_yield(cursor, value);
            }
            let indexed = self.linq_number(plan, INDEXED)? != 0;
            let mut args = vec![value.clone()];
            if indexed {
                args.push(Value::I32(self.linq_increment(cursor)?));
            }
            let matched = self
                .linq_delegate(self.linq_get(plan, FUNCTION)?, &args)?
                .as_i32()?
                != 0;
            if op == TAKE_WHILE {
                if matched {
                    return self.linq_yield(cursor, value);
                }
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            if !matched {
                self.linq_put(cursor, PHASE, Value::I32(1))?;
                return self.linq_yield(cursor, value);
            }
        }
    }

    fn linq_sequence_set_move(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> VmResult<bool> {
        let mut set = self.linq_get(cursor, SEEN)?;
        if matches!(set, Value::Null) {
            let comparer = self.linq_get(plan, COMPARER)?;
            set = if op == UNION {
                self.collections_new_hash_set(input.clone(), comparer)?
            } else {
                self.linq_sequence_to_set(self.linq_get(plan, SECOND)?, input, comparer)?
            };
            self.linq_put(cursor, SEEN, set.clone())?;
            if op != UNION {
                self.linq_put(cursor, PHASE, Value::I32(1))?;
            }
        }
        self.transient_roots.push(set.clone());
        let mut en = self.linq_source_cursor(cursor, plan, input)?;
        self.transient_roots.push(en.clone());
        loop {
            self.linq_work()?;
            if !self.linq_next(&en)? {
                if op == UNION && self.linq_number(cursor, PHASE)? == 0 {
                    self.linq_put(cursor, ENUMERATOR, Value::Null)?;
                    self.linq_dispose(en)?;
                    self.linq_put(cursor, PHASE, Value::I32(1))?;
                    en = self.linq_enumerator(self.linq_get(plan, SECOND)?, input)?;
                    self.linq_put(cursor, ENUMERATOR, en.clone())?;
                    self.transient_roots.push(en.clone());
                    continue;
                }
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            let value = self.linq_current(&en, input)?;
            let mark = self.transient_roots.len();
            self.transient_roots.push(value.clone());
            let result = self.linq_sequence_set_action(
                set.clone(),
                input,
                if op == INTERSECT { "Remove" } else { "Add" },
                value.clone(),
            );
            self.transient_roots.truncate(mark);
            if result? {
                return self.linq_yield(cursor, value);
            }
        }
    }
}
