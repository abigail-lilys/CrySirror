//! Selected .NET 6+ LINQ operators, including .NET 10 outer joins.
//! Plans, ring buffers, key sets and all iterator state are traced managed values.
use super::advanced::{DATA, GROUP_INDEX, INNER_KEY_SELECTOR, KEY_TYPE};
use super::*;
mod terminals;
#[cfg(test)]
mod tests;

const CHUNK: i32 = 30;
const DISTINCT_BY: i32 = 31;
const UNION_BY: i32 = 32;
const INTERSECT_BY: i32 = 33;
const EXCEPT_BY: i32 = 34;
const ZIP_TUPLE: i32 = 35;
const TAKE_RANGE: i32 = 36;
const LEFT_JOIN: i32 = 37;
const RIGHT_JOIN: i32 = 38;
const THIRD: u32 = 0xfa10_0201;
const THIRD_TYPE: u32 = 0xfa10_0202;
pub(super) const THIRD_ENUMERATOR: u32 = 0xfa10_0203;
pub(super) const BUFFER_DATA: u32 = 0xfa10_0204;
const START: u32 = 0xfa10_0205;
const END: u32 = 0xfa10_0206;
const RING_HEAD: u32 = 0xfa10_0207;
const MODE: u32 = 0xfa10_0208;

pub(super) fn has_finally(op: i32) -> bool {
    (CHUNK..=RIGHT_JOIN).contains(&op)
}

