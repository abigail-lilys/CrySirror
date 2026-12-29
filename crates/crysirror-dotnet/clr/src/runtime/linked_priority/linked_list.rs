use super::*;
impl Runtime {
    pub(super) fn lp_linked_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        actual: &TypeHandle,
        name: &str,
    ) -> VmResult<Option<Value>> {
        let element = actual.generic_args[0].clone();
        if name == LIST_ENUM {
            return self.lp_list_enum(e, args, actual, &element);
        }
        let node_type = self.lp_type(NODE, std::slice::from_ref(&element));
        let list_type = self.lp_type(LIST, std::slice::from_ref(&element));
        let node = Shape::Type(node_type.clone());
        let value = Shape::Type(element.clone());
        let owner = self.base_type_name(&e.owner)?;
        let object = self.deref(&args[0])?.as_object()?;
        if name == NODE {
            let valid = match e.name.as_str() {
                ".ctor" | "set_Value" => {
                    self.lp_signature(e, args, std::slice::from_ref(&value), &ty(1))
                }
                "get_Value" => self.lp_signature(e, args, &[], &value),
                "get_ValueRef" => self.lp_signature(e, args, &[], &Shape::ByRef(element.clone())),
                "get_Next" | "get_Previous" => self.lp_signature(e, args, &[], &node),
                "get_List" => self.lp_signature(e, args, &[], &Shape::Type(list_type)),
                _ => false,
            };
            if !valid {
                return Err(unsupported(e));
            }
            return match e.name.as_str() {
                ".ctor" => {
                    for key in [OWNER, NEXT, PREVIOUS] {
                        self.lp_put(object, key, Value::Null)?;
                    }
                    self.lp_put(object, ITEM, args[1].clone())?;
                    Ok(None)
                }
                "set_Value" => {
                    self.lp_put(object, ITEM, args[1].clone())?;
                    Ok(None)
                }
                "get_Value" => Ok(Some(self.lp_get(object, ITEM)?)),
                "get_ValueRef" => Ok(Some(Value::ByRef(ManagedByRef::Field {
                    object,
                    field: field(actual, ITEM).into(),
                }))),
                "get_List" => Ok(Some(self.lp_get(object, OWNER)?)),
                "get_Next" | "get_Previous" => {
                    let list = self.lp_get(object, OWNER)?;
                    if matches!(list, Value::Null) {
                        return Ok(Some(Value::Null));
                    }
                    let head = self.lp_get(list.as_object()?, HEAD)?;
                    let link =
                        self.lp_get(object, if e.name == "get_Next" { NEXT } else { PREVIOUS })?;
                    Ok(Some(
                        if (e.name == "get_Next" && link == head)
                            || (e.name == "get_Previous" && head == Value::Object(object))
                        {
                            Value::Null
                        } else {
                            link
                        },
                    ))
                }
                _ => unreachable!(),
            };
        }
        let enum_type = self.lp_type(LIST_ENUM, &actual.generic_args);
        let enumerable = Shape::Type(self.lp_type(
            "System.Collections.Generic.IEnumerable`1",
            &actual.generic_args,
        ));
        let nongeneric = owner == "System.Collections.ICollection";
        let mut supplied_node = false;
        let valid = match e.name.as_str() {
            ".ctor" => {
                self.lp_signature(e, args, &[], &ty(1))
                    || self.lp_signature(e, args, &[enumerable], &ty(1))
            }
            "get_Count" => self.lp_signature(e, args, &[], &ty(8)),
            "get_First" | "get_Last" => self.lp_signature(e, args, &[], &node),
            "get_IsReadOnly" => {
                owner == "System.Collections.Generic.ICollection`1"
                    && self.lp_signature(e, args, &[], &ty(2))
            }
            "get_IsSynchronized" => nongeneric && self.lp_signature(e, args, &[], &ty(2)),
            "get_SyncRoot" => nongeneric && self.lp_signature(e, args, &[], &ty(28)),
            "Add" => {
                owner == "System.Collections.Generic.ICollection`1"
                    && self.lp_signature(e, args, std::slice::from_ref(&value), &ty(1))
            }
            "AddFirst" | "AddLast" => {
                supplied_node = self.lp_signature(e, args, std::slice::from_ref(&node), &ty(1));
                supplied_node || self.lp_signature(e, args, std::slice::from_ref(&value), &node)
            }
            "AddBefore" | "AddAfter" => {
                supplied_node = self.lp_signature(e, args, &[node.clone(), node.clone()], &ty(1));
                supplied_node || self.lp_signature(e, args, &[node.clone(), value.clone()], &node)
            }
            "Remove" => {
                supplied_node = owner == LIST
                    && self.lp_signature(e, args, std::slice::from_ref(&node), &ty(1));
                supplied_node || self.lp_signature(e, args, std::slice::from_ref(&value), &ty(2))
            }
            "RemoveFirst" | "RemoveLast" | "Clear" => self.lp_signature(e, args, &[], &ty(1)),
            "Find" | "FindLast" => self.lp_signature(e, args, std::slice::from_ref(&value), &node),
            "Contains" => self.lp_signature(e, args, std::slice::from_ref(&value), &ty(2)),
            "CopyTo" => {
                let array = if nongeneric {
                    Shape::Type(self.builtin_type("System.Array"))
                } else {
                    Shape::Array(element.clone())
                };
                self.lp_signature(e, args, &[array, ty(8)], &ty(1))
            }
            "GetEnumerator" => self.lp_enum_signature(e, args, &enum_type, &element),
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        match e.name.as_str() {
            ".ctor" => {
                if args.len() == 2 && matches!(args[1], Value::Null) {
                    return Err(null("collection").into());
                }
                self.lp_put(object, HEAD, Value::Null)?;
                self.lp_put(object, COUNT, Value::I32(0))?;
                self.lp_put(object, VERSION, Value::I32(0))?;
                if args.len() == 2 {
                    self.lp_source(args[1].clone(), &element, |vm, item| {
                        let node = vm.lp_new_node(&node_type, item)?;
                        let next = vm.lp_get(object, HEAD)?;
                        vm.lp_insert_node(object, node, next, false)
                    })?;
                }
                Ok(None)
            }
            "get_Count" => Ok(Some(Value::I32(self.lp_number(object, COUNT)?))),
            "get_First" => Ok(Some(self.lp_get(object, HEAD)?)),
            "get_Last" => {
                let head = self.lp_get(object, HEAD)?;
                Ok(Some(if let Value::Object(head) = head {
                    self.lp_get(head, PREVIOUS)?
                } else {
                    Value::Null
                }))
            }
            "get_IsReadOnly" | "get_IsSynchronized" => Ok(Some(Value::I32(0))),
            "get_SyncRoot" => Ok(Some(Value::Object(object))),
            "Add" | "AddFirst" | "AddLast" | "AddBefore" | "AddAfter" => {
                let relative = matches!(e.name.as_str(), "AddBefore" | "AddAfter");
                let next = if relative {
                    let reference = self.lp_existing_node(&args[1], object)?;
                    if e.name == "AddAfter" {
                        self.lp_get(reference, NEXT)?
                    } else {
                        Value::Object(reference)
                    }
                } else {
                    self.lp_get(object, HEAD)?
                };
                let input = &args[if relative { 2 } else { 1 }];
                let node = if supplied_node {
                    self.lp_unowned_node(input)?
                } else {
                    self.lp_new_node(&node_type, input.clone())?
                };
                let new_head = e.name == "AddFirst"
                    || (e.name == "AddBefore" && self.lp_get(object, HEAD)? == next);
                self.lp_insert_node(object, node, next, new_head)?;
                Ok(if supplied_node || e.name == "Add" {
                    None
                } else {
                    Some(Value::Object(node))
                })
            }
            "Remove" => {
                if supplied_node {
                    let node = self.lp_existing_node(&args[1], object)?;
                    self.lp_remove_node(object, node)?;
                    Ok(None)
                } else {
                    let node = self.lp_find_node(object, &element, &args[1], false)?;
                    if let Some(node) = node {
                        self.lp_remove_node(object, node)?;
                    }
                    Ok(Some(Value::I32(i32::from(node.is_some()))))
                }
            }
            "RemoveFirst" | "RemoveLast" => {
                let Value::Object(head) = self.lp_get(object, HEAD)? else {
                    return Err(state("the LinkedList is empty").into());
                };
                let node = if e.name == "RemoveFirst" {
                    head
                } else {
                    self.lp_get(head, PREVIOUS)?.as_object()?
                };
                self.lp_remove_node(object, node)?;
                Ok(None)
            }
            "Clear" => {
                let mut current = self.lp_get(object, HEAD)?;
                let length = self.lp_number(object, COUNT)?;
                for _ in 0..length {
                    let node = current.as_object()?;
                    current = self.lp_get(node, NEXT)?;
                    for key in [OWNER, NEXT, PREVIOUS] {
                        self.lp_put(node, key, Value::Null)?;
                    }
                }
                self.lp_put(object, HEAD, Value::Null)?;
                self.lp_put(object, COUNT, Value::I32(0))?;
                self.lp_bump(object)?;
                Ok(None)
            }
            "Find" | "FindLast" | "Contains" => {
                let found = self.lp_find_node(object, &element, &args[1], e.name == "FindLast")?;
                Ok(Some(if e.name == "Contains" {
                    Value::I32(i32::from(found.is_some()))
                } else {
                    found.map(Value::Object).unwrap_or(Value::Null)
                }))
            }
            "CopyTo" => {
                let mut values = Vec::new();
                let mut current = self.lp_get(object, HEAD)?;
                for _ in 0..self.lp_number(object, COUNT)? {
                    let node = current.as_object()?;
                    values.push(self.lp_get(node, ITEM)?);
                    current = self.lp_get(node, NEXT)?;
                }
                self.lp_copy(values, &element, &args[1], args[2].as_i32()?, nongeneric)?;
                Ok(None)
            }
            "GetEnumerator" => {
                let empty_interface = owner != LIST && self.lp_number(object, COUNT)? == 0;
                let current = self.default_value(&element)?;
                let record = StructValue {
                    ty: enum_type.clone(),
                    fields: crate::value::FieldMap::from_iter([
                        (
                            field(&enum_type, OWNER),
                            if empty_interface {
                                Value::Null
                            } else {
                                Value::Object(object)
                            },
                        ),
                        (field(&enum_type, NEXT), self.lp_get(object, HEAD)?),
                        (
                            field(&enum_type, VERSION),
                            Value::I32(self.lp_number(object, VERSION)?),
                        ),
                        (field(&enum_type, INDEX), Value::I32(0)),
                        (field(&enum_type, CURRENT), current),
                        (
                            field(&enum_type, EMPTY_ENUM),
                            Value::I32(i32::from(empty_interface)),
                        ),
                    ]),
                };
                self.lp_enum_result(e, record).map(Some).map_err(Trap::from)
            }
            _ => Err(unsupported(e)),
        }
    }

    fn lp_new_node(&mut self, ty: &TypeHandle, value: Value) -> Result<ObjectRef> {
        let node = self.new_object(ty)?;
        for token in [OWNER, NEXT, PREVIOUS] {
            self.lp_put(node, token, Value::Null)?;
        }
        self.lp_put(node, ITEM, value)?;
        Ok(node)
    }
    fn lp_unowned_node(&self, value: &Value) -> Result<ObjectRef> {
        if matches!(value, Value::Null) {
            return Err(null("node"));
        }
        let node = value.as_object()?;
        if !matches!(self.lp_get(node, OWNER)?, Value::Null) {
            return Err(state("node already belongs to a LinkedList"));
        }
        Ok(node)
    }
    fn lp_existing_node(&self, value: &Value, list: ObjectRef) -> Result<ObjectRef> {
        if matches!(value, Value::Null) {
            return Err(null("node"));
        }
        let node = value.as_object()?;
        if self.lp_get(node, OWNER)? != Value::Object(list) {
            return Err(state("node does not belong to this LinkedList"));
        }
        Ok(node)
    }
    fn lp_insert_node(
        &mut self,
        list: ObjectRef,
        node: ObjectRef,
        next: Value,
        new_head: bool,
    ) -> VmResult<()> {
        let length = self.lp_number(list, COUNT)?;
        let next_length = length
            .checked_add(1)
            .ok_or_else(|| managed("System.OutOfMemoryException", "LinkedList count"))?;
        if let Value::Object(next) = next {
            let previous = self.lp_get(next, PREVIOUS)?.as_object()?;
            self.lp_put(node, NEXT, Value::Object(next))?;
            self.lp_put(node, PREVIOUS, Value::Object(previous))?;
            self.lp_put(previous, NEXT, Value::Object(node))?;
            self.lp_put(next, PREVIOUS, Value::Object(node))?;
            if new_head {
                self.lp_put(list, HEAD, Value::Object(node))?;
            }
        } else {
            self.lp_put(node, NEXT, Value::Object(node))?;
            self.lp_put(node, PREVIOUS, Value::Object(node))?;
            self.lp_put(list, HEAD, Value::Object(node))?;
        }
        self.lp_put(node, OWNER, Value::Object(list))?;
        self.lp_put(list, COUNT, Value::I32(next_length))?;
        self.lp_bump(list)?;
        Ok(())
    }
    fn lp_remove_node(&mut self, list: ObjectRef, node: ObjectRef) -> Result<()> {
        let next = self.lp_get(node, NEXT)?.as_object()?;
        let previous = self.lp_get(node, PREVIOUS)?.as_object()?;
        if next == node {
            self.lp_put(list, HEAD, Value::Null)?;
        } else {
            self.lp_put(previous, NEXT, Value::Object(next))?;
            self.lp_put(next, PREVIOUS, Value::Object(previous))?;
            if self.lp_get(list, HEAD)? == Value::Object(node) {
                self.lp_put(list, HEAD, Value::Object(next))?;
            }
        }
        for token in [OWNER, NEXT, PREVIOUS] {
            self.lp_put(node, token, Value::Null)?;
        }
        let count = self.lp_number(list, COUNT)?;
        self.lp_put(list, COUNT, Value::I32(count - 1))?;
        self.lp_bump(list)
    }
    fn lp_find_node(
        &mut self,
        list: ObjectRef,
        element: &TypeHandle,
        value: &Value,
        backward: bool,
    ) -> VmResult<Option<ObjectRef>> {
        let mut current = self.lp_get(list, HEAD)?;
        if backward {
            if let Value::Object(head) = current {
                current = self.lp_get(head, PREVIOUS)?;
            }
        }
        for _ in 0..self.lp_number(list, COUNT)? {
            let node = current.as_object()?;
            let _node = self.heap.root(node)?;
            self.lp_tick()?;
            let item = self.lp_get(node, ITEM)?;
            if self.linq_equal(element, &item, value, &Value::Null)? {
                return Ok(Some(node));
            }
            current = self.lp_get(node, if backward { PREVIOUS } else { NEXT })?;
            if matches!(current, Value::Null) {
                break;
            }
        }
        Ok(None)
    }
    fn lp_list_enum(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        actual: &TypeHandle,
        element: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        let nongeneric = owner == "System.Collections.IEnumerator";
        let result_element = if owner == "System.Collections.Generic.IEnumerator`1" {
            e.owner.generic_args.first().unwrap_or(element)
        } else {
            element
        };
        let valid = match e.name.as_str() {
            "MoveNext" => self.lp_signature(e, args, &[], &ty(2)),
            "Reset" | "Dispose" => self.lp_signature(e, args, &[], &ty(1)),
            "get_Current" => self.lp_signature(
                e,
                args,
                &[],
                &if nongeneric {
                    ty(28)
                } else {
                    Shape::Type(result_element.clone())
                },
            ),
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let mut record = self.lp_record(&args[0])?;
        let read = |token| {
            record
                .fields
                .get(&field(actual, token))
                .cloned()
                .unwrap_or(Value::Null)
        };
        let empty = read(EMPTY_ENUM) == Value::I32(1);
        let list = read(OWNER);
        let position = match read(INDEX) {
            Value::Null => 0,
            value => value.as_i32()?,
        };
        let current = record
            .fields
            .get(&field(actual, CURRENT))
            .cloned()
            .unwrap_or(self.default_value(element)?);
        if e.name == "get_Current" {
            if empty
                || (nongeneric
                    && (position == 0
                        || (!matches!(list, Value::Null)
                            && position
                                == self.lp_number(list.as_object()?, COUNT)?.saturating_add(1))))
            {
                return Err(state("enumeration has not started or has finished").into());
            }
            return Ok(Some(if nongeneric {
                self.box_for_type(current, element)?
            } else {
                current
            }));
        }
        if e.name == "Dispose" {
            return Ok(None);
        }
        if empty {
            return Ok(if e.name == "MoveNext" {
                Some(Value::I32(0))
            } else {
                None
            });
        }
        if matches!(list, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "default LinkedList enumerator",
            )
            .into());
        }
        let list = list.as_object()?;
        if read(VERSION) != Value::I32(self.lp_number(list, VERSION)?) {
            return Err(state("LinkedList modified during enumeration").into());
        }
        if e.name == "Reset" {
            record
                .fields
                .insert(field(actual, NEXT), self.lp_get(list, HEAD)?);
            record
                .fields
                .insert(field(actual, CURRENT), self.default_value(element)?);
            record.fields.insert(field(actual, INDEX), Value::I32(0));
            self.lp_write_record(&args[0], record)?;
            return Ok(None);
        }
        let node = read(NEXT);
        let moved = if let Value::Object(node) = node {
            let next = self.lp_get(node, NEXT)?;
            record.fields.insert(
                field(actual, NEXT),
                if next == self.lp_get(list, HEAD)? {
                    Value::Null
                } else {
                    next
                },
            );
            record
                .fields
                .insert(field(actual, CURRENT), self.lp_get(node, ITEM)?);
            record
                .fields
                .insert(field(actual, INDEX), Value::I32(position.wrapping_add(1)));
            true
        } else {
            record.fields.insert(
                field(actual, INDEX),
                Value::I32(self.lp_number(list, COUNT)?.saturating_add(1)),
            );
            false
        };
        self.lp_write_record(&args[0], record)?;
        Ok(Some(Value::I32(i32::from(moved))))
    }
}
