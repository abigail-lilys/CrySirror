use super::*;

fn slot(owner: &str, name: &str) -> bool {
    match owner {
        "System.Collections.IEnumerable" | "System.Collections.Generic.IEnumerable`1" => {
            name == "GetEnumerator"
        }
        "System.Collections.ICollection" => matches!(
            name,
            "get_Count" | "get_IsSynchronized" | "get_SyncRoot" | "CopyTo" | "GetEnumerator"
        ),
        "System.Collections.Generic.IReadOnlyCollection`1" => {
            matches!(name, "get_Count" | "GetEnumerator")
        }
        "System.Collections.Generic.ICollection`1" => matches!(
            name,
            "get_Count"
                | "get_IsReadOnly"
                | "Add"
                | "Clear"
                | "Contains"
                | "Remove"
                | "CopyTo"
                | "GetEnumerator"
        ),
        "System.Collections.Generic.IList`1" => matches!(
            name,
            "get_Item" | "set_Item" | "IndexOf" | "Insert" | "RemoveAt"
        ),
        "System.Collections.Generic.ISet`1" => matches!(
            name,
            "get_Count"
                | "get_IsReadOnly"
                | "Add"
                | "Clear"
                | "Contains"
                | "Remove"
                | "CopyTo"
                | "GetEnumerator"
                | "UnionWith"
                | "ExceptWith"
                | "IntersectWith"
                | "SymmetricExceptWith"
                | "SetEquals"
                | "Overlaps"
                | "IsSubsetOf"
                | "IsProperSubsetOf"
                | "IsSupersetOf"
                | "IsProperSupersetOf"
        ),
        "System.Collections.Generic.IReadOnlySet`1" => matches!(
            name,
            "get_Count"
                | "Contains"
                | "GetEnumerator"
                | "SetEquals"
                | "Overlaps"
                | "IsSubsetOf"
                | "IsProperSubsetOf"
                | "IsSupersetOf"
                | "IsProperSupersetOf"
        ),
        "System.Collections.Generic.IDictionary`2" => matches!(
            name,
            "get_Count"
                | "get_IsReadOnly"
                | "Add"
                | "Clear"
                | "ContainsKey"
                | "TryGetValue"
                | "Remove"
                | "get_Item"
                | "set_Item"
                | "get_Keys"
                | "get_Values"
                | "GetEnumerator"
        ),
        "System.Collections.Generic.IReadOnlyDictionary`2" => matches!(
            name,
            "get_Count"
                | "ContainsKey"
                | "TryGetValue"
                | "get_Item"
                | "get_Keys"
                | "get_Values"
                | "GetEnumerator"
        ),
        "System.Collections.IDictionary" => matches!(
            name,
            "get_Count"
                | "get_IsReadOnly"
                | "get_IsFixedSize"
                | "get_IsSynchronized"
                | "get_SyncRoot"
                | "Add"
                | "Clear"
                | "Contains"
                | "Remove"
                | "get_Item"
                | "set_Item"
                | "get_Keys"
                | "get_Values"
                | "CopyTo"
                | "GetEnumerator"
        ),
        _ => false,
    }
}
impl Runtime {
    pub(super) fn ordered_api_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        which: Kind,
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        let own = e.owner == *ty;
        if !own && !slot(&owner, &e.name) {
            return Err(unsupported(e));
        }
        let view = matches!(which, Kind::Keys | Kind::Values);
        let dict = which == Kind::Dictionary;
        let ngdict = owner == "System.Collections.IDictionary";
        let ngcollection = owner == "System.Collections.ICollection" || ngdict;
        let pair_collection = dict && owner == "System.Collections.Generic.ICollection`1";
        let list = self.base_type_name(ty)?.starts_with(LIST);
        if list && let Some(result) = self.sorted_list_call(e, args, ty, which)? {
            return Ok(result);
        }
        let key = ty.generic_args[0].clone();
        let value = ty
            .generic_args
            .get(1)
            .cloned()
            .unwrap_or_else(|| key.clone());
        let element = self.ordered_element(ty, which);
        let void = TypeHandle::builtin(1);
        let boolean_type = TypeHandle::builtin(2);
        let int = TypeHandle::builtin(8);
        let object_type = TypeHandle::builtin(28);
        let array = self.compound_type(element.clone(), CompoundTypeKind::Vector)?;
        let byref = self.compound_type(
            if dict { value.clone() } else { element.clone() },
            CompoundTypeKind::ByRef,
        )?;
        let comparer = self.ordered_generic(
            "System.Collections.Generic.IComparer`1",
            std::slice::from_ref(&key),
        );
        let enumerable = self.ordered_generic(
            "System.Collections.Generic.IEnumerable`1",
            std::slice::from_ref(&element),
        );
        let dictionary =
            self.ordered_generic("System.Collections.Generic.IDictionary`2", &ty.generic_args);
        let scalar = if ngdict {
            object_type.clone()
        } else if pair_collection {
            element.clone()
        } else if dict {
            key.clone()
        } else {
            element.clone()
        };
        let valid = match e.name.as_str() {
            ".ctor" if own && view => {
                let source = self.ordered_generic(if list { LIST } else { DICT }, &ty.generic_args);
                self.ordered_signature(e, args, &[source], &void)
            }
            ".ctor" if own => {
                self.ordered_signature(e, args, &[], &void)
                    || self.ordered_signature(e, args, std::slice::from_ref(&comparer), &void)
                    || self.ordered_signature(
                        e,
                        args,
                        &[if dict {
                            dictionary.clone()
                        } else {
                            enumerable.clone()
                        }],
                        &void,
                    )
                    || self.ordered_signature(
                        e,
                        args,
                        &[
                            if dict {
                                dictionary.clone()
                            } else {
                                enumerable.clone()
                            },
                            comparer.clone(),
                        ],
                        &void,
                    )
            }
            "get_Count" => self.ordered_signature(e, args, &[], &int),
            "get_Comparer" if own && !view => self.ordered_signature(e, args, &[], &comparer),
            "get_Min" | "get_Max" if own && which == Kind::Set => {
                self.ordered_signature(e, args, &[], &element)
            }
            "get_IsReadOnly" if !own => self.ordered_signature(e, args, &[], &boolean_type),
            "get_IsFixedSize" if ngdict => self.ordered_signature(e, args, &[], &boolean_type),
            "get_IsSynchronized" if ngcollection => {
                self.ordered_signature(e, args, &[], &boolean_type)
            }
            "get_SyncRoot" if ngcollection => self.ordered_signature(e, args, &[], &object_type),
            "Add" if dict && !pair_collection => self.ordered_signature(
                e,
                args,
                &[
                    scalar.clone(),
                    if ngdict {
                        object_type.clone()
                    } else {
                        value.clone()
                    },
                ],
                &void,
            ),
            "Add" if !view || !own => self.ordered_signature(
                e,
                args,
                std::slice::from_ref(&scalar),
                if which == Kind::Set && owner != "System.Collections.Generic.ICollection`1" {
                    &boolean_type
                } else {
                    &void
                },
            ),
            "Remove" if !view || !own => self.ordered_signature(
                e,
                args,
                std::slice::from_ref(&scalar),
                if ngdict { &void } else { &boolean_type },
            ),
            "Contains"
                if (!dict || pair_collection || ngdict) && !(which == Kind::Values && own) =>
            {
                self.ordered_signature(e, args, std::slice::from_ref(&scalar), &boolean_type)
            }
            "ContainsKey" if dict => {
                self.ordered_signature(e, args, std::slice::from_ref(&key), &boolean_type)
            }
            "ContainsValue" if own && dict => {
                self.ordered_signature(e, args, std::slice::from_ref(&value), &boolean_type)
            }
            "TryGetValue" if !view && !ngdict => {
                self.ordered_signature(e, args, &[key.clone(), byref], &boolean_type)
            }
            "Clear" if !view || !own => self.ordered_signature(e, args, &[], &void),
            "get_Item" if dict => self.ordered_signature(
                e,
                args,
                std::slice::from_ref(&scalar),
                if ngdict { &object_type } else { &value },
            ),
            "set_Item" if dict => self.ordered_signature(
                e,
                args,
                &[
                    scalar.clone(),
                    if ngdict {
                        object_type.clone()
                    } else {
                        value.clone()
                    },
                ],
                &void,
            ),
            "get_Keys" | "get_Values" if dict => {
                let result = if own && list {
                    let item = if e.name == "get_Keys" { &key } else { &value };
                    self.ordered_generic("System.Collections.Generic.IList`1", std::slice::from_ref(item))
                } else if own {
                    self.ordered_generic(
                        &(String::from(DICT)
                            + if e.name == "get_Keys" {
                                "+KeyCollection"
                            } else {
                                "+ValueCollection"
                            }),
                        &ty.generic_args,
                    )
                } else if ngdict {
                    self.builtin_type("System.Collections.ICollection")
                } else {
                    let item = if e.name == "get_Keys" {
                        key.clone()
                    } else {
                        value.clone()
                    };
                    self.ordered_generic(
                        if owner == "System.Collections.Generic.IReadOnlyDictionary`2" {
                            "System.Collections.Generic.IEnumerable`1"
                        } else {
                            "System.Collections.Generic.ICollection`1"
                        },
                        &[item],
                    )
                };
                self.ordered_signature(e, args, &[], &result)
            }
            "CopyTo" if ngcollection => {
                let target = self.builtin_type("System.Array");
                self.ordered_signature(e, args, &[target, int.clone()], &void)
            }
            "CopyTo" => {
                self.ordered_signature(e, args, &[array.clone(), int.clone()], &void)
                    || (own
                        && which == Kind::Set
                        && (self.ordered_signature(e, args, std::slice::from_ref(&array), &void)
                            || self.ordered_signature(
                                e,
                                args,
                                &[array, int.clone(), int.clone()],
                                &void,
                            )))
            }
            "GetEnumerator" => self.ordered_enum_signature(e, args, ty, &element),
            "UnionWith" | "ExceptWith" | "IntersectWith" | "SymmetricExceptWith"
                if which == Kind::Set =>
            {
                self.ordered_signature(e, args, std::slice::from_ref(&enumerable), &void)
            }
            "SetEquals" | "Overlaps" | "IsSubsetOf" | "IsProperSubsetOf" | "IsSupersetOf"
            | "IsProperSupersetOf"
                if which == Kind::Set =>
            {
                self.ordered_signature(e, args, std::slice::from_ref(&enumerable), &boolean_type)
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let receiver = args[0].as_object()?;
        if e.name == ".ctor" {
            if view {
                if matches!(args[1], Value::Null) {
                    return Err(null("dictionary").into());
                }
                self.ordered_put(receiver, OWNER, args[1].clone())?;
                return Ok(None);
            }
            let source = if args.len() > 1
                && self.resolve_sig(
                    e.assembly,
                    &e.signature.params[0],
                    &e.owner.generic_args,
                    &[],
                )? != comparer
            {
                Some(args[1].clone())
            } else {
                None
            };
            if source.as_ref().is_some_and(|v| matches!(v, Value::Null)) {
                return Err(null(if dict { "dictionary" } else { "collection" }).into());
            }
            let comparison = if args.len() == 3 {
                args[2].clone()
            } else if args.len() == 2 && source.is_none() {
                args[1].clone()
            } else {
                Value::Null
            };
            self.ordered_initialize(receiver, comparison)?;
            if let Some(source) = source {
                self.ordered_construct_source(receiver, ty, which, source)?;
            }
            return Ok(None);
        }
        let collection = if view {
            self.ordered_get(receiver, OWNER)?.as_object()?
        } else {
            receiver
        };
        if view && matches!(e.name.as_str(), "Add" | "Remove" | "Clear") {
            return Err(managed(
                "System.NotSupportedException",
                "dictionary views are read-only",
            )
            .into());
        }
        match e.name.as_str() {
            "get_Count" => Ok(Some(self.ordered_get(collection, COUNT)?)),
            "get_Comparer" => self.ordered_comparer(collection, &key).map(Some),
            "get_Min" | "get_Max" => {
                let node =
                    self.ordered_edge(self.ordered_link(collection, ROOT)?, e.name == "get_Max")?;
                Ok(Some(if let Some(node) = node {
                    self.ordered_get(node, KEY)?
                } else {
                    self.default_value(&element)?
                }))
            }
            "get_IsReadOnly" => Ok(boolean(view)),
            "get_IsSynchronized" | "get_IsFixedSize" => Ok(boolean(false)),
            "get_SyncRoot" => {
                if which == Kind::Set {
                    return Ok(Some(Value::Object(collection)));
                }
                let existing = self.ordered_get(collection, SYNCROOT)?;
                if !matches!(existing, Value::Null) {
                    return Ok(Some(existing));
                }
                let sync = self.ordered_instance(TypeHandle::builtin(28), vec![])?;
                self.ordered_put(collection, SYNCROOT, Value::Object(sync))?;
                Ok(Some(Value::Object(sync)))
            }
            "Clear" => {
                self.ordered_clear(collection)?;
                Ok(None)
            }
            "get_Keys" | "get_Values" => {
                let token = if e.name == "get_Keys" { KEYS } else { VALUES };
                let existing = self.ordered_get(collection, token)?;
                if !matches!(existing, Value::Null) {
                    return Ok(Some(existing));
                }
                let ty = self.ordered_generic(
                    &(if list {
                        String::from(LIST) + if token == KEYS { "+KeyList" } else { "+ValueList" }
                    } else {
                        String::from(DICT)
                        + if token == KEYS {
                            "+KeyCollection"
                        } else {
                            "+ValueCollection"
                        }
                    }),
                    &ty.generic_args,
                );
                let object = self.ordered_instance(ty, vec![(OWNER, Value::Object(collection))])?;
                self.ordered_put(collection, token, Value::Object(object))?;
                Ok(Some(Value::Object(object)))
            }
            "CopyTo" => {
                let index = if args.len() > 2 { args[2].as_i32()? } else { 0 };
                let limit = if args.len() > 3 {
                    Some(args[3].as_i32()?)
                } else {
                    None
                };
                self.ordered_copy(collection, ty, which, &args[1], index, limit, ngcollection)?;
                Ok(None)
            }
            "GetEnumerator" => self.ordered_new_enum(e, collection, ty).map(Some),
            "ContainsValue" => self
                .ordered_contains_value(collection, ty, &args[1])
                .map(boolean),
            "Contains" if which == Kind::Values => self
                .ordered_contains_value(collection, ty, &args[1])
                .map(boolean),
            "UnionWith"
            | "ExceptWith"
            | "IntersectWith"
            | "SymmetricExceptWith"
            | "SetEquals"
            | "Overlaps"
            | "IsSubsetOf"
            | "IsProperSubsetOf"
            | "IsSupersetOf"
            | "IsProperSupersetOf" => {
                self.ordered_set_operation(collection, ty, &e.name, args[1].clone())
            }
            _ => {
                let mut item = args[1].clone();
                let mut input_value = args.get(2).cloned().unwrap_or(Value::Null);
                if pair_collection {
                    (item, input_value) = self.ordered_pair_parts(&item, &element)?;
                }
                if (dict || which == Kind::Keys) && matches!(item, Value::Null) {
                    return Err(null("key").into());
                }
                if ngdict {
                    if !self.assignable(&item, &key)? {
                        return match e.name.as_str() {
                            "get_Item" => Ok(Some(Value::Null)),
                            "Contains" => Ok(boolean(false)),
                            "Remove" => Ok(None),
                            _ => Err(argument("incorrect dictionary key type").into()),
                        };
                    }
                    item = self.unbox_for_type(item, &key)?;
                    if matches!(e.name.as_str(), "Add" | "set_Item") {
                        if matches!(input_value, Value::Null)
                            && self.is_value_type(&value)?
                            && self.nullable_inner(&value)?.is_none()
                        {
                            return Err(null("value").into());
                        }
                        input_value = self
                            .unbox_for_type(input_value, &value)
                            .map_err(|_| argument("incorrect dictionary value type"))?;
                    }
                }
                if e.name == "Add" {
                    let added = self.ordered_add(
                        collection,
                        ty,
                        item.clone(),
                        if dict { input_value.clone() } else { Value::Null },
                    )?;
                    if dict && !added {
                        return Err(self.immutable_sorted_pair_error(ty, item, input_value));
                    }
                    return if which == Kind::Set
                        && owner != "System.Collections.Generic.ICollection`1"
                    {
                        Ok(boolean(added))
                    } else {
                        Ok(None)
                    };
                }
                if e.name == "Remove" && !pair_collection {
                    let removed = self.ordered_remove(collection, ty, &item)?;
                    return if ngdict {
                        Ok(None)
                    } else {
                        Ok(boolean(removed))
                    };
                }
                let found = self.ordered_find(collection, &key, &item)?.0;
                match e.name.as_str() {
                    "Contains" | "ContainsKey" => {
                        let matches = if pair_collection {
                            if let Some(node) = found {
                                let stored = self.ordered_get(node, VALUE)?;
                                self.linq_equal(&value, &stored, &input_value, &Value::Null)?
                            } else {
                                false
                            }
                        } else {
                            found.is_some()
                        };
                        Ok(boolean(matches))
                    }
                    "Remove" => {
                        let matches = if let Some(node) = found {
                            let stored = self.ordered_get(node, VALUE)?;
                            self.linq_equal(&value, &stored, &input_value, &Value::Null)?
                        } else {
                            false
                        };
                        if matches {
                            self.ordered_remove(collection, ty, &item)?;
                        }
                        Ok(boolean(matches))
                    }
                    "get_Item" => {
                        if let Some(node) = found {
                            let result = self.ordered_get(node, VALUE)?;
                            Ok(Some(if ngdict {
                                self.box_for_type(result, &value)?
                            } else {
                                result
                            }))
                        } else if ngdict {
                            Ok(Some(Value::Null))
                        } else {
                            Err(managed(
                                "System.Collections.Generic.KeyNotFoundException",
                                "key was not present",
                            )
                            .into())
                        }
                    }
                    "set_Item" => {
                        if let Some(node) = found {
                            self.ordered_bump(collection)?;
                            self.ordered_put(node, VALUE, input_value)?;
                        } else {
                            self.ordered_add(collection, ty, item, input_value)?;
                        }
                        Ok(None)
                    }
                    "TryGetValue" => {
                        let result = if let Some(node) = found {
                            self.ordered_get(node, if dict { VALUE } else { KEY })?
                        } else {
                            self.default_value(if dict { &value } else { &key })?
                        };
                        let Value::ByRef(output) = &args[2] else {
                            return Err(invalid("TryGetValue needs byref").into());
                        };
                        self.write_byref(output, result)?;
                        Ok(boolean(found.is_some()))
                    }
                    _ => Err(unsupported(e)),
                }
            }
        }
    }
    pub(super) fn ordered_construct_source(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        which: Kind,
        source: Value,
    ) -> VmResult<()> {
        let element = self.ordered_element(ty, which);
        if let Value::Object(source_object) = source {
            if self.value_type(&source)? == *ty
                && self.ordered_comparer(source_object, &ty.generic_args[0])?
                    == self.ordered_comparer(object, &ty.generic_args[0])?
            {
                return self.ordered_clone_tree(source_object, object);
            }
        }
        if which == Kind::Dictionary {
            if let Value::Object(source_object) = source {
                if let Some(entries) = self.ordered_dictionary_source_entries(source_object)? {
                    let mark = self.transient_roots.len();
                    self.transient_roots.extend(entries.iter().cloned());
                    let result = (|| {
                        for pair in entries.chunks_exact(2) {
                            if !self.ordered_add(object, ty, pair[0].clone(), pair[1].clone())? {
                                return Err(self.immutable_sorted_pair_error(ty, pair[0].clone(), pair[1].clone()));
                            }
                        }
                        Ok(())
                    })();
                    self.transient_roots.truncate(mark);
                    return result;
                }
            }
            return self.ordered_source(source, &element, |vm, pair| {
                let (key, value) = vm.ordered_pair_parts(&pair, &element)?;
                if matches!(key, Value::Null) {
                    return Err(null("key").into());
                }
                if !vm.ordered_add(object, ty, key.clone(), value.clone())? {
                    return Err(vm.immutable_sorted_pair_error(ty, key, value));
                }
                Ok(true)
            });
        }
        // Source acquisition/disposal precedes constructor comparison work.
        let values = self.ordered_materialize(source, &element)?;
        let _root = self.heap.root(values.as_object()?)?;
        let values = match self.heap.get(values.as_object()?)? {
            ObjectData::Array { elements, .. } => elements.to_vec(),
            _ => unreachable!(),
        };
        let result = self.with_exception_boundary(|vm| {
            for value in values {
                vm.ordered_add(object, ty, value, Value::Null)?;
            }
            Ok(())
        });
        if let Err(error) = result {
            return match self.normalize_trap(error) {
                Trap::Exception(inner) => {
                    let ty = self.builtin_type("System.InvalidOperationException");
                    let object = self.heap.allocate(ObjectData::Exception {
                        ty,
                        message: "Failed to compare two elements in the array.".into(),
                        inner: Some(inner),
                        stack_trace: vec![],
                    })?;
                    Err(Trap::Exception(object))
                }
                error => Err(error),
            };
        }
        self.ordered_put(object, VERSION, Value::I32(0))?;
        Ok(())
    }
    fn ordered_contains_value(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        target: &Value,
    ) -> VmResult<bool> {
        let values = self.ordered_snapshot(object, ty, Kind::Values)?;
        let mark = self.transient_roots.len();
        self.transient_roots.extend(values.iter().cloned());
        let result = (|| {
            for value in values {
                self.ordered_work()?;
                if self.linq_equal(&ty.generic_args[1], &value, target, &Value::Null)? {
                    return Ok(true);
                }
            }
            Ok(false)
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn ordered_copy(
        &mut self,
        object: ObjectRef,
        ty: &TypeHandle,
        which: Kind,
        destination: &Value,
        index: i32,
        limit: Option<i32>,
        nongeneric: bool,
    ) -> VmResult<()> {
        if matches!(destination, Value::Null) {
            return Err(null("array").into());
        }
        let array = destination.as_object()?;
        let (target, lengths, bounds) = match self.heap.get(array)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                ..
            } => (element_type.clone(), lengths.clone(), lower_bounds.clone()),
            _ => return Err(argument("destination is not an array").into()),
        };
        if lengths.len() != 1 || bounds != [0] {
            return Err(argument("array rank or lower bound").into());
        }
        if index < 0 {
            return Err(managed("System.ArgumentOutOfRangeException", "index").into());
        }
        let number = limit.unwrap_or(self.ordered_number(object, COUNT)?);
        if number < 0 {
            return Err(managed("System.ArgumentOutOfRangeException", "count").into());
        }
        if index as usize > lengths[0] || number as usize > lengths[0] - index as usize {
            return Err(argument("destination too short").into());
        }
        let element = self.ordered_element(ty, which);
        if nongeneric && self.is_value_type(&target)? && target != element {
            return Err(argument("invalid destination array type").into());
        }
        let values = self.ordered_snapshot(object, ty, which)?;
        let mark = self.transient_roots.len();
        self.transient_roots.extend(values.iter().cloned());
        let result = (|| {
            for (offset, mut item) in values.into_iter().take(number as usize).enumerate() {
                if nongeneric && !self.is_value_type(&target)? {
                    item = self.box_for_type(item, &element)?;
                }
                if !self.value_fits(&item, &target)? {
                    return Err(argument("invalid destination array type").into());
                }
                let ObjectData::Array { elements, .. } = self.heap.get_mut(array)? else {
                    unreachable!()
                };
                elements.set(index as usize + offset, item)?;
            }
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        result
    }
}