impl Runtime {
    fn linq_modern_type(&mut self, name: &str, args: &[TypeHandle]) -> TypeHandle {
        let mut ty = self.builtin_type(name);
        ty.generic_args = (args.to_vec()).into();
        ty
    }
    fn linq_modern_sequence_type(&mut self, input: &TypeHandle) -> TypeHandle {
        self.linq_modern_type(
            "System.Collections.Generic.IEnumerable`1",
            std::slice::from_ref(input),
        )
    }
    fn linq_modern_signature(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<TypeHandle> {
        if e.signature.has_this
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || !e.owner.generic_args.is_empty()
            || e.signature.params.len() != args.len()
            || e.method_args.is_empty()
            || e.signature.generic_arity as usize != e.method_args.len()
        {
            return Err(unsupported(e));
        }
        let ts = e
            .signature
            .params
            .iter()
            .map(|s| self.resolve_sig(e.assembly, s, &[], &e.method_args))
            .collect::<Result<Vec<_>>>()?;
        let result = self.resolve_sig(e.assembly, &e.signature.return_type, &[], &e.method_args)?;
        let input = e.method_args[0].clone();
        let seq = self.linq_modern_sequence_type(&input);
        let mut output = input.clone();
        let arity = e.method_args.len();
        let valid = match e.name.as_str() {
            "Chunk" if arity == 1 => {
                output = self.compound_type(input, CompoundTypeKind::Vector)?;
                ts == [seq, TypeHandle::builtin(8)]
                    && result == self.linq_modern_sequence_type(&output)
            }
            "Take" if arity == 1 => {
                ts == [seq.clone(), self.builtin_type("System.Range")] && result == seq
            }
            "TakeLast" | "SkipLast" if arity == 1 => {
                ts == [seq.clone(), TypeHandle::builtin(8)] && result == seq
            }
            "ElementAt" | "ElementAtOrDefault" if arity == 1 => {
                ts == [seq, self.builtin_type("System.Index")] && result == input
            }
            "FirstOrDefault" | "LastOrDefault" | "SingleOrDefault" if arity == 1 => {
                let pred = self
                    .linq_modern_type("System.Func`2", &[input.clone(), TypeHandle::builtin(2)]);
                (ts == [seq.clone(), input.clone()] || ts == [seq, pred, input.clone()])
                    && result == input
            }
            "DistinctBy" | "UnionBy" | "IntersectBy" | "ExceptBy" | "MinBy" | "MaxBy"
                if arity == 2 =>
            {
                let key = e.method_args[1].clone();
                let selector =
                    self.linq_modern_type("System.Func`2", &[input.clone(), key.clone()]);
                let comparer = self.linq_modern_type(
                    if matches!(e.name.as_str(), "MinBy" | "MaxBy") {
                        "System.Collections.Generic.IComparer`1"
                    } else {
                        "System.Collections.Generic.IEqualityComparer`1"
                    },
                    std::slice::from_ref(&key),
                );
                let mut expected = vec![seq.clone()];
                if e.name == "UnionBy" {
                    expected.push(seq.clone());
                }
                if matches!(e.name.as_str(), "IntersectBy" | "ExceptBy") {
                    expected.push(self.linq_modern_sequence_type(&key));
                }
                expected.push(selector);
                let required = expected.len();
                if ts.len() == required + 1 {
                    expected.push(comparer);
                }
                ts == expected
                    && result
                        == if matches!(e.name.as_str(), "MinBy" | "MaxBy") {
                            input
                        } else {
                            seq
                        }
            }
            "Zip" if (2..=3).contains(&arity) => {
                let expected = e
                    .method_args
                    .iter()
                    .map(|t| self.linq_modern_sequence_type(t))
                    .collect::<Vec<_>>();
                output =
                    self.linq_modern_type(&format!("System.ValueTuple`{arity}"), &e.method_args);
                ts == expected && result == self.linq_modern_sequence_type(&output)
            }
            "LeftJoin" | "RightJoin" if arity == 4 => {
                let inner = e.method_args[1].clone();
                let key = e.method_args[2].clone();
                output = e.method_args[3].clone();
                let mut expected = vec![
                    seq,
                    self.linq_modern_sequence_type(&inner),
                    self.linq_modern_type("System.Func`2", &[input.clone(), key.clone()]),
                    self.linq_modern_type("System.Func`2", &[inner.clone(), key.clone()]),
                    self.linq_modern_type("System.Func`3", &[input, inner, output.clone()]),
                ];
                if ts.len() == 6 {
                    expected.push(self.linq_modern_type(
                        "System.Collections.Generic.IEqualityComparer`1",
                        &[key],
                    ));
                }
                ts == expected && result == self.linq_modern_sequence_type(&output)
            }
            _ => false,
        };
        if valid {
            Ok(output)
        } else {
            Err(unsupported(e))
        }
    }

    pub(super) fn linq_modern_enumerable(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Value>> {
        let name = e.name.as_str();
        let dedicated = matches!(
            name,
            "Chunk"
                | "DistinctBy"
                | "UnionBy"
                | "IntersectBy"
                | "ExceptBy"
                | "MinBy"
                | "MaxBy"
                | "TakeLast"
                | "SkipLast"
                | "LeftJoin"
                | "RightJoin"
        );
        let overload = match name {
            "Zip" => {
                e.signature.params.len() == 2
                    || (e.signature.params.len() == 3
                        && self
                            .linq_parameter_type(e, 2)
                            .and_then(|t| self.base_type_name(&t))
                            .is_ok_and(|n| n == "System.Collections.Generic.IEnumerable`1"))
            }
            "Take" => {
                e.signature.params.len() == 2
                    && self
                        .linq_parameter_type(e, 1)
                        .and_then(|t| self.base_type_name(&t))
                        .is_ok_and(|n| n == "System.Range")
            }
            "ElementAt" | "ElementAtOrDefault" => {
                e.signature.params.len() == 2
                    && self
                        .linq_parameter_type(e, 1)
                        .and_then(|t| self.base_type_name(&t))
                        .is_ok_and(|n| n == "System.Index")
            }
            "FirstOrDefault" | "LastOrDefault" | "SingleOrDefault" => {
                e.signature.params.len() == 3
                    || (e.signature.params.len() == 2
                        && self
                            .linq_parameter_type(e, 1)
                            .is_ok_and(|t| e.method_args.first() == Some(&t)))
            }
            _ => false,
        };
        if !dedicated && !overload {
            return None;
        }
        Some((|| {
            let output = self.linq_modern_signature(e, args)?;
            not_null(&args[0], "source")?;
            let input = e.method_args[0].clone();
            match name {
                "ElementAt" | "ElementAtOrDefault" => self.linq_index_terminal(
                    args[0].clone(),
                    &input,
                    self.index_encoded(&args[1])?,
                    name.ends_with("OrDefault"),
                ),
                "FirstOrDefault" | "LastOrDefault" | "SingleOrDefault" => {
                    self.linq_explicit_default(name, args, &input)
                }
                "MinBy" | "MaxBy" => {
                    self.linq_extreme_by(name == "MaxBy", args, &input, &e.method_args[1])
                }
                "Chunk" => {
                    let size = args[1].as_i32()?;
                    if size <= 0 {
                        return Err(managed("System.ArgumentOutOfRangeException", "size").into());
                    }
                    Ok(self.linq_plan(
                        CHUNK,
                        output,
                        input,
                        vec![(SOURCE, args[0].clone()), (NUMBER, Value::I32(size))],
                    )?)
                }
                "Take" | "TakeLast" | "SkipLast" => {
                    let (start, end) = if name == "Take" {
                        self.range_encoded(&args[1])?
                    } else if name == "TakeLast" {
                        (!args[1].as_i32()?.max(0), !0)
                    } else {
                        (0, !args[1].as_i32()?.max(0))
                    };
                    let empty = (start >= 0 && end >= 0 && start >= end)
                        || (start < 0 && (!start == 0 || (end < 0 && !end >= !start)));
                    Ok(self.linq_plan(
                        if empty { EMPTY } else { TAKE_RANGE },
                        output,
                        input,
                        vec![
                            (SOURCE, args[0].clone()),
                            (START, Value::I32(start)),
                            (END, Value::I32(end)),
                        ],
                    )?)
                }
                "DistinctBy" | "UnionBy" | "IntersectBy" | "ExceptBy" => {
                    let at = if name == "DistinctBy" { 1 } else { 2 };
                    if at == 2 {
                        not_null(&args[1], "second")?;
                    }
                    not_null(&args[at], "keySelector")?;
                    let op = match name {
                        "DistinctBy" => DISTINCT_BY,
                        "UnionBy" => UNION_BY,
                        "IntersectBy" => INTERSECT_BY,
                        _ => EXCEPT_BY,
                    };
                    Ok(self.linq_plan(
                        op,
                        output,
                        input,
                        vec![
                            (SOURCE, args[0].clone()),
                            (
                                SECOND,
                                if at == 2 {
                                    args[1].clone()
                                } else {
                                    Value::Null
                                },
                            ),
                            (FUNCTION, args[at].clone()),
                            (
                                KEY_TYPE,
                                Value::Token(RuntimeToken::Type((e.method_args[1].clone()).into())),
                            ),
                            (COMPARER, args.get(at + 1).cloned().unwrap_or(Value::Null)),
                        ],
                    )?)
                }
                "Zip" => {
                    not_null(&args[1], "second")?;
                    if args.len() == 3 {
                        not_null(&args[2], "third")?;
                    }
                    Ok(self.linq_plan(
                        ZIP_TUPLE,
                        output,
                        input,
                        vec![
                            (SOURCE, args[0].clone()),
                            (SECOND, args[1].clone()),
                            (
                                INNER_TYPE,
                                Value::Token(RuntimeToken::Type((e.method_args[1].clone()).into())),
                            ),
                            (THIRD, args.get(2).cloned().unwrap_or(Value::Null)),
                            (
                                THIRD_TYPE,
                                e.method_args
                                    .get(2)
                                    .map(|t| Value::Token(RuntimeToken::Type(t.clone().into())))
                                    .unwrap_or(Value::Null),
                            ),
                        ],
                    )?)
                }
                "LeftJoin" | "RightJoin" => {
                    for (n, label) in [
                        (1, "inner"),
                        (2, "outerKeySelector"),
                        (3, "innerKeySelector"),
                        (4, "resultSelector"),
                    ] {
                        not_null(&args[n], label)?;
                    }
                    let reverse = name == "RightJoin";
                    let outer = usize::from(reverse);
                    let inner = 1 - outer;
                    Ok(self.linq_plan(
                        if reverse { RIGHT_JOIN } else { LEFT_JOIN },
                        output,
                        e.method_args[outer].clone(),
                        vec![
                            (SOURCE, args[outer].clone()),
                            (SECOND, args[inner].clone()),
                            (
                                INNER_TYPE,
                                Value::Token(RuntimeToken::Type((e.method_args[inner].clone()).into())),
                            ),
                            (
                                KEY_TYPE,
                                Value::Token(RuntimeToken::Type((e.method_args[2].clone()).into())),
                            ),
                            (FUNCTION, args[outer + 2].clone()),
                            (INNER_KEY_SELECTOR, args[inner + 2].clone()),
                            (RESULT_FUNCTION, args[4].clone()),
                            (COMPARER, args.get(5).cloned().unwrap_or(Value::Null)),
                        ],
                    )?)
                }
                _ => Err(unsupported(e)),
            }
        })())
    }

    pub(super) fn linq_modern_move(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> Option<VmResult<bool>> {
        if !has_finally(op) {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([Value::Object(cursor), Value::Object(plan)]);
        let result = self.linq_modern_move_inner(cursor, plan, op, input);
        self.transient_roots.truncate(mark);
        Some(result)
    }
    fn linq_modern_move_inner(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> VmResult<bool> {
        if op == TAKE_RANGE {
            return self.linq_range_next(cursor, plan, input);
        }
        if matches!(op, LEFT_JOIN | RIGHT_JOIN) {
            return self.linq_outer_join_next(cursor, plan, op, input);
        }
        if op == CHUNK && self.linq_number(cursor, PHASE)? == 2 {
            self.linq_cursor_dispose(cursor)?;
            return Ok(false);
        }
        if matches!(op, DISTINCT_BY | UNION_BY | INTERSECT_BY | EXCEPT_BY)
            && matches!(self.linq_get(cursor, SEEN)?, Value::Null)
        {
            let key = self.linq_type(plan, KEY_TYPE)?;
            let comparer = self.linq_get(plan, COMPARER)?;
            let set = if matches!(op, INTERSECT_BY | EXCEPT_BY) {
                self.linq_sequence_to_set(self.linq_get(plan, SECOND)?, &key, comparer)?
            } else {
                self.collections_new_hash_set(key, comparer)?
            };
            self.linq_put(cursor, SEEN, set)?;
        }
        let mut en = self.linq_source_cursor(cursor, plan, input)?;
        let en_root = self.transient_roots.len();
        self.transient_roots.push(en.clone());
        if op == ZIP_TUPLE {
            let inner_type = self.linq_type(plan, INNER_TYPE)?;
            let mut second = self.linq_get(cursor, INNER_ENUMERATOR)?;
            if matches!(second, Value::Null) {
                second = self.linq_enumerator(self.linq_get(plan, SECOND)?, &inner_type)?;
                self.linq_put(cursor, INNER_ENUMERATOR, second.clone())?;
            }
            self.transient_roots.push(second.clone());
            let third_source = self.linq_get(plan, THIRD)?;
            let mut third = self.linq_get(cursor, THIRD_ENUMERATOR)?;
            if !matches!(third_source, Value::Null) && matches!(third, Value::Null) {
                third = self.linq_enumerator(third_source, &self.linq_type(plan, THIRD_TYPE)?)?;
                self.linq_put(cursor, THIRD_ENUMERATOR, third.clone())?;
            }
            self.transient_roots.push(third.clone());
            if self.linq_next(&en)?
                && self.linq_next(&second)?
                && (matches!(third, Value::Null) || self.linq_next(&third)?)
            {
                let first_value = self.linq_current(&en, input)?;
                self.transient_roots.push(first_value.clone());
                let second_value = self.linq_current(&second, &inner_type)?;
                self.transient_roots.push(second_value.clone());
                let mut values = vec![first_value, second_value];
                if !matches!(third, Value::Null) {
                    values.push(self.linq_current(&third, &self.linq_type(plan, THIRD_TYPE)?)?);
                }
                let output = self.object_type_data(self.heap.get(plan)?).generic_args[0].clone();
                let tuple = self.tuple_value(&output, &values)?;
                return self.linq_yield(cursor, tuple);
            }
            self.linq_cursor_dispose(cursor)?;
            return Ok(false);
        }
        if op == CHUNK {
            if !self.linq_next(&en)? {
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            let data = self.linq_array(input.clone(), vec![])?;
            self.transient_roots.push(data.clone());
            let size = self.linq_number(plan, NUMBER)? as usize;
            loop {
                self.linq_work()?;
                let value = self.linq_current(&en, input)?;
                self.linq_push(&data, value)?;
                if self.linq_len(&data)? == size {
                    break;
                }
                if !self.linq_next(&en)? {
                    self.linq_put(cursor, PHASE, Value::I32(2))?;
                    break;
                }
            }
            return self.linq_yield(cursor, data);
        }
        let key_type = self.linq_type(plan, KEY_TYPE)?;
        let set = self.linq_get(cursor, SEEN)?;
        self.transient_roots.push(set.clone());
        let mark = self.transient_roots.len();
        loop {
            self.transient_roots.truncate(mark);
            self.linq_work()?;
            if !self.linq_next(&en)? {
                if op == UNION_BY && self.linq_number(cursor, PHASE)? == 0 {
                    self.linq_put(cursor, ENUMERATOR, Value::Null)?;
                    self.linq_dispose(en)?;
                    self.linq_put(cursor, PHASE, Value::I32(1))?;
                    en = self.linq_enumerator(self.linq_get(plan, SECOND)?, input)?;
                    self.linq_put(cursor, ENUMERATOR, en.clone())?;
                    self.transient_roots[en_root] = en.clone();
                    continue;
                }
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            let item = self.linq_current(&en, input)?;
            self.transient_roots.push(item.clone());
            let key =
                self.linq_delegate(self.linq_get(plan, FUNCTION)?, std::slice::from_ref(&item))?;
            self.transient_roots.push(key.clone());
            if self.linq_sequence_set_action(
                set.clone(),
                &key_type,
                if op == INTERSECT_BY { "Remove" } else { "Add" },
                key,
            )? {
                return self.linq_yield(cursor, item);
            }
        }
    }

    // Fixed maximum retention, with lazy capacity growth, for from-end operations.
    fn linq_ring_push(
        &mut self,
        data: &Value,
        head: &mut usize,
        limit: usize,
        value: Value,
    ) -> Result<Option<Value>> {
        if limit == 0 {
            return Ok(Some(value));
        }
        if self.linq_len(data)? < limit {
            self.linq_push(data, value)?;
            return Ok(None);
        }
        let old = self.linq_at(data, *head)?;
        self.linq_set(data, *head, value)?;
        *head = (*head + 1) % limit;
        Ok(Some(old))
    }
    pub(super) fn linq_try_count(
        &mut self,
        source: &Value,
        input: &TypeHandle,
    ) -> VmResult<Option<i32>> {
        let collection = self.linq_modern_type(
            "System.Collections.Generic.ICollection`1",
            std::slice::from_ref(input),
        );
        let (owner, args) = if self.assignable(source, &collection)? {
            (
                "System.Collections.Generic.ICollection`1",
                vec![input.clone()],
            )
        } else {
            let collection = self.builtin_type("System.Collections.ICollection");
            if !self.assignable(source, &collection)? {
                return Ok(None);
            }
            ("System.Collections.ICollection", vec![])
        };
        Ok(Some(
            self.linq_interface(
                source.clone(),
                owner,
                args,
                "get_Count",
                vec![],
                TypeSig::I4,
                &[],
            )?
            .ok_or_else(|| invalid("collection Count returned void"))?
            .as_i32()?,
        ))
    }
    fn linq_list_item(&mut self, source: Value, input: &TypeHandle, index: i32) -> VmResult<Value> {
        self.linq_interface(
            source,
            "System.Collections.Generic.IList`1",
            vec![input.clone()],
            "get_Item",
            vec![TypeSig::I4],
            TypeSig::Var(0),
            &[Value::I32(index)],
        )?
        .ok_or_else(|| invalid("list indexer returned void").into())
    }
    fn linq_range_next(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        input: &TypeHandle,
    ) -> VmResult<bool> {
        let source = self.linq_get(plan, SOURCE)?;
        if self.linq_number(cursor, PHASE)? == 0 {
            let mut start = self.linq_number(plan, START)?;
            let mut end = self.linq_number(plan, END)?;
            if start < 0 || end < 0 {
                if let Some(count) = self.linq_try_count(&source, input)? {
                    start = if start < 0 {
                        (count - !start).max(0)
                    } else {
                        start
                    };
                    end = if end < 0 {
                        count - !end
                    } else {
                        count.min(end)
                    };
                    if start >= end {
                        self.linq_cursor_dispose(cursor)?;
                        return Ok(false);
                    }
                }
            }
            self.linq_put(cursor, START, Value::I32(start))?;
            self.linq_put(cursor, END, Value::I32(end))?;
            self.linq_put(cursor, RING_HEAD, Value::I32(0))?;
            self.linq_put(cursor, PHASE, Value::I32(1))?;
            let list = self.linq_modern_type(
                "System.Collections.Generic.IList`1",
                std::slice::from_ref(input),
            );
            if start >= 0 && end >= 0 && self.assignable(&source, &list)? {
                self.linq_put(cursor, MODE, Value::I32(3))?;
            } else {
                self.linq_put(cursor, MODE, Value::I32(if start < 0 { 2 } else { 1 }))?;
                let en = self.linq_source_cursor(cursor, plan, input)?;
                self.transient_roots.push(en.clone());
                if start >= 0 {
                    for _ in 0..start {
                        self.linq_work()?;
                        if !self.linq_next(&en)? {
                            self.linq_cursor_dispose(cursor)?;
                            return Ok(false);
                        }
                    }
                }
                if start < 0 || end < 0 {
                    let data = self.linq_array(input.clone(), vec![])?;
                    self.linq_put(cursor, BUFFER_DATA, data.clone())?;
                    self.transient_roots.push(data.clone());
                    if start < 0 {
                        let mut head = 0;
                        let mut count: i32 = 0;
                        while self.linq_next(&en)? {
                            self.linq_work()?;
                            let value = self.linq_current(&en, input)?;
                            self.linq_ring_push(&data, &mut head, (!start) as usize, value)?;
                            count = count.checked_add(1).ok_or_else(overflow)?;
                        }
                        self.linq_put(cursor, ENUMERATOR, Value::Null)?;
                        self.linq_dispose(en)?;
                        let from = (count - !start).max(0);
                        let to = if end < 0 {
                            count - !end
                        } else {
                            count.min(end)
                        };
                        self.linq_put(cursor, NUMBER, Value::I32((to - from).max(0)))?;
                        self.linq_put(cursor, RING_HEAD, Value::I32(head as i32))?;
                    }
                }
            }
        }
        let mode = self.linq_number(cursor, MODE)?;
        let start = self.linq_number(cursor, START)?;
        let end = self.linq_number(cursor, END)?;
        let offset = self
            .linq_number(cursor, INDEX)?
            .checked_add(1)
            .ok_or_else(overflow)?;
        if mode == 2 {
            if offset >= self.linq_number(cursor, NUMBER)? {
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            let data = self.linq_get(cursor, BUFFER_DATA)?;
            let head = self.linq_number(cursor, RING_HEAD)? as usize;
            let position = (head + offset as usize) % self.linq_len(&data)?;
            let value = self.linq_at(&data, position)?;
            let default = self.default_value(input)?;
            self.linq_set(&data, position, default)?;
            self.linq_increment(cursor)?;
            return self.linq_yield(cursor, value);
        }
        if end >= 0 && offset >= end - start {
            self.linq_cursor_dispose(cursor)?;
            return Ok(false);
        }
        if mode == 3 {
            let index = start.checked_add(offset).ok_or_else(overflow)?;
            if index
                >= self
                    .linq_try_count(&source, input)?
                    .ok_or_else(|| invalid("list count unavailable"))?
            {
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            let value = self.linq_list_item(source, input, index)?;
            self.linq_increment(cursor)?;
            return self.linq_yield(cursor, value);
        }
        let en = self.linq_get(cursor, ENUMERATOR)?;
        self.transient_roots.push(en.clone());
        while self.linq_next(&en)? {
            self.linq_work()?;
            let value = self.linq_current(&en, input)?;
            let value = if end < 0 {
                let mut head = self.linq_number(cursor, RING_HEAD)? as usize;
                let value = self.linq_ring_push(
                    &self.linq_get(cursor, BUFFER_DATA)?,
                    &mut head,
                    (!end) as usize,
                    value,
                )?;
                self.linq_put(cursor, RING_HEAD, Value::I32(head as i32))?;
                value
            } else {
                Some(value)
            };
            if let Some(value) = value {
                self.linq_increment(cursor)?;
                return self.linq_yield(cursor, value);
            }
        }
        self.linq_cursor_dispose(cursor)?;
        Ok(false)
    }

    fn linq_outer_join_next(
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
            self.linq_put(cursor, DATA, lookup)?;
            self.linq_put(cursor, PHASE, Value::I32(1))?;
        }
        let lookup = self.linq_get(cursor, DATA)?;
        self.transient_roots.push(lookup.clone());
        let mut group = self.linq_get(cursor, SEEN)?;
        let item;
        let mut index = if matches!(group, Value::Null) {
            0
        } else {
            self.linq_number(cursor, GROUP_INDEX)? as usize
        };
        if !matches!(group, Value::Null)
            && index >= self.linq_len(&self.linq_get(group.as_object()?, DATA)?)?
        {
            group = Value::Null;
            self.linq_put(cursor, SEEN, Value::Null)?;
        }
        if matches!(group, Value::Null) {
            if self.linq_number(cursor, PHASE)? == 2 && !self.linq_next(&en)? {
                self.linq_cursor_dispose(cursor)?;
                return Ok(false);
            }
            self.linq_put(cursor, PHASE, Value::I32(2))?;
            item = self.linq_current(&en, input)?;
            self.linq_put(cursor, OUTER, item.clone())?;
            self.transient_roots.push(item.clone());
            let key =
                self.linq_delegate(self.linq_get(plan, FUNCTION)?, std::slice::from_ref(&item))?;
            self.transient_roots.push(key.clone());
            group = self.linq_lookup_find(lookup.as_object()?, &key)?;
            self.linq_put(cursor, SEEN, group.clone())?;
            index = 0;
        } else {
            item = self.linq_get(cursor, OUTER)?;
        }
        self.transient_roots.push(item.clone());
        let other = if matches!(group, Value::Null) {
            self.default_value(&inner_type)?
        } else {
            self.linq_put(cursor, GROUP_INDEX, Value::I32((index + 1) as i32))?;
            self.linq_at(&self.linq_get(group.as_object()?, DATA)?, index)?
        };
        let values = if op == LEFT_JOIN {
            [item, other]
        } else {
            [other, item]
        };
        let value = self.linq_delegate(self.linq_get(plan, RESULT_FUNCTION)?, &values)?;
        self.linq_yield(cursor, value)
    }
}
