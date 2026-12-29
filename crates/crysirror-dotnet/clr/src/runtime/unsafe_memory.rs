//! Unsafe's byref operations retain logical storage provenance. Operations on
//! native pointers share the checked native-memory/pinning domain with CIL.
use super::*;

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("Unsafe overload {} {:?}", e.name, e.signature)).into()
}

fn integer(value: &Value) -> Result<isize> {
    match value {
        Value::I32(n) => Ok(*n as isize),
        Value::NativeInt(n) => Ok(*n),
        _ => Err(invalid("Unsafe offset requires native int or Int32")),
    }
}

impl Runtime {
    pub(crate) fn address_element_type(&mut self, address: &ManagedByRef) -> Result<TypeHandle> {
        match address {
            ManagedByRef::Native { element, .. } => Ok(element.as_ref().clone()),
            ManagedByRef::MemoryView(view) => Ok(view.target_element.clone()),
            ManagedByRef::Reinterpreted(view) => Ok(view.target_element.clone()),
            ManagedByRef::ArrayElement { array, .. } => match self.heap.get(*array)? {
                ObjectData::Array { element_type, .. } => Ok(element_type.clone()),
                _ => Err(invalid("array address owner")),
            },
            ManagedByRef::StringElement { .. } => Ok(TypeHandle::builtin(3)),
            ManagedByRef::Local { frame, index } => {
                let frame = self.frame(*frame)?;
                let Some(signature) = frame.body.locals.get(*index).cloned() else {
                    // `newobj` constructs a value type in a slot behind the
                    // declared locals; the value itself names its type.
                    let value = frame.locals.get(*index).cloned();
                    return self.value_type(&value.ok_or_else(|| invalid("local address index"))?);
                };
                let method = frame.method.clone();
                self.resolve_sig(
                    method.assembly,
                    &signature,
                    &method.type_args,
                    &method.method_args,
                )
            }
            ManagedByRef::Argument { frame, index } => {
                let method = self.frame(*frame)?.method.clone();
                let definition = self
                    .assembly(method.assembly)?
                    .method(method.token)?
                    .clone();
                if definition.signature.has_this && *index == 0 {
                    return Ok(TypeHandle {
                        assembly: method.assembly,
                        token: definition.owner,
                        generic_args: (method.type_args.clone()).into(),
                    });
                }
                let position = index
                    .checked_sub(usize::from(definition.signature.has_this))
                    .ok_or_else(|| invalid("argument address index"))?;
                if let Some(optional) = position.checked_sub(definition.signature.params.len()) {
                    return self.frame(*frame)?.optional_types.get(optional).cloned()
                        .ok_or_else(|| invalid("optional argument address index"));
                }
                let signature = definition
                    .signature
                    .params
                    .get(position)
                    .ok_or_else(|| invalid("argument address index"))?;
                self.resolve_sig(
                    method.assembly,
                    signature,
                    &method.type_args,
                    &method.method_args,
                )
            }
            ManagedByRef::Field { field, .. }
            | ManagedByRef::StructField { field, .. }
            | ManagedByRef::Static(field)
            | ManagedByRef::ThreadStatic { field, .. } => {
                if !field.owner.is_builtin() {
                    let signature = self
                        .assembly(field.assembly)?
                        .field(field.token)?
                        .ty
                        .clone();
                    return self.resolve_sig(
                        field.assembly,
                        &signature,
                        &field.owner.generic_args,
                        &[],
                    );
                }
                let value = self.read_byref(address)?;
                self.value_type(&value)
            }
            ManagedByRef::Boxed(object) => match self.heap.get(*object)? {
                ObjectData::Boxed { ty, .. } => Ok(ty.clone()),
                _ => Err(invalid("boxed address owner")),
            },
        }
    }

    pub(crate) fn cil_byte_address(&mut self, value: &Value) -> Result<ManagedByRef> {
        let byte = TypeHandle::builtin(5);
        match value {
            Value::NativeInt(address) => {
                self.prepare_memory_address(&Value::NativeInt(*address), &byte)
            }
            Value::ByRef(address) => {
                let source = self.address_element_type(address)?;
                self.address_view(address.clone(), &source, &byte, 0, false)
            }
            _ => Err(invalid(
                "block operation requires pointer or managed reference",
            )),
        }
    }

    pub(crate) fn prepare_memory_address(
        &mut self,
        value: &Value,
        element: &TypeHandle,
    ) -> Result<ManagedByRef> {
        self.memory_view_layout(element)?;
        match value {
            Value::NativeInt(address) => Ok(ManagedByRef::Native {
                address: *address as usize,
                element: element.clone().into(),
                read_only: false,
            }),
            Value::ByRef(reference) => {
                self.address_view(reference.clone(), element, element, 0, false)
            }
            _ => Err(invalid("memory operation requires pointer or byref")),
        }
    }

