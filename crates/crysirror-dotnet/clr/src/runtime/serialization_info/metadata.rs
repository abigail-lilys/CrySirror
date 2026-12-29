use super::*;

fn scalar(name: &str) -> bool {
    matches!(
        name,
        "System.Boolean"
            | "System.Char"
            | "System.SByte"
            | "System.Byte"
            | "System.Int16"
            | "System.UInt16"
            | "System.Int32"
            | "System.UInt32"
            | "System.Int64"
            | "System.UInt64"
            | "System.Single"
            | "System.Double"
            | "System.Decimal"
            | "System.DateTime"
    )
}

impl Runtime {
    fn ser_set_type(&mut self, object: ObjectRef, ty: &TypeHandle) -> Result<()> {
        let full = self.reflection_full_type_name(ty, 0)?;
        let assembly = self.reflection_type_assembly_name(ty, 0)?;
        let full = match full {
            Some(text) => Value::Object(self.string(&text)?),
            None => Value::Null,
        };
        let assembly = Value::Object(self.string(&assembly)?);
        for (token, value) in [
            (ROOT_TYPE, Value::Token(RuntimeToken::Type(ty.clone().into()))),
            (FULL_NAME, full),
            (ASSEMBLY_NAME, assembly),
            (FULL_EXPLICIT, Value::I32(0)),
            (ASSEMBLY_EXPLICIT, Value::I32(0)),
        ] {
            self.ser_put(object, token, value)?;
        }
        Ok(())
    }
    pub(crate) fn ser_update_type(&mut self, object: ObjectRef, ty: &TypeHandle) -> Result<()> {
        if self.ser_get(object, ROOT_TYPE)? != Value::Token(RuntimeToken::Type(ty.clone().into())) {
            self.ser_set_type(object, ty)?;
        }
        Ok(())
    }
    fn ser_entry(&mut self, name: Value, value: Value, declared: TypeHandle) -> Value {
        let ty = self.builtin_type(ENTRY);
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(&ty, ENTRY_NAME), name),
                (field(&ty, ENTRY_VALUE), value),
                (
                    field(&ty, ENTRY_TYPE),
                    Value::Token(RuntimeToken::Type(declared.into())),
                ),
            ]),
        }))
    }
    pub(crate) fn serialization_info_add(
        &mut self,
        info: ObjectRef,
        name: &str,
        value: Value,
        declared: TypeHandle,
    ) -> VmResult<()> {
        let name = Value::Object(self.string(name)?);
        self.ser_add(info, name, value, declared)
    }
    fn ser_add(
        &mut self,
        info: ObjectRef,
        name: Value,
        value: Value,
        declared: TypeHandle,
    ) -> VmResult<()> {
        if matches!(name, Value::Null) {
            return Err(null("name").into());
        }
        let count = self.ser_get(info, COUNT)?.as_i32()?;
        let index = self.ser_get(info, INDEX)?.as_object()?;
        let index_type = self.object_type_data(self.heap.get(index)?);
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([Value::Object(info), name.clone(), value.clone()]);
        let result = (|| {
            if !self.serialization_index_add(index, &index_type, name.clone(), count)? {
                return Err(serialization(
                    "Cannot add the same member twice to a SerializationInfo object.",
                )
                .into());
            }
            let mut entries = self.ser_get(info, ENTRIES)?;
            let capacity = self.ser_array_len(&entries)?;
            if count as usize == capacity {
                let size = capacity.checked_mul(2).ok_or_else(|| {
                    managed(
                        "System.OutOfMemoryException",
                        "serialization metadata capacity",
                    )
                })?;
                let entry = self.builtin_type(ENTRY);
                let mut values = self.ser_array_values(&entries)?;
                values.try_reserve_exact(size - capacity).map_err(|_| {
                    managed(
                        "System.OutOfMemoryException",
                        "serialization metadata capacity",
                    )
                })?;
                values.resize(size, self.default_value(&entry)?);
                entries = Value::Object(self.make_array(entry, values)?);
                self.ser_put(info, ENTRIES, entries.clone())?;
            }
            let entry = self.ser_entry(name.clone(), value.clone(), declared);
            self.ser_array_set(&entries, count as usize, entry)?;
            self.ser_put(
                info,
                COUNT,
                Value::I32(count.checked_add(1).ok_or_else(|| {
                    managed("System.OutOfMemoryException", "serialization member count")
                })?),
            )?;
            Ok(())
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn ser_element(&mut self, info: ObjectRef, name: Value) -> VmResult<(Value, TypeHandle)> {
        if matches!(name, Value::Null) {
            return Err(null("name").into());
        }
        let index = self.ser_get(info, INDEX)?.as_object()?;
        let index_type = self.object_type_data(self.heap.get(index)?);
        let Some(at) = self.serialization_index_get(index, &index_type, &name)? else {
            return Err(
                serialization("Member was not found in the SerializationInfo object.").into(),
            );
        };
        let entry = self.ser_record(
            &self.ser_array_at(&self.ser_get(info, ENTRIES)?, at.as_i32()? as usize)?,
        )?;
        let ty = match Self::ser_record_field(&entry, ENTRY_TYPE) {
            Value::Token(RuntimeToken::Type(ty)) => ty,
            _ => return Err(invalid("serialization entry has no declared type").into()),
        };
        Ok((Self::ser_record_field(&entry, ENTRY_VALUE), std::sync::Arc::unwrap_or_clone(ty)))
    }
    pub(crate) fn serialization_info_get(
        &mut self,
        info: ObjectRef,
        name: &str,
        target: &TypeHandle,
        typed: bool,
    ) -> VmResult<Value> {
        let name = Value::Object(self.string(name)?);
        self.ser_get_value(info, name, target, typed)
    }
    /// A missing optional member is distinct from a present member whose
    /// formatter conversion throws. Never catch or replace converter failures.
    pub(crate) fn serialization_info_try_get(
        &mut self,
        info: ObjectRef,
        name: &str,
        target: &TypeHandle,
        typed: bool,
    ) -> VmResult<Option<Value>> {
        let _info = self.heap.root(info)?;
        let name = self.string(name)?;
        let _name = self.heap.root(name)?;
        let name = Value::Object(name);
        let index = self.ser_get(info, INDEX)?.as_object()?;
        let index_type = self.object_type_data(self.heap.get(index)?);
        if self
            .serialization_index_get(index, &index_type, &name)?
            .is_none()
        {
            return Ok(None);
        }
        self.ser_get_value(info, name, target, typed).map(Some)
    }
    fn ser_get_value(
        &mut self,
        info: ObjectRef,
        name: Value,
        target: &TypeHandle,
        typed: bool,
    ) -> VmResult<Value> {
        let mark = self.transient_roots.len();
        self.transient_roots
            .extend([Value::Object(info), name.clone()]);
        let result = (|| {
            let (value, declared) = self.ser_element(info, name)?;
            self.transient_roots.push(value.clone());
            if !typed {
                if declared == *target
                    || self.type_assignable(&declared, target)?
                    || matches!(value, Value::Null)
                {
                    return Ok(value);
                }
            } else if declared == *target
                || *target == TypeHandle::builtin(14) && matches!(value, Value::Null)
            {
                if matches!(value, Value::Null) && self.is_value_type(target)? {
                    return Err(managed(
                        "System.NullReferenceException",
                        "unboxing a null serialization member",
                    )
                    .into());
                }
                return self.unbox_for_type(value, target).map_err(Into::into);
            }
            let converter = self.ser_get(info, CONVERSION)?;
            self.transient_roots.push(converter.clone());
            self.ser_converter_invoke(converter, value, target, !typed)
        })();
        self.transient_roots.truncate(mark);
        result
    }
    pub(super) fn ser_info_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        let method = e.name.as_str();
        let valid = match (method, params, result) {
            (
                ".ctor",
                ["System.Type", CONVERTER_INTERFACE]
                | ["System.Type", CONVERTER_INTERFACE, "System.Boolean"],
                "System.Void",
            )
            | ("get_FullTypeName" | "get_AssemblyName", [], "System.String")
            | ("set_FullTypeName" | "set_AssemblyName", ["System.String"], "System.Void")
            | (
                "get_IsFullTypeNameSetExplicit" | "get_IsAssemblyNameSetExplicit",
                [],
                "System.Boolean",
            )
            | ("get_MemberCount", [], "System.Int32")
            | ("get_ObjectType", [], "System.Type")
            | ("SetType", ["System.Type"], "System.Void")
            | ("GetEnumerator", [], ENUMERATOR)
            | (
                "AddValue",
                ["System.String", "System.Object"]
                | ["System.String", "System.Object", "System.Type"],
                "System.Void",
            )
            | ("GetValue", ["System.String", "System.Type"], "System.Object") => true,
            ("AddValue", ["System.String", value], "System.Void") => scalar(value),
            (name, ["System.String"], ty) => name.strip_prefix("Get").is_some_and(|suffix| {
                format!("System.{suffix}") == ty && (scalar(ty) || ty == "System.String")
            }),
            _ => false,
        };
        if !valid {
            return Err(unsupported(e));
        }
        let info = args[0].as_object()?;
        match method {
            ".ctor" => {
                if matches!(args[1], Value::Null) {
                    return Err(null("type").into());
                }
                if matches!(args[2], Value::Null) {
                    return Err(null("converter").into());
                }
                let ty = self.reflected_type(&args[1])?;
                let entry = self.builtin_type(ENTRY);
                let initial = vec![self.default_value(&entry)?; 4];
                let entries = Value::Object(self.make_array(entry, initial)?);
                let mut index_ty = self.builtin_type("System.Collections.Generic.Dictionary`2");
                index_ty.generic_args = (vec![TypeHandle::builtin(14), TypeHandle::builtin(8)]).into();
                let index = self.dictionary_new(&index_ty, 0, Value::Null)?;
                self.ser_set_type(info, &ty)?;
                for (token, value) in [
                    (ENTRIES, entries),
                    (INDEX, index),
                    (COUNT, Value::I32(0)),
                    (CONVERSION, args[2].clone()),
                ] {
                    self.ser_put(info, token, value)?;
                }
                Ok(None)
            }
            "SetType" => {
                if matches!(args[1], Value::Null) {
                    return Err(null("type").into());
                }
                let ty = self.reflected_type(&args[1])?;
                self.ser_update_type(info, &ty)?;
                Ok(None)
            }
            "set_FullTypeName" | "set_AssemblyName" => {
                if matches!(args[1], Value::Null) {
                    return Err(null("value").into());
                }
                let full = method == "set_FullTypeName";
                self.ser_put(
                    info,
                    if full { FULL_NAME } else { ASSEMBLY_NAME },
                    args[1].clone(),
                )?;
                self.ser_put(
                    info,
                    if full {
                        FULL_EXPLICIT
                    } else {
                        ASSEMBLY_EXPLICIT
                    },
                    Value::I32(1),
                )?;
                Ok(None)
            }
            "get_FullTypeName"
            | "get_AssemblyName"
            | "get_IsFullTypeNameSetExplicit"
            | "get_IsAssemblyNameSetExplicit"
            | "get_MemberCount" => {
                let token = match method {
                    "get_FullTypeName" => FULL_NAME,
                    "get_AssemblyName" => ASSEMBLY_NAME,
                    "get_IsFullTypeNameSetExplicit" => FULL_EXPLICIT,
                    "get_IsAssemblyNameSetExplicit" => ASSEMBLY_EXPLICIT,
                    _ => COUNT,
                };
                Ok(Some(self.ser_get(info, token)?))
            }
            "get_ObjectType" => match self.ser_get(info, ROOT_TYPE)? {
                Value::Token(RuntimeToken::Type(ty)) => Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(ty))?,
                ))),
                _ => Err(invalid("serialization root type missing").into()),
            },
            "AddValue" => {
                if matches!(args[1], Value::Null) {
                    return Err(null("name").into());
                }
                let declared = if args.len() == 4 {
                    if matches!(args[3], Value::Null) {
                        return Err(null("type").into());
                    }
                    self.reflected_type(&args[3])?
                } else if params[1] == "System.Object" {
                    if matches!(args[2], Value::Null) {
                        TypeHandle::builtin(28)
                    } else {
                        self.value_type(&args[2])?
                    }
                } else {
                    self.builtin_type(params[1])
                };
                let value = if params[1] == "System.Object" {
                    args[2].clone()
                } else {
                    self.box_for_type(args[2].clone(), &declared)?
                };
                self.ser_add(info, args[1].clone(), value, declared)?;
                Ok(None)
            }
            "GetEnumerator" => {
                let ty = self.builtin_type(ENUMERATOR);
                let fields = HashMap::from_iter([
                    (field(&ty, ENTRIES), self.ser_get(info, ENTRIES)?),
                    (field(&ty, COUNT), self.ser_get(info, COUNT)?),
                    (field(&ty, POSITION), Value::I32(-1)),
                    (field(&ty, VALID), Value::I32(0)),
                ]);
                Ok(Some(Value::Object(
                    self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?,
                )))
            }
            "GetValue" => {
                if matches!(args[2], Value::Null) {
                    return Err(null("type").into());
                }
                let target = self.reflected_type(&args[2])?;
                self.ser_get_value(info, args[1].clone(), &target, false)
                    .map(Some)
            }
            _ => {
                let target = self.builtin_type(result);
                self.ser_get_value(info, args[1].clone(), &target, true)
                    .map(Some)
            }
        }
    }
    pub(super) fn ser_enumerator_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        result: &str,
        concrete: bool,
    ) -> VmResult<Option<Value>> {
        let method = e.name.as_str();
        let expected = match method {
            "MoveNext" => "System.Boolean",
            "Reset" => "System.Void",
            "get_Current" => {
                if concrete {
                    ENTRY
                } else {
                    "System.Object"
                }
            }
            "get_Name" if concrete => "System.String",
            "get_Value" if concrete => "System.Object",
            "get_ObjectType" if concrete => "System.Type",
            _ => return Err(unsupported(e)),
        };
        if !params.is_empty() || result != expected {
            return Err(unsupported(e));
        }
        let object = args[0].as_object()?;
        if method == "Reset" {
            self.ser_put(object, POSITION, Value::I32(-1))?;
            self.ser_put(object, VALID, Value::I32(0))?;
            return Ok(None);
        }
        let position = self.ser_get(object, POSITION)?.as_i32()?;
        if method == "MoveNext" {
            let valid = position < self.ser_get(object, COUNT)?.as_i32()? - 1;
            if valid {
                self.ser_put(object, POSITION, Value::I32(position + 1))?;
            }
            self.ser_put(object, VALID, Value::I32(i32::from(valid)))?;
            return Ok(Some(Value::I32(i32::from(valid))));
        }
        if self.ser_get(object, VALID)?.as_i32()? == 0 {
            return Err(managed(
                "System.InvalidOperationException",
                "Enumeration has either not started or has already finished.",
            )
            .into());
        }
        let value = self.ser_array_at(&self.ser_get(object, ENTRIES)?, position as usize)?;
        if method == "get_Current" {
            let ty = self.builtin_type(ENTRY);
            return if concrete {
                Ok(Some(value))
            } else {
                self.box_for_type(value, &ty).map(Some).map_err(Into::into)
            };
        }
        let record = self.ser_record(&value)?;
        self.ser_entry_property(&record, method)
            .map(Some)
            .map_err(Into::into)
    }
    fn ser_entry_property(&mut self, record: &StructValue, method: &str) -> Result<Value> {
        let value = Self::ser_record_field(
            record,
            match method {
                "get_Name" => ENTRY_NAME,
                "get_Value" => ENTRY_VALUE,
                _ => ENTRY_TYPE,
            },
        );
        match value {
            Value::Token(RuntimeToken::Type(ty)) => Ok(Value::Object(
                self.reflection_object(RuntimeToken::Type(ty))?,
            )),
            _ => Ok(value),
        }
    }
    pub(super) fn ser_entry_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        result: &str,
    ) -> VmResult<Option<Value>> {
        if !params.is_empty()
            || !matches!(
                (e.name.as_str(), result),
                ("get_Name", "System.String")
                    | ("get_Value", "System.Object")
                    | ("get_ObjectType", "System.Type")
            )
        {
            return Err(unsupported(e));
        }
        let record = self.ser_record(&args[0])?;
        self.ser_entry_property(&record, &e.name)
            .map(Some)
            .map_err(Into::into)
    }
}
