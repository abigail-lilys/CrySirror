//! Managed-owner spans, including typed byte aliases over existing storage.
//! Raw-pointer spans are bounded by live domain allocations and pin mirrors.
use super::*;

const SPAN_ARRAY: u32 = 0xfb00_0401;
const SPAN_START: u32 = 0xfb00_0402;
const SPAN_LENGTH: u32 = 0xfb00_0403;

impl Runtime {
    pub(super) fn span_default_value(&self, ty: &TypeHandle) -> Value {
        self.span_value(ty, Value::Null, 0, 0)
    }

    fn span_value(&self, ty: &TypeHandle, array: Value, start: i32, length: i32) -> Value {
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(ty, SPAN_ARRAY), array),
                (field(ty, SPAN_START), Value::I32(start)),
                (field(ty, SPAN_LENGTH), Value::I32(length)),
            ]),
        }))
    }

    /// Re-type an already checked span view without materializing or copying its owner.
    pub(crate) fn span_view(
        &self,
        ty: &TypeHandle,
        owner: Value,
        start: i32,
        length: i32,
    ) -> Value {
        self.span_value(ty, owner, start, length)
    }

    pub(crate) fn span_parts(&self, value: &Value) -> Result<(TypeHandle, Value, i32, i32)> {
        let record = self.modern_record(value)?;
        if !record.ty.is_builtin()
            || record.ty.generic_args.len() != 1
            || !matches!(
                self.base_type_name(&record.ty)?.as_str(),
                "System.Span`1" | "System.ReadOnlySpan`1"
            )
        {
            return Err(invalid("expected Span<T> or ReadOnlySpan<T>"));
        }
        let array = record
            .fields
            .get(&field(&record.ty, SPAN_ARRAY))
            .ok_or_else(|| invalid("missing span owner"))?
            .clone();
        let start = record
            .fields
            .get(&field(&record.ty, SPAN_START))
            .ok_or_else(|| invalid("missing span start"))?
            .as_i32()?;
        let length = record
            .fields
            .get(&field(&record.ty, SPAN_LENGTH))
            .ok_or_else(|| invalid("missing span length"))?
            .as_i32()?;
        if start < 0 {
            return Err(invalid("negative span storage"));
        }
        Ok((record.ty, array, start, length))
    }

    pub(crate) fn span_from_array(
        &mut self,
        ty: &TypeHandle,
        array: Value,
        start: i32,
        count: Option<i32>,
    ) -> Result<Value> {
        let length = match &array {
            Value::Null => 0,
            Value::Object(object) => {
                let (element, length) = match self.heap.get(*object)? {
                    ObjectData::Array {
                        element_type,
                        lengths,
                        lower_bounds,
                        elements,
                    } if lengths.len() == 1 && lower_bounds == &[0] => {
                        (element_type.clone(), elements.len())
                    }
                    ObjectData::String(text)
                        if self.base_type_name(ty)? == "System.ReadOnlySpan`1"
                            && ty.generic_args == [TypeHandle::builtin(3)] =>
                    {
                        (TypeHandle::builtin(3), text.len())
                    }
                    _ => {
                        return Err(managed(
                            "System.ArgumentException",
                            "Span requires a vector array or a readonly Char view of a string",
                        ))
                    }
                };
                let expected = ty
                    .generic_args
                    .first()
                    .ok_or_else(|| invalid("span has no element type"))?;
                if expected != &element {
                    if self.base_type_name(ty)? != "System.ReadOnlySpan`1"
                        || self.is_value_type(&element)?
                        || self.is_value_type(expected)?
                        || !self.type_assignable(&element, expected)?
                    {
                        return Err(managed(
                            "System.ArrayTypeMismatchException",
                            "array element type is not valid for this span",
                        ));
                    }
                    self.span_covariant_elements
                        .try_reserve(1)
                        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
                    self.span_covariant_elements
                        .insert((element.clone(), expected.clone()));
                }
                i32::try_from(length).map_err(|_| range_error("array too long"))?
            }
            _ => {
                return Err(Error::Unsupported(
                    "Span construction from raw pointers or arbitrary managed references".into(),
                ))
            }
        };
        let count = count.unwrap_or_else(|| length.saturating_sub(start));
        if start < 0 || count < 0 || start > length || count > length - start {
            return Err(range_error("span bounds outside the array"));
        }
        Ok(self.span_value(ty, array, start, count))
    }

    pub(crate) fn span_elements(&self, span: &Value) -> Result<(TypeHandle, Vec<Value>)> {
        self.span_validate(span)?;
        let (ty, array, start, length) = self.span_parts(span)?;
        let element = ty
            .generic_args
            .first()
            .ok_or_else(|| invalid("span has no element type"))?
            .clone();
        if matches!(array, Value::Null) && length == 0 {
            return Ok((element, vec![]));
        }
        if matches!(array, Value::ByRef(_)) {
            let mut values = Vec::new();
            values
                .try_reserve_exact(length as usize)
                .map_err(|error| Error::ResourceLimit(error.to_string()))?;
            for index in 0..length {
                values.push(self.read_byref(&self.span_element_address(span, index)?)?);
            }
            return Ok((element, values));
        }
        let end = (start as usize)
            .checked_add(length as usize)
            .ok_or_else(|| invalid("span bounds corrupt"))?;
        let values = match self.heap.get(array.as_object()?)? {
            ObjectData::Array { elements, .. } => elements
                .get_range(start as usize..end)
                .ok_or_else(|| invalid("span bounds corrupt"))?,
            ObjectData::String(text) => text
                .get(start as usize..end)
                .ok_or_else(|| invalid("span bounds corrupt"))?
                .iter()
                .map(|unit| Value::I32(*unit as i32))
                .collect(),
            _ => return Err(invalid("span storage is neither an array nor a string")),
        };
        Ok((element, values))
    }

    pub(crate) fn span_char_text(&self, value: &Value) -> Result<Vec<u16>> {
        let (element, values) = self.span_elements(value)?;
        if element != TypeHandle::builtin(3) {
            return Err(Error::Unsupported(
                "span text formatting requires Char elements".into(),
            ));
        }
        values
            .iter()
            .map(|value| value.as_i32().map(|n| n as u16))
            .collect()
    }

    pub(super) fn span_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let name = self.base_type_name(&e.owner)?;
        if name == "System.Runtime.CompilerServices.RuntimeHelpers" {
            return self.span_from_rva(e, args);
        }
        if name == "System.MemoryExtensions" {
            return if e.name == "CopyTo" {
                self.array_copy_to_span(e, args)
            } else {
                self.memory_as_span(e, args)
            };
        }
        if e.owner.generic_args.len() != 1 {
            return Err(invalid("span requires one element type").into());
        }
        let element = e.owner.generic_args[0].clone();
        let writable = name == "System.Span`1";
        match (e.name.as_str(), args.len()) {
            ("get_Empty", 0) => return Ok(Some(self.span_default_value(&e.owner))),
            (".ctor", 3) if matches!(e.signature.params.first(), Some(TypeSig::Ptr(_))) => {
                let count = args[2].as_i32()?;
                if count < 0 {
                    return Err(range_error("span length").into());
                }
                if matches!(args[1], Value::NativeInt(0)) && count == 0 {
                    let value = self.span_default_value(&e.owner);
                    self.write_modern_value(&args[0], value)?;
                    return Ok(None);
                }
                if let Value::NativeInt(address) = args[1] {
                    self.memory_view_layout(&element)?;
                    let reference = ManagedByRef::Native { address: address as usize, element: element.clone().into(), read_only: !writable };
                    let value = self.span_value(&e.owner,Value::ByRef(reference),0,count);
                    self.span_validate(&value)?;
                    self.write_modern_value(&args[0],value)?;
                    return Ok(None);
                }
                let Value::ByRef(ManagedByRef::Static(token)) = &args[1] else {
                    return Err(Error::Unsupported(
                        "Span from arbitrary native pointers is not implemented".into(),
                    )
                    .into());
                };
                if writable {
                    return Err(Error::Unsupported(
                        "writable Span over RVA constant storage".into(),
                    )
                    .into());
                }
                let (array, available) = self.rva_span_array(token, &element)?;
                if count as usize > available {
                    return Err(range_error("span exceeds RVA field bounds").into());
                }
                let value = self.span_value(&e.owner, Value::Object(array), 0, count);
                self.write_modern_value(&args[0], value)?;
                return Ok(None);
            }
            (".ctor", 2 | 4) => {
                let value = if args.len() == 2 {
                    self.span_from_array(&e.owner, args[1].clone(), 0, None)?
                } else {
                    self.span_from_array(
                        &e.owner,
                        args[1].clone(),
                        args[2].as_i32()?,
                        Some(args[3].as_i32()?),
                    )?
                };
                self.write_modern_value(&args[0], value)?;
                return Ok(None);
            }
            ("op_Implicit", 1) => {
                let destination = self.resolve_sig(
                    e.assembly,
                    &e.signature.return_type,
                    &e.owner.generic_args,
                    &e.method_args,
                )?;
                let value = self.deref(&args[0])?;
                let result = if matches!(value, Value::Struct(_)) {
                    let (source, array, start, length) = self.span_parts(&value)?;
                    if self.base_type_name(&destination)? != "System.ReadOnlySpan`1"
                        || source.generic_args != destination.generic_args
                    {
                        return Err(unsupported(e));
                    }
                    self.span_value(&destination, array, start, length)
                } else {
                    self.span_from_array(&destination, value, 0, None)?
                };
                return Ok(Some(result));
            }
            ("op_Equality" | "op_Inequality", 2) => {
                let equal = self.span_storage_equal(&args[0], &args[1])?;
                return Ok(Some(Value::I32(i32::from(
                    equal == (e.name == "op_Equality"),
                ))));
            }
            _ => {}
        }
        if !e.signature.has_this || args.is_empty() {
            return Err(unsupported(e));
        }
        let (_, array, start, length) = self.span_parts(&args[0])?;
        match (e.name.as_str(), args.len()) {
            ("get_Length", 1) => Ok(Some(Value::I32(length))),
            ("GetPinnableReference", 1) => {
                if length==0 {
                    return Ok(Some(Value::ByRef(ManagedByRef::Native {address:0,element: element.into(),read_only:!writable})));
                }
                Ok(Some(Value::ByRef(self.span_reference(&args[0])?)))
            }
            ("get_IsEmpty", 1) => Ok(Some(Value::I32(i32::from(length == 0)))),
            ("get_Item", 2) => {
                let index = args[1].as_i32()?;
                let address = self.span_element_address(&args[0], index)?;
                Ok(Some(Value::ByRef(address)))
            }
            ("Slice", 2 | 3) => {
                let offset = args[1].as_i32()?;
                let count = args
                    .get(2)
                    .map(Value::as_i32)
                    .transpose()?
                    .unwrap_or_else(|| length.saturating_sub(offset));
                if offset < 0 || count < 0 || offset > length || count > length - offset {
                    return Err(range_error("slice bounds outside the span").into());
                }
                Ok(Some(
                    self.span_value(
                        &e.owner,
                        array,
                        start
                            .checked_add(offset)
                            .ok_or_else(|| invalid("span slice offset overflow"))?,
                        count,
                    ),
                ))
            }
            ("ToArray", 1) => {
                let (_, elements) = self.span_elements(&args[0])?;
                Ok(Some(Value::Object(self.heap.allocate(
                    ObjectData::Array {
                        element_type: element,
                        lengths: vec![elements.len()],
                        lower_bounds: vec![0],
                        elements: elements.into(),
                    },
                )?)))
            }
            ("ToString", 1) => {
                let text = self.span_char_text(&args[0])?;
                Ok(Some(Value::Object(self.string_utf16(text)?)))
            }
            ("CopyTo" | "TryCopyTo", 2) => {
                self.copy_span_values(&args[0], &args[1], e.name == "TryCopyTo")
            }
            ("Clear", 1) | ("Fill", 2) if writable => {
                let value = if args.len() == 2 {
                    args[1].clone()
                } else {
                    self.default_value(&element)?
                };
                if length != 0 {
                    self.span_validate(&args[0])?;
                    if matches!(array, Value::ByRef(_)) {
                        let mut values = Vec::new();
                        values
                            .try_reserve_exact(length as usize)
                            .map_err(|error| Error::ResourceLimit(error.to_string()))?;
                        values.resize(length as usize, value);
                        self.span_write_values(&args[0], 0, &values)?;
                    } else {
                        let ObjectData::Array { elements, .. } =
                            self.heap.get_mut(array.as_object()?)?
                        else {
                            return Err(invalid("invalid span storage").into());
                        };
                        elements.fill(start as usize, length as usize, &value)?;
                    }
                }
                Ok(None)
            }
            ("Equals", 2) | ("GetHashCode", 1) => Err(managed(
                "System.NotSupportedException",
                "Span does not support object equality or hashing",
            )
            .into()),
            _ => Err(unsupported(e)),
        }
    }

    fn array_copy_to_span(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if !e.owner.is_builtin()
            || !e.owner.generic_args.is_empty()
            || e.signature.has_this
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 1
            || e.method_args.len() != 1
            || args.len() != 2
            || e.signature.params.len() != 2
            || e.signature.return_type != TypeSig::Void
            || e.signature.params[0] != TypeSig::SzArray(Box::new(TypeSig::MVar(0)))
            || !matches!(&e.signature.params[1], TypeSig::GenericInst { is_value_type: true, args, .. } if args == &[TypeSig::MVar(0)])
        {
            return Err(unsupported(e));
        }
        let destination_type =
            self.resolve_sig(e.assembly, &e.signature.params[1], &[], &e.method_args)?;
        if !destination_type.is_builtin()
            || destination_type.generic_args != e.method_args
            || !matches!(
                self.base_type_name(&destination_type)?.as_str(),
                "System.Span`1" | "System.Memory`1"
            )
        {
            return Err(unsupported(e));
        }
        let actual_destination = self.deref(&args[1])?;
        if self.value_type(&actual_destination)? != destination_type {
            return Err(invalid("array copy destination identity").into());
        }
        let destination = if self.base_type_name(&destination_type)? == "System.Memory`1" {
            self.memory_span(&actual_destination)?
        } else {
            actual_destination
        };
        let mut source_type = self.builtin_type("System.ReadOnlySpan`1");
        source_type.generic_args = (e.method_args.clone()).into();
        let source = self.span_from_array(&source_type, args[0].clone(), 0, None)?;
        self.copy_span_values(&source, &destination, false)
    }

    pub(crate) fn copy_span_values(
        &mut self,
        source: &Value,
        destination: &Value,
        try_only: bool,
    ) -> VmResult<Option<Value>> {
        let (source_type, _, _, length) = self.span_parts(source)?;
        let (destination_type, _, _, destination_length) = self.span_parts(destination)?;
        if self.base_type_name(&destination_type)? != "System.Span`1"
            || destination_type.generic_args != source_type.generic_args
        {
            return Err(invalid(
                "span copy destination must be a writable span of the same element type",
            )
            .into());
        }
        if destination_length < length {
            return if try_only {
                Ok(Some(Value::I32(0)))
            } else {
                Err(self.reflection_instantiation_error(
                    "System.ArgumentException",
                    "Destination is too short.",
                    Some("destination"),
                ))
            };
        }
        // Snapshot first, retaining memmove semantics when the managed storage overlaps.
        let (_, source) = self.span_elements(source)?;
        self.span_write_values(destination, 0, &source)?;
        Ok(if try_only { Some(Value::I32(1)) } else { None })
    }

    fn memory_as_span(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if e.name != "AsSpan" || !(1..=3).contains(&args.len()) {
            return Err(unsupported(e));
        }
        let key = self.external_key(e)?;
        if key
            .parameter_types
            .iter()
            .skip(1)
            .any(|parameter| parameter != "System.Int32")
        {
            return Err(unsupported(e));
        }
        let (ty, array) =
            if key.parameter_types.first().map(String::as_str) == Some("System.String") {
                let mut ty = self.builtin_type("System.ReadOnlySpan`1");
                ty.generic_args = (vec![TypeHandle::builtin(3)]).into();
                let array = args[0].clone();
                (ty, array)
            } else if e.method_args.len() == 1 {
                let mut ty = self.builtin_type("System.Span`1");
                ty.generic_args = (e.method_args.clone()).into();
                (ty, args[0].clone())
            } else {
                return Err(unsupported(e));
            };
        let start = args.get(1).map(Value::as_i32).transpose()?.unwrap_or(0);
        let length = args.get(2).map(Value::as_i32).transpose()?;
        Ok(Some(self.span_from_array(&ty, array, start, length)?))
    }

    fn span_from_rva(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if e.name != "CreateSpan" || args.len() != 1 || e.method_args.len() != 1 {
            return Err(unsupported(e));
        }
        let Value::Token(RuntimeToken::Field(field_token)) = &args[0] else {
            return Err(invalid("CreateSpan requires a runtime field token").into());
        };
        let element = e.method_args[0].clone();
        let (array, count) = self.rva_span_array(field_token, &element)?;
        let mut ty = self.builtin_type("System.ReadOnlySpan`1");
        ty.generic_args = (vec![element]).into();
        Ok(Some(self.span_value(
            &ty,
            Value::Object(array),
            0,
            i32::try_from(count).map_err(|_| range_error("RVA span too long"))?,
        )))
    }

    fn rva_span_array(
        &mut self,
        field_token: &FieldHandle,
        element: &TypeHandle,
    ) -> VmResult<(ObjectRef, usize)> {
        let width = if element.is_builtin() {
            match element.token {
                2 | 4 | 5 => 1,
                3 | 6 | 7 => 2,
                8 | 9 | 12 => 4,
                10 | 11 | 13 => 8,
                _ => 0,
            }
        } else {
            0
        };
        if width == 0 {
            return Err(Error::Unsupported(
                "CreateSpan RVA element type is not a primitive number".into(),
            )
            .into());
        }
        let assembly = self.assembly(field_token.assembly)?;
        let definition = assembly.field(field_token.token)?;
        let size = match definition.ty {
            TypeSig::ValueType(token) => assembly
                .class_layouts
                .iter()
                .find(|layout| layout.parent == token)
                .map(|layout| layout.class_size as usize),
            TypeSig::I1 | TypeSig::U1 | TypeSig::Bool => Some(1),
            TypeSig::I2 | TypeSig::U2 | TypeSig::Char => Some(2),
            TypeSig::I4 | TypeSig::U4 | TypeSig::R4 => Some(4),
            TypeSig::I8 | TypeSig::U8 | TypeSig::R8 => Some(8),
            _ => None,
        }
        .ok_or_else(|| {
            managed(
                "System.ArgumentException",
                "RVA field has no fixed supported size",
            )
        })?;
        if size % width != 0 {
            return Err(managed(
                "System.ArgumentException",
                "RVA field size is not a multiple of element size",
            )
            .into());
        }
        let count = size / width;
        // Preserve alias identity for repeated uses of one immutable RVA blob.
        // The full assembly/field identity and element type are part of the key.
        let mut cache_owner = self.builtin_type("UnityClr.RvaSpanData");
        cache_owner.generic_args = (vec![field_token.owner.clone(), element.clone()]).into();
        let cache_key = FieldHandle::new(field_token.assembly, field_token.token, cache_owner);
        if let Some(value) = self.statics.get(&cache_key) {
            return Ok((value.as_object()?, count));
        }
        let value = self.default_value(element)?;
        let array = self.heap.allocate(ObjectData::Array {
            element_type: element.clone(),
            lengths: vec![count],
            lower_bounds: vec![0],
            elements: vec![value; count].into(),
        })?;
        self.initialize_array(
            &Value::Object(array),
            &Value::Token(RuntimeToken::Field(field_token.clone().into())),
        )?;
        self.statics.insert(cache_key, Value::Object(array));
        Ok((array, count))
    }
}