    fn unsafe_shape(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        generic: usize,
        params: &[TypeHandle],
        result: &TypeHandle,
    ) -> bool {
        !e.signature.has_this
            && e.signature.calling_convention == 0
            && !e.signature.explicit_this
            && e.signature.sentinel.is_none()
            && e.method_args.len() == generic
            && e.signature.generic_arity as usize == generic
            && args.len() == params.len()
            && e.signature.params.len() == params.len()
            && e.signature.params.iter().zip(params).all(|(sig, ty)| {
                self.resolve_sig(e.assembly, sig, &[], &e.method_args)
                    .ok()
                    .as_ref()
                    == Some(ty)
            })
            && self
                .resolve_sig(e.assembly, &e.signature.return_type, &[], &e.method_args)
                .ok()
                .as_ref()
                == Some(result)
    }

    pub(crate) fn unsafe_memory_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        let owner = self.base_type_name(&e.owner).ok()?;
        if owner == "System.String" && e.name == "GetPinnableReference" {
            return Some((|| {
                if !e.signature.has_this || args.len() != 1 || !e.signature.params.is_empty() {
                    return Err(unsupported(e));
                }
                let string = args[0].as_object()?;
                if !matches!(self.heap.get(string)?, ObjectData::String(_)) {
                    return Err(invalid("string pin receiver").into());
                }
                Ok(Some(Value::ByRef(ManagedByRef::StringElement {
                    string,
                    index: 0,
                })))
            })());
        }
        if owner == "System.Runtime.CompilerServices.RuntimeHelpers"
            && e.name == "IsReferenceOrContainsReferences"
        {
            return Some((|| {
                if !self.unsafe_shape(e, args, 1, &[], &TypeHandle::builtin(2)) {
                    return Err(unsupported(e));
                }
                Ok(Some(Value::I32(i32::from(self.type_contains_references(
                    &e.method_args[0],
                    &mut HashSet::default(),
                )?))))
            })());
        }
        if owner != "System.Runtime.CompilerServices.Unsafe" {
            return None;
        }
        Some((|| {
            let void = TypeHandle::builtin(1);
            let boolean = TypeHandle::builtin(2);
            let byte = TypeHandle::builtin(5);
            let int = TypeHandle::builtin(8);
            let uint = TypeHandle::builtin(9);
            let native = TypeHandle::builtin(24);
            let unative = TypeHandle::builtin(25);
            let pointer = self.compound_type(void.clone(), CompoundTypeKind::Pointer)?;
            let byte_ref = self.compound_type(byte.clone(), CompoundTypeKind::ByRef)?;
            if matches!(
                e.name.as_str(),
                "CopyBlock" | "CopyBlockUnaligned" | "InitBlock" | "InitBlockUnaligned"
            ) {
                let copy = e.name.starts_with("Copy");
                let managed = matches!(args.first(), Some(Value::ByRef(_)));
                let address_ty = if managed {
                    byte_ref.clone()
                } else {
                    pointer.clone()
                };
                let params = if copy {
                    vec![address_ty.clone(), address_ty, uint.clone()]
                } else {
                    vec![address_ty, byte.clone(), uint.clone()]
                };
                if !self.unsafe_shape(e, args, 0, &params, &void) {
                    return Err(unsupported(e));
                }
                let count = args[2].as_i32()? as u32 as usize;
                let destination = self.prepare_memory_address(&args[0], &byte)?;
                self.validate_address_bytes(&destination, count)?;
                if Self::address_is_readonly(&destination) {
                    return Err(invalid("Unsafe write uses readonly reference").into());
                }
                let data = if copy {
                    let source = self.prepare_memory_address(&args[1], &byte)?;
                    self.address_read_bytes(&source, count)?
                } else {
                    let mut bytes = native_memory::buffer(count)?;
                    bytes.fill(args[1].as_i32()? as u8);
                    bytes
                };
                self.address_write_bytes(&destination, &data)?;
                return Ok(None);
            }
            if e.method_args.is_empty() {
                return Err(unsupported(e));
            }
            let ty = e.method_args[0].clone();
            let reference = self.compound_type(ty.clone(), CompoundTypeKind::ByRef)?;
            match e.name.as_str() {
                "AsPointer"
                    if self.unsafe_shape(
                        e,
                        args,
                        1,
                        std::slice::from_ref(&reference),
                        &pointer,
                    ) =>
                {
                    let Value::ByRef(address) = &args[0] else {
                        return Err(invalid("Unsafe.AsPointer requires reference").into());
                    };
                    Ok(Some(Value::NativeInt(
                        self.byref_to_native(address)? as isize
                    )))
                }
                "SizeOf" if self.unsafe_shape(e, args, 1, &[], &int) => {
                    let size = if self.type_contains_references(&ty, &mut HashSet::default())? {
                        if !self.is_value_type(&ty)? {
                            std::mem::size_of::<usize>()
                        } else {
                            return Err(unsupported(e));
                        }
                    } else {
                        self.reference_free_value_layout(&ty)?.size
                    };
                    Ok(Some(Value::I32(i32::try_from(size).map_err(|_| {
                        Error::ResourceLimit("managed size exceeds Int32".into())
                    })?)))
                }
                "NullRef" if self.unsafe_shape(e, args, 1, &[], &reference) => {
                    Ok(Some(Value::ByRef(ManagedByRef::Native {
                        address: 0,
                        element: ty.into(),
                        read_only: false,
                    })))
                }
                "IsNullRef"
                    if self.unsafe_shape(
                        e,
                        args,
                        1,
                        std::slice::from_ref(&reference),
                        &boolean,
                    ) =>
                {
                    let null = match &args[0] {
                        Value::ByRef(address) => matches!(address, ManagedByRef::Native { address: 0, .. }),
                        Value::NativeInt(address) => *address == 0,
                        Value::Null => true,
                        _ => return Err(invalid("IsNullRef requires byref").into()),
                    };
                    Ok(Some(Value::I32(i32::from(null))))
                }
                "As" if e.method_args.len() == 2 => {
                    let to = e.method_args[1].clone();
                    let result = self.compound_type(to.clone(), CompoundTypeKind::ByRef)?;
                    if !self.unsafe_shape(e, args, 2, std::slice::from_ref(&reference), &result) {
                        return Err(unsupported(e));
                    }
                    let Value::ByRef(address) = &args[0] else {
                        return Err(invalid("Unsafe.As requires byref").into());
                    };
                    Ok(Some(Value::ByRef(self.address_view(
                        address.clone(),
                        &ty,
                        &to,
                        0,
                        false,
                    )?)))
                }
                "As" if self.unsafe_shape(e, args, 1, &[TypeHandle::builtin(28)], &ty) => {
                    if self.is_value_type(&ty)? {
                        return Err(unsupported(e));
                    }
                    Ok(Some(args[0].clone()))
                }
                "AsRef"
                    if self.unsafe_shape(
                        e,
                        args,
                        1,
                        std::slice::from_ref(&reference),
                        &reference,
                    ) || self.unsafe_shape(
                        e,
                        args,
                        1,
                        std::slice::from_ref(&pointer),
                        &reference,
                    ) =>
                {
                    self.memory_view_layout(&ty)?;
                    let address = match &args[0] {
                        Value::ByRef(address) => self.writable_address(address.clone()),
                        Value::NativeInt(address) => ManagedByRef::Native {
                            address: *address as usize,
                            element: ty.into(),
                            read_only: false,
                        },
                        _ => return Err(invalid("Unsafe.AsRef address").into()),
                    };
                    Ok(Some(Value::ByRef(address)))
                }
                "Add" | "Subtract" | "AddByteOffset" | "SubtractByteOffset" => {
                    let is_pointer = matches!(args.first(), Some(Value::NativeInt(_)));
                    let first = if is_pointer {
                        pointer.clone()
                    } else {
                        reference.clone()
                    };
                    let valid =
                        [int.clone(), native.clone(), unative.clone()]
                            .iter()
                            .any(|offset| {
                                self.unsafe_shape(
                                    e,
                                    args,
                                    1,
                                    &[first.clone(), offset.clone()],
                                    &first,
                                )
                            });
                    if !valid {
                        return Err(unsupported(e));
                    }
                    let scale = if e.name.contains("ByteOffset") {
                        1
                    } else {
                        self.memory_view_size(&ty)?
                    };
                    let delta = integer(&args[1])?.wrapping_mul(scale as isize);
                    let delta = if e.name.starts_with("Subtract") {
                        delta.wrapping_neg()
                    } else {
                        delta
                    };
                    if let Value::NativeInt(address) = args[0] {
                        return Ok(Some(Value::NativeInt(address.wrapping_add(delta))));
                    }
                    let Value::ByRef(address) = &args[0] else {
                        return Err(invalid("Unsafe.Add address").into());
                    };
                    Ok(Some(Value::ByRef(self.address_view(
                        address.clone(),
                        &ty,
                        &ty,
                        delta,
                        false,
                    )?)))
                }
                "AreSame" | "ByteOffset" | "IsAddressLessThan" | "IsAddressGreaterThan" => {
                    let result = if e.name == "ByteOffset" {
                        &native
                    } else {
                        &boolean
                    };
                    if !self.unsafe_shape(e, args, 1, &[reference.clone(), reference], result) {
                        return Err(unsupported(e));
                    }
                    self.memory_view_layout(&ty)?;
                    let Value::ByRef(left) = &args[0] else {
                        return Err(invalid("Unsafe comparison left").into());
                    };
                    let Value::ByRef(right) = &args[1] else {
                        return Err(invalid("Unsafe comparison right").into());
                    };
                    let a = self.address_identity(left)?;
                    let b = self.address_identity(right)?;
                    if e.name == "AreSame" {
                        return Ok(Some(Value::I32(i32::from(a == b))));
                    }
                    if a.0 != b.0 {
                        return Err(Error::Unsupported(
                            "address ordering/difference between distinct managed allocations"
                                .into(),
                        )
                        .into());
                    }
                    Ok(Some(match e.name.as_str() {
                        "ByteOffset" => Value::NativeInt(b.1.wrapping_sub(a.1)),
                        "IsAddressLessThan" => {
                            Value::I32(i32::from((a.1 as usize) < (b.1 as usize)))
                        }
                        _ => Value::I32(i32::from((a.1 as usize) > (b.1 as usize))),
                    }))
                }
                "Read" | "ReadUnaligned" => {
                    if !self.unsafe_shape(e, args, 1, std::slice::from_ref(&pointer), &ty)
                        && !(e.name == "ReadUnaligned"
                            && self.unsafe_shape(e, args, 1, std::slice::from_ref(&byte_ref), &ty))
                    {
                        return Err(unsupported(e));
                    }
                    let source = if matches!(args[0], Value::ByRef(_)) {
                        &byte
                    } else {
                        &ty
                    };
                    let address = self.prepare_memory_address(&args[0], source)?;
                    let address = self.address_view(address, source, &ty, 0, false)?;
                    Ok(Some(self.read_byref(&address)?))
                }
                "Write" | "WriteUnaligned" => {
                    if !self.unsafe_shape(e, args, 1, &[pointer.clone(), ty.clone()], &void)
                        && !(e.name == "WriteUnaligned"
                            && self.unsafe_shape(e, args, 1, &[byte_ref, ty.clone()], &void))
                    {
                        return Err(unsupported(e));
                    }
                    let source = if matches!(args[0], Value::ByRef(_)) {
                        &byte
                    } else {
                        &ty
                    };
                    let address = self.prepare_memory_address(&args[0], source)?;
                    let address = self.address_view(address, source, &ty, 0, false)?;
                    self.write_byref(&address, args[1].clone())?;
                    Ok(None)
                }
                "Copy" => {
                    if self.unsafe_shape(e, args, 1, &[pointer.clone(), reference.clone()], &void) {
                        let value = self.deref(&args[1])?;
                        self.native_typed_write(args[0].as_native_int()? as usize, &ty, &value)?;
                    } else if self.unsafe_shape(e, args, 1, &[reference, pointer], &void) {
                        let value =
                            self.native_typed_read(args[1].as_native_int()? as usize, &ty)?;
                        let Value::ByRef(address) = &args[0] else {
                            return Err(invalid("Unsafe.Copy output").into());
                        };
                        self.write_byref(address, value)?;
                    } else {
                        return Err(unsupported(e));
                    }
                    Ok(None)
                }
                "SkipInit" if self.unsafe_shape(e, args, 1, &[reference], &void) => Ok(None),
                _ => Err(unsupported(e)),
            }
        })())
    }

    pub(crate) fn type_contains_references(
        &mut self,
        ty: &TypeHandle,
        seen: &mut HashSet<TypeHandle>,
    ) -> Result<bool> {
        if matches!(
            self.compound_elements.get(ty),
            Some((_, CompoundTypeKind::Pointer))
        ) {
            return Ok(false);
        }
        if !self.is_value_type(ty)? {
            return Ok(true);
        }
        if self.enum_storage_type(ty)?.is_some() {
            return Ok(false);
        }
        if ty.is_builtin() {
            return Ok(self.reference_free_value_layout(ty).is_err());
        }
        if !seen.insert(ty.clone()) {
            return Err(Error::TypeLoad("recursive value layout".into()));
        }
        let fields = self
            .assembly(ty.assembly)?
            .type_def(ty.token)?
            .fields
            .clone();
        for token in fields {
            let field = self.assembly(ty.assembly)?.field(token)?.clone();
            if field.flags & 0x10 != 0 {
                continue;
            }
            let field_type = self.resolve_sig(ty.assembly, &field.ty, &ty.generic_args, &[])?;
            if self.type_contains_references(&field_type, seen)? {
                seen.remove(ty);
                return Ok(true);
            }
        }
        seen.remove(ty);
        Ok(false)
    }
}
