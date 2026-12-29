//! `SortedList<K, V>` over the shared tree: capacity, positions and the
//! read-only `IList<T>` views. Everything else is the dictionary's.
use super::*;

fn range() -> Trap {
    managed("System.ArgumentOutOfRangeException", "index").into()
}

impl Runtime {
    /// The node at `index` in key order, walking from the nearer end.
    fn sorted_list_at(&self, object: ObjectRef, index: i32) -> VmResult<ObjectRef> {
        let count = self.ordered_number(object, COUNT)?;
        if index < 0 || index >= count {
            return Err(range());
        }
        let reverse = index > count / 2;
        let mut node = self.ordered_edge(self.ordered_link(object, ROOT)?, reverse)?;
        for _ in 0..if reverse { count - 1 - index } else { index } {
            node = node.map(|n| self.ordered_successor(n, reverse)).transpose()?.flatten();
        }
        node.ok_or_else(|| invalid("sorted list is shorter than its count").into())
    }

    /// The position of `item`, or -1.
    fn sorted_list_index(&mut self, object: ObjectRef, ty: &TypeHandle, which: Kind, item: &Value) -> VmResult<i32> {
        if which == Kind::Values {
            let values = self.ordered_snapshot(object, ty, Kind::Values)?;
            let mark = self.transient_roots.len();
            self.transient_roots.extend(values.iter().cloned());
            let mut found = Ok(-1);
            for (i, value) in values.iter().enumerate() {
                match self.linq_equal(&ty.generic_args[1], value, item, &Value::Null) {
                    Ok(false) => continue,
                    Ok(true) => found = Ok(i as i32),
                    Err(error) => found = Err(error),
                }
                break;
            }
            self.transient_roots.truncate(mark);
            return found;
        }
        if matches!(item, Value::Null) {
            return Err(null("key").into());
        }
        let Some(mut node) = self.ordered_find(object, &ty.generic_args[0], item)?.0 else { return Ok(-1) };
        let mut index = 0;
        while let Some(before) = self.ordered_successor(node, true)? {
            index += 1;
            node = before;
        }
        Ok(index)
    }

    /// Members only a sorted list has; `None` leaves the call to the
    /// dictionary's implementation.
    pub(super) fn sorted_list_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        which: Kind,
    ) -> VmResult<Option<Option<Value>>> {
        let own = e.owner == *ty;
        let void = TypeHandle::builtin(1);
        let int = TypeHandle::builtin(8);
        let one = std::slice::from_ref(&int);
        let key = ty.generic_args[0].clone();
        let value = ty.generic_args[1].clone();
        if which != Kind::Dictionary {
            // The views, whose own members are the interface's.
            if !own && self.base_type_name(&e.owner)? != "System.Collections.Generic.IList`1" {
                return Ok(None);
            }
            let element = if which == Kind::Keys { key } else { value };
            let valid = match e.name.as_str() {
                "get_Item" => self.ordered_signature(e, args, one, &element),
                "IndexOf" => self.ordered_signature(e, args, std::slice::from_ref(&element), &int),
                "set_Item" | "Insert" => self.ordered_signature(e, args, &[int.clone(), element], &void),
                "RemoveAt" => self.ordered_signature(e, args, one, &void),
                _ => return Ok(None),
            };
            if !valid {
                return Err(unsupported(e));
            }
            let object = self.ordered_get(args[0].as_object()?, OWNER)?.as_object()?;
            return Ok(Some(Some(match e.name.as_str() {
                "get_Item" => {
                    let node = self.sorted_list_at(object, args[1].as_i32()?)?;
                    self.ordered_get(node, if which == Kind::Keys { KEY } else { VALUE })?
                }
                "IndexOf" => Value::I32(self.sorted_list_index(object, ty, which, &args[1])?),
                _ => return Err(managed("System.NotSupportedException", "sorted list views are read-only").into()),
            })));
        }
        if !own {
            return Ok(None);
        }
        let comparer = self.ordered_generic("System.Collections.Generic.IComparer`1", std::slice::from_ref(&key));
        let valid = match e.name.as_str() {
            ".ctor" => {
                if !self.ordered_signature(e, args, one, &void)
                    && !self.ordered_signature(e, args, &[int.clone(), comparer], &void)
                {
                    return Ok(None);
                }
                true
            }
            "get_Capacity" => self.ordered_signature(e, args, &[], &int),
            "set_Capacity" | "RemoveAt" => self.ordered_signature(e, args, one, &void),
            "TrimExcess" => self.ordered_signature(e, args, &[], &void),
            "IndexOfKey" => self.ordered_signature(e, args, std::slice::from_ref(&key), &int),
            "IndexOfValue" => self.ordered_signature(e, args, std::slice::from_ref(&value), &int),
            "GetKeyAtIndex" => self.ordered_signature(e, args, one, &key),
            "GetValueAtIndex" => self.ordered_signature(e, args, one, &value),
            "SetValueAtIndex" => self.ordered_signature(e, args, &[int.clone(), value], &void),
            _ => return Ok(None),
        };
        if !valid {
            return Err(unsupported(e));
        }
        let object = args[0].as_object()?;
        Ok(Some(match e.name.as_str() {
            ".ctor" => {
                if args[1].as_i32()? < 0 {
                    return Err(managed("System.ArgumentOutOfRangeException", "capacity").into());
                }
                self.ordered_initialize(object, args.get(2).cloned().unwrap_or(Value::Null))?;
                None
            }
            // Tree nodes are allocated singly, so the capacity is the count.
            "get_Capacity" => Some(self.ordered_get(object, COUNT)?),
            "set_Capacity" => {
                if args[1].as_i32()? < self.ordered_number(object, COUNT)? {
                    return Err(managed("System.ArgumentOutOfRangeException", "value").into());
                }
                None
            }
            "TrimExcess" => None,
            "IndexOfKey" => Some(Value::I32(self.sorted_list_index(object, ty, Kind::Keys, &args[1])?)),
            "IndexOfValue" => Some(Value::I32(self.sorted_list_index(object, ty, Kind::Values, &args[1])?)),
            "RemoveAt" => {
                let node = self.sorted_list_at(object, args[1].as_i32()?)?;
                let item = self.ordered_get(node, KEY)?;
                self.ordered_remove(object, ty, &item)?;
                None
            }
            "SetValueAtIndex" => {
                let node = self.sorted_list_at(object, args[1].as_i32()?)?;
                self.ordered_bump(object)?;
                self.ordered_put(node, VALUE, args[2].clone())?;
                None
            }
            name => {
                let node = self.sorted_list_at(object, args[1].as_i32()?)?;
                Some(self.ordered_get(node, if name == "GetKeyAtIndex" { KEY } else { VALUE })?)
            }
        }))
    }
}
