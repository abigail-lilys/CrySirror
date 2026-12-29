use super::*;

impl Runtime {
    fn ordered_left_path(&self, mut node: Option<ObjectRef>) -> Result<Vec<Value>> {
        let mut path = Vec::new();
        if let Some(root) = node {
            path.try_reserve_exact(self.ordered_number(root, HEIGHT)? as usize)
                .map_err(|_| managed("System.OutOfMemoryException", "ordered enumerator stack"))?;
        }
        while let Some(current) = node {
            path.push(Value::Object(current));
            node = self.ordered_link(current, LEFT)?;
        }
        Ok(path)
    }
    pub(super) fn ordered_new_enum(
        &mut self,
        e: &ExternalMethod,
        object: ObjectRef,
        ty: &TypeHandle,
    ) -> VmResult<Value> {
        let enum_ty = self.ordered_generic(
            &(self.base_type_name(ty)? + "+Enumerator"),
            &ty.generic_args,
        );
        let mode = i32::from(self.base_type_name(&e.owner)? == "System.Collections.IDictionary");
        let path = self.ordered_left_path(self.ordered_link(object, ROOT)?)?;
        let stack = self.make_array(TypeHandle::builtin(28), path)?;
        let record = StructValue {
            ty: enum_ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(&enum_ty, OWNER), Value::Object(object)),
                (field(&enum_ty, NODE), Value::Null),
                (field(&enum_ty, POSITION), Value::I32(0)),
                (field(&enum_ty, VERSION), self.ordered_get(object, VERSION)?),
                (field(&enum_ty, MODE), Value::I32(mode)),
                (field(&enum_ty, STACK), Value::Object(stack)),
            ]),
        };
        let value = Value::Struct(Box::new(record));
        // A sorted list hands out its enumerator as an interface.
        if e.owner == *ty && !self.base_type_name(ty)?.starts_with(LIST) {
            Ok(value)
        } else {
            Ok(Value::Object(
                self.heap
                    .allocate(ObjectData::Boxed { ty: enum_ty, value })?,
            ))
        }
    }
    pub(super) fn ordered_enum_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
        which: Kind,
    ) -> VmResult<Option<Value>> {
        let owner = self.base_type_name(&e.owner)?;
        let own = e.owner == *ty;
        let generic = owner == "System.Collections.Generic.IEnumerator`1";
        let nongeneric = owner == "System.Collections.IEnumerator";
        let dictionary =
            owner == "System.Collections.IDictionaryEnumerator" && which == Kind::Dictionary;
        let element = self.ordered_element(ty, which);
        let void = TypeHandle::builtin(1);
        let boolean_type = TypeHandle::builtin(2);
        let object_type = TypeHandle::builtin(28);
        let valid = match e.name.as_str() {
            "MoveNext" if own || generic || nongeneric || dictionary => {
                self.ordered_signature(e, args, &[], &boolean_type)
            }
            "Reset" if generic || nongeneric || dictionary => {
                self.ordered_signature(e, args, &[], &void)
            }
            "Dispose" if own || generic || owner == "System.IDisposable" => {
                self.ordered_signature(e, args, &[], &void)
            }
            "get_Current" if own || generic || nongeneric || dictionary => {
                let expected = if nongeneric || dictionary {
                    object_type.clone()
                } else if generic {
                    e.owner.generic_args[0].clone()
                } else {
                    element.clone()
                };
                self.ordered_signature(e, args, &[], &expected)
            }
            "get_Key" | "get_Value" if dictionary => {
                self.ordered_signature(e, args, &[], &object_type)
            }
            "get_Entry" if dictionary => {
                let entry = self.builtin_type(ENTRY);
                self.ordered_signature(e, args, &[], &entry)
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let mut record = self.ordered_record(&args[0])?;
        let position = record
            .fields
            .get(&field(ty, POSITION))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0);
        let node = record
            .fields
            .get(&field(ty, NODE))
            .cloned()
            .unwrap_or(Value::Null);
        if e.name.starts_with("get_") {
            if (nongeneric || dictionary) && position != 1 {
                return Err(managed(
                    "System.InvalidOperationException",
                    "enumeration has not started or has finished",
                )
                .into());
            }
            let value = if position == 1 {
                self.ordered_project(node.as_object()?, ty, which)?
            } else {
                self.default_value(&element)?
            };
            if dictionary && e.name != "get_Current" {
                let (k, v) = self.ordered_pair_parts(&value, &element)?;
                if e.name == "get_Key" {
                    return self
                        .box_for_type(k, &ty.generic_args[0])
                        .map(Some)
                        .map_err(Into::into);
                }
                if e.name == "get_Value" {
                    return self
                        .box_for_type(v, &ty.generic_args[1])
                        .map(Some)
                        .map_err(Into::into);
                }
                return self.ordered_entry(ty, k, v).map(Some);
            }
            if nongeneric || dictionary {
                let mode = record
                    .fields
                    .get(&field(ty, MODE))
                    .map(Value::as_i32)
                    .transpose()?
                    .unwrap_or(0);
                if which == Kind::Dictionary && mode == 1 {
                    let (k, v) = self.ordered_pair_parts(&value, &element)?;
                    let entry = self.ordered_entry(ty, k, v)?;
                    let entry_ty = self.builtin_type(ENTRY);
                    return self
                        .box_for_type(entry, &entry_ty)
                        .map(Some)
                        .map_err(Into::into);
                }
                return self
                    .box_for_type(value, &element)
                    .map(Some)
                    .map_err(Into::into);
            }
            return Ok(Some(value));
        }
        if e.name == "Dispose" {
            return Ok(None);
        }
        let collection = record
            .fields
            .get(&field(ty, OWNER))
            .cloned()
            .unwrap_or(Value::Null);
        if matches!(collection, Value::Null) {
            return Err(managed(
                "System.NullReferenceException",
                "default ordered enumerator",
            )
            .into());
        }
        let object = collection.as_object()?;
        let version = record
            .fields
            .get(&field(ty, VERSION))
            .map(Value::as_i32)
            .transpose()?
            .unwrap_or(0);
        if self.ordered_number(object, VERSION)? != version {
            return Err(modified().into());
        }
        if e.name == "Reset" {
            let stack = record
                .fields
                .get(&field(ty, STACK))
                .ok_or_else(|| invalid("ordered cursor stack absent"))?
                .as_object()?;
            let path = self.ordered_left_path(self.ordered_link(object, ROOT)?)?;
            let ObjectData::Array {
                elements, lengths, ..
            } = self.heap.get_mut(stack)?
            else {
                return Err(invalid("ordered cursor stack is not an array").into());
            };
            lengths[0] = path.len();
            *elements = path.into();
            record.fields.insert(field(ty, POSITION), Value::I32(0));
            record.fields.insert(field(ty, NODE), Value::Null);
            self.ordered_write_record(&args[0], record)?;
            return Ok(None);
        }
        self.ordered_work()?;
        let stack = record
            .fields
            .get(&field(ty, STACK))
            .ok_or_else(|| invalid("ordered cursor stack absent"))?
            .as_object()?;
        let next = match self.heap.get(stack)? {
            ObjectData::Array { elements, .. } => {
                elements.last().map(|v| v.as_object()).transpose()?
            }
            _ => return Err(invalid("ordered cursor stack is not an array").into()),
        };
        if let Some(next) = next {
            let path = self.ordered_left_path(self.ordered_link(next, RIGHT)?)?;
            let ObjectData::Array {
                elements, lengths, ..
            } = self.heap.get_mut(stack)?
            else {
                unreachable!()
            };
            elements
                .try_reserve(path.len())
                .map_err(|_| managed("System.OutOfMemoryException", "ordered cursor stack"))?;
            elements.pop();
            elements.extend(path)?;
            lengths[0] = elements.len();
        }
        record.fields.insert(
            field(ty, POSITION),
            Value::I32(if next.is_some() { 1 } else { 2 }),
        );
        record.fields.insert(
            field(ty, NODE),
            next.map(Value::Object).unwrap_or(Value::Null),
        );
        self.ordered_write_record(&args[0], record)?;
        Ok(boolean(next.is_some()))
    }
    fn ordered_entry(&mut self, ty: &TypeHandle, key: Value, value: Value) -> VmResult<Value> {
        let key = self.box_for_type(key, &ty.generic_args[0])?;
        let mark = self.transient_roots.len();
        self.transient_roots.push(key.clone());
        let result = (|| {
            let value = self.box_for_type(value, &ty.generic_args[1])?;
            let entry = self.builtin_type(ENTRY);
            Ok(self.ordered_pair(&entry, key, value))
        })();
        self.transient_roots.truncate(mark);
        result
    }
}
