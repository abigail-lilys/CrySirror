use super::super::advanced::KEY_TYPE;
use super::*;

impl Runtime {
    pub(super) fn linq_completion_create(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Value> {
        let (parameters, result) = self.linq_completion_shape(e, args)?;
        let arity = e.method_args.len();
        let input = e
            .method_args
            .first()
            .cloned()
            .ok_or_else(|| unsupported(e))?;
        let sequence = self.linq_completion_sequence(&input);
        match e.name.as_str() {
            "Order" | "OrderDescending" => {
                let comparer = self.linq_completion_type(
                    "System.Collections.Generic.IComparer`1",
                    std::slice::from_ref(&input),
                );
                let ordered = self.linq_completion_type(
                    "System.Linq.IOrderedEnumerable`1",
                    std::slice::from_ref(&input),
                );
                if arity != 1
                    || !(parameters == [sequence.clone()] || parameters == [sequence, comparer])
                    || result != ordered
                {
                    return Err(unsupported(e));
                }
                not_null(&args[0], "source")?;
                self.linq_order_plan(
                    args[0].clone(),
                    input.clone(),
                    input,
                    Value::Null,
                    args.get(1).cloned().unwrap_or(Value::Null),
                    e.name == "OrderDescending",
                    Value::Null,
                )
            }
            "Index" => {
                let pair = self.linq_completion_type(
                    "System.ValueTuple`2",
                    &[TypeHandle::builtin(8), input.clone()],
                );
                if arity != 1
                    || parameters != [sequence]
                    || result != self.linq_completion_sequence(&pair)
                {
                    return Err(unsupported(e));
                }
                not_null(&args[0], "source")?;
                Ok(self.linq_plan(INDEX_PAIRS, pair, input, vec![(SOURCE, args[0].clone())])?)
            }
            "TryGetNonEnumeratedCount" => {
                let reference =
                    self.compound_type(TypeHandle::builtin(8), CompoundTypeKind::ByRef)?;
                if arity != 1
                    || parameters != [sequence, reference]
                    || result != TypeHandle::builtin(2)
                {
                    return Err(unsupported(e));
                }
                not_null(&args[0], "source")?;
                let Value::ByRef(reference) = &args[1] else {
                    return Err(invalid("count must be addressable").into());
                };
                let count = self.linq_completion_count(&args[0], &input)?;
                self.write_byref(reference, Value::I32(count.unwrap_or(0)))?;
                Ok(Value::I32(i32::from(count.is_some())))
            }
            "CountBy" | "AggregateBy" => {
                let counts = e.name == "CountBy";
                if arity != if counts { 2 } else { 3 } {
                    return Err(unsupported(e));
                }
                let key = e.method_args[1].clone();
                let accumulate = if counts {
                    TypeHandle::builtin(8)
                } else {
                    e.method_args[2].clone()
                };
                let key_selector =
                    self.linq_completion_type("System.Func`2", &[input.clone(), key.clone()]);
                let comparer = self.linq_completion_type(
                    "System.Collections.Generic.IEqualityComparer`1",
                    std::slice::from_ref(&key),
                );
                let pair = self.linq_completion_type(
                    "System.Collections.Generic.KeyValuePair`2",
                    &[key.clone(), accumulate.clone()],
                );
                let mut expected = vec![sequence, key_selector];
                let mut factory = false;
                if !counts {
                    let seed_selector = self
                        .linq_completion_type("System.Func`2", &[key.clone(), accumulate.clone()]);
                    factory = parameters.get(2) == Some(&seed_selector);
                    expected.push(if factory {
                        seed_selector
                    } else {
                        accumulate.clone()
                    });
                    expected.push(self.linq_completion_type(
                        "System.Func`3",
                        &[accumulate.clone(), input.clone(), accumulate],
                    ));
                }
                expected.push(comparer);
                if parameters != expected || result != self.linq_completion_sequence(&pair) {
                    return Err(unsupported(e));
                }
                not_null(&args[0], "source")?;
                not_null(&args[1], "keySelector")?;
                if factory {
                    not_null(&args[2], "seedSelector")?;
                }
                if !counts {
                    not_null(&args[3], "func")?;
                }
                Ok(self.linq_plan(
                    if counts { COUNT_BY } else { AGGREGATE_BY },
                    pair.clone(),
                    input,
                    vec![
                        (SOURCE, args[0].clone()),
                        (FUNCTION, args[1].clone()),
                        (KEY_TYPE, Value::Token(RuntimeToken::Type(key.into()))),
                        (RESULT_TYPE, Value::Token(RuntimeToken::Type(pair.into()))),
                        (
                            ACCUMULATOR,
                            if counts {
                                Value::I32(0)
                            } else {
                                args[2].clone()
                            },
                        ),
                        (
                            RESULT_FUNCTION,
                            if counts { Value::Null } else { args[3].clone() },
                        ),
                        (SEED_FACTORY, Value::I32(i32::from(factory))),
                        (COMPARER, args.last().cloned().unwrap()),
                    ],
                )?)
            }
            _ => Err(unsupported(e)),
        }
    }

    pub(in crate::runtime::linq) fn linq_completion_count(
        &mut self,
        source: &Value,
        input: &TypeHandle,
    ) -> VmResult<Option<i32>> {
        let ty = self.value_type(source)?;
        if ty.is_builtin()
            && matches!(
                self.base_type_name(&ty)?.as_str(),
                "UnityClr.LinqEnumerable`1" | "UnityClr.LinqOrdered`1"
            )
        {
            let plan = source.as_object()?;
            let op = self.linq_number(plan, OP)?;
            match op {
                EMPTY => return Ok(Some(0)),
                RANGE | REPEAT => return Ok(Some(self.linq_number(plan, NUMBER)?)),
                SELECT | TAKE | SKIP | CONCAT | DEFAULT_IF_EMPTY | INDEX_PAIRS | SHUFFLE => {
                    let inner_type = self.linq_type(plan, INPUT_TYPE)?;
                    let source = self.linq_get(plan, SOURCE)?;
                    let Some(count) = self.linq_completion_count(&source, &inner_type)? else {
                        return Ok(None);
                    };
                    return Ok(match op {
                        TAKE => Some(count.min(self.linq_number(plan, NUMBER)?)),
                        SKIP => Some(count.saturating_sub(self.linq_number(plan, NUMBER)?).max(0)),
                        DEFAULT_IF_EMPTY => Some(count.max(1)),
                        CONCAT => {
                            let second = self.linq_get(plan, SECOND)?;
                            match self.linq_completion_count(&second, &inner_type)? {
                                Some(other) => Some(count.checked_add(other).ok_or_else(overflow)?),
                                None => None,
                            }
                        }
                        _ => Some(count),
                    });
                }
                _ => return Ok(None),
            }
        }
        self.linq_try_count(source, input)
    }

    pub(super) fn linq_completion_next(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> VmResult<bool> {
        if op == INDEX_PAIRS {
            let en = self.linq_source_cursor(cursor, plan, input)?;
            if self.linq_next(&en)? {
                let index = self.linq_increment(cursor)?;
                let value = self.linq_current(&en, input)?;
                let output = self.object_type_data(self.heap.get(plan)?).generic_args[0].clone();
                let pair = self.tuple_value(&output, &[Value::I32(index), value])?;
                return self.linq_yield(cursor, pair);
            }
            self.linq_cursor_dispose(cursor)?;
            return Ok(false);
        }
        if self.linq_number(cursor, PHASE)? == 0 {
            self.linq_put(cursor, PHASE, Value::I32(1))?;
            self.linq_grouped_build(cursor, plan, op, input)?;
        }
        let data = self.linq_get(cursor, GROUPED_DATA)?;
        let index = i64::from(self.linq_number(cursor, INDEX)?) + 1;
        if index < self.linq_len(&data)? as i64 {
            self.linq_put(cursor, INDEX, Value::I32(index as i32))?;
            return self.linq_yield(cursor, self.linq_at(&data, index as usize)?);
        }
        self.linq_cursor_dispose(cursor)?;
        Ok(false)
    }

    fn linq_grouped_build(
        &mut self,
        cursor: ObjectRef,
        plan: ObjectRef,
        op: i32,
        input: &TypeHandle,
    ) -> VmResult<()> {
        let en = self.linq_source_cursor(cursor, plan, input)?;
        let pair_type = self.linq_type(plan, RESULT_TYPE)?;
        let key_type = self.linq_type(plan, KEY_TYPE)?;
        let data = self.linq_array(pair_type.clone(), vec![])?;
        self.linq_put(cursor, GROUPED_DATA, data.clone())?;
        let comparer = self.linq_get(plan, COMPARER)?;
        let selector = self.linq_get(plan, FUNCTION)?;
        let function = self.linq_get(plan, RESULT_FUNCTION)?;
        let seed = self.linq_get(plan, ACCUMULATOR)?;
        let factory = self.linq_number(plan, SEED_FACTORY)? != 0;
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([Value::Null, Value::Null, Value::Null]);
        let mut buckets: HashMap<i32, Vec<usize>> = HashMap::default();
        let result = (|| {
            while self.linq_next(&en)? {
                self.linq_work()?;
                let value = self.linq_current(&en, input)?;
                self.transient_roots[mark] = value.clone();
                let key = self.linq_delegate(selector.clone(), std::slice::from_ref(&value))?;
                self.transient_roots[mark + 1] = key.clone();
                if matches!(key, Value::Null)
                    || self.nullable_inner(&key_type)?.is_some() && !self.nullable_parts(&key)?.0
                {
                    return Err(managed("System.ArgumentNullException", "key").into());
                }
                let hash = self.linq_hash(&key_type, &key, &comparer)?;
                let mut at = None;
                if let Some(indices) = buckets.get(&hash) {
                    for index in indices {
                        let (existing, _) =
                            self.ordered_pair_parts(&self.linq_at(&data, *index)?, &pair_type)?;
                        if self.linq_equal(&key_type, &existing, &key, &comparer)? {
                            at = Some(*index);
                            break;
                        }
                    }
                }
                let (stored_key, acc) = if let Some(index) = at {
                    self.ordered_pair_parts(&self.linq_at(&data, index)?, &pair_type)?
                } else {
                    let acc = if factory {
                        self.linq_delegate(seed.clone(), std::slice::from_ref(&key))?
                    } else {
                        seed.clone()
                    };
                    (key, acc)
                };
                self.transient_roots[mark + 2] = acc.clone();
                let acc = if op == COUNT_BY {
                    Value::I32(acc.as_i32()?.checked_add(1).ok_or_else(overflow)?)
                } else {
                    self.linq_delegate(function.clone(), &[acc, value])?
                };
                let pair = self.ordered_pair(&pair_type, stored_key, acc);
                if let Some(index) = at {
                    self.linq_set(&data, index, pair)?;
                } else {
                    let index = self.linq_len(&data)?;
                    self.linq_push(&data, pair)?;
                    buckets.entry(hash).or_default().push(index);
                }
            }
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        // The source remains in the iterator's using scope while grouped
        // results are yielded. Disposing the query releases it exactly once.
        result
    }
}
