//! A budgeted, typed stack machine for heap-owned DynamicMethod bodies.
//! Operands retain their real reflection identity, including generic context.
use super::*;
use crate::runtime::numeric;

fn pop(stack: &mut Vec<Value>) -> VmResult<Value> {
    stack.pop().ok_or_else(|| invalid_il().into())
}
fn address(value: Value) -> VmResult<ManagedByRef> {
    match value {
        Value::ByRef(value) => Ok(value),
        _ => Err(invalid_il().into()),
    }
}
fn index(value: Value) -> VmResult<usize> {
    match value {
        Value::I32(value) => Ok(value as u32 as usize),
        Value::NativeInt(value) => Ok(value as usize),
        _ => Err(invalid_il().into()),
    }
}
fn truth(value: Value) -> VmResult<bool> {
    match value {
        Value::I32(value) => Ok(value != 0),
        Value::I64(value) => Ok(value != 0),
        Value::NativeInt(value) => Ok(value != 0),
        Value::Null => Ok(false),
        Value::Object(_) | Value::ByRef(_) | Value::MethodPtr(_) => Ok(true),
        _ => Err(invalid_il().into()),
    }
}
fn comes_from(address: &ManagedByRef, cells: &HashSet<ObjectRef>) -> bool {
    match address {
        ManagedByRef::ArrayElement { array, .. } => cells.contains(array),
        ManagedByRef::StructField { parent, .. } => comes_from(parent, cells),
        ManagedByRef::Reinterpreted(view) => { let Reinterpreted { base, .. } = &**view; comes_from(base, cells) },
        ManagedByRef::MemoryView(view) => { let MemoryView { owner, .. } = &**view; cells.contains(owner) },
        _ => false,
    }
}

#[derive(Clone)]
pub(crate) struct EmitMachine {
    pub(in crate::runtime::reflection_completion) method: Value,
    pub(in crate::runtime::reflection_completion) frame: Value,
    pub(in crate::runtime::reflection_completion) code: Vec<Value>,
    pub(in crate::runtime::reflection_completion) labels: Vec<Value>,
    pub(in crate::runtime::reflection_completion) types: Vec<TypeHandle>,
    pub(in crate::runtime::reflection_completion) argument_count: usize,
    pub(in crate::runtime::reflection_completion) local_count: usize,
    pub(in crate::runtime::reflection_completion) initialized: Vec<bool>,
    pub(in crate::runtime::reflection_completion) direct: Vec<bool>,
    pub(in crate::runtime::reflection_completion) owned_cells: HashSet<ObjectRef>,
    pub(in crate::runtime::reflection_completion) returned: TypeHandle,
    pub(in crate::runtime::reflection_completion) clauses: Vec<super::exception_builder::Clause>,
    pub(in crate::runtime::reflection_completion) handler_scope: u64,
}

impl EmitMachine {
    pub(in crate::runtime::reflection_completion) fn exception_roots(&self, roots: &mut Vec<Value>) {
        roots.extend([self.method.clone(), self.frame.clone()]);
        roots.extend(self.code.iter().cloned());
        roots.extend(self.labels.iter().cloned());
        roots.extend(self.owned_cells.iter().copied().map(Value::Object));
    }
}

pub(super) struct EmitCursor {
    pub(super) pc: usize,
    pub(super) stack: Vec<Value>,
    pub(super) exception: Option<ObjectRef>,
}

pub(super) enum EmitStep {
    Continue,
    Return(Option<Value>),
    Leave(usize),
    EndFinally,
    EndFilter(bool),
}

impl Runtime {
    fn emit_memory_opcode_type(&mut self, opcode: u16, ty: &TypeHandle) -> VmResult<()> {
        let storage = self.enum_storage_type(ty)?.unwrap_or_else(|| ty.clone());
        let valid = match opcode {
            0x46 | 0x47 | 0x52 | 0x90 | 0x91 | 0x9c => {
                storage.is_builtin() && matches!(storage.token, 2 | 4 | 5)
            }
            0x48 | 0x49 | 0x53 | 0x92 | 0x93 | 0x9d => {
                storage.is_builtin() && matches!(storage.token, 3 | 6 | 7)
            }
            0x4a | 0x4b | 0x54 | 0x94 | 0x95 | 0x9e => {
                storage.is_builtin() && matches!(storage.token, 8 | 9)
            }
            0x4c | 0x55 | 0x96 | 0x9f => storage.is_builtin() && matches!(storage.token, 10 | 11),
            0x4d | 0xdf | 0x97 | 0x9b => storage.is_builtin() && matches!(storage.token, 24 | 25),
            0x4e | 0x56 | 0x98 | 0xa0 => storage == TypeHandle::builtin(12),
            0x4f | 0x57 | 0x99 | 0xa1 => storage == TypeHandle::builtin(13),
            0x50 | 0x51 | 0x9a | 0xa2 => !self.is_value_type(ty)?,
            _ => true,
        };
        if !valid {
            return Err(Error::Unsupported(
                "emitted scalar memory opcode reinterprets an incompatible storage type".into(),
            )
            .into());
        }
        Ok(())
    }

    fn emit_stack_value(&mut self, value: Value, ty: &TypeHandle) -> VmResult<Value> {
        if let Value::Token(token) = &value {
            let name = match token {
                RuntimeToken::Type(_) => "System.RuntimeTypeHandle",
                RuntimeToken::Method(_) => "System.RuntimeMethodHandle",
                RuntimeToken::Field(_) => "System.RuntimeFieldHandle",
            };
            if *ty == self.builtin_type(name) {
                return Ok(value);
            }
            return Err(invalid_il().into());
        }
        if let Some((element, CompoundTypeKind::ByRef)) = self.compound_elements.get(ty).cloned() {
            let Value::ByRef(reference) = &value else {
                return Err(invalid_il().into());
            };
            if self.address_element_type(reference)? != element {
                return Err(invalid_il().into());
            }
            self.read_byref(reference)?;
            return Ok(value);
        }
        let storage = self.enum_storage_type(ty)?.unwrap_or_else(|| ty.clone());
        let value = match (&value, storage.token, storage.is_builtin()) {
            (Value::I32(_), 2 | 5, true) => numeric::convert(0xd2, value)?,
            (Value::I32(_), 4, true) => numeric::convert(0x67, value)?,
            (Value::I32(_), 6, true) => numeric::convert(0x68, value)?,
            (Value::I32(_), 3 | 7, true) => numeric::convert(0xd1, value)?,
            (Value::F32(_) | Value::F64(_), 12, true) => numeric::convert(0x6b, value)?,
            (Value::F32(_) | Value::F64(_), 13, true) => numeric::convert(0x6c, value)?,
            _ => value,
        };
        if !self.value_fits(&value, ty)? {
            return Err(invalid_il().into());
        }
        Ok(value)
    }

    fn emit_access(
        &mut self,
        method: &Value,
        declaring: &TypeHandle,
        flags: u16,
        field_member: bool,
    ) -> VmResult<()> {
        if self.emit_get(method, SKIP)?.as_i32()? != 0 {
            return Ok(());
        }
        let owner = self.emit_get(method, OWNER)?;
        let owner = if matches!(owner, Value::Null) {
            None
        } else {
            Some(self.reflected_type(&owner)?)
        };
        let access = flags & 7;
        let same_type = owner.as_ref() == Some(declaring);
        let same_assembly = owner
            .as_ref()
            .is_some_and(|ty| ty.assembly == declaring.assembly);
        let family = if let Some(owner) = &owner {
            self.type_assignable(owner, declaring)?
        } else {
            false
        };
        let accessible = match access {
            6 => true,
            1 => same_type,
            2 => family && same_assembly,
            3 => same_assembly,
            4 => family,
            5 => family || same_assembly,
            _ => false,
        };
        if !accessible {
            return Err(managed(
                if field_member {
                    "System.FieldAccessException"
                } else {
                    "System.MethodAccessException"
                },
                "emitted member is not accessible in this owner context",
            )
            .into());
        }
        Ok(())
    }

    fn emit_call_instruction(
        &mut self,
        dynamic: &Value,
        member: &Value,
        opcode: u16,
        stack: &mut Vec<Value>,
    ) -> VmResult<()> {
        if self.emit_is_method(member) {
            if opcode != 0x28 {
                return Err(invalid_il().into());
            }
            let (parameters, _) = self.emit_signature(member)?;
            if stack.len() < parameters.len() {
                return Err(invalid_il().into());
            }
            let values = stack.split_off(stack.len() - parameters.len());
            if let Some(value) = self.emit_execute(member, &values)? {
                stack.push(value);
            }
            return Ok(());
        }
        let method = self.reflection_member_method(member)?;
        self.validate_method_constraints(&method)?;
        let definition = self.reflection_method_definition(&method)?;
        let owner = self.reflection_method_owner(&method, &definition);
        self.emit_access(dynamic, &owner, definition.flags, false)?;
        let signature = &definition.signature;
        if signature.calling_convention != 0 || signature.sentinel.is_some() {
            return Err(Error::Unsupported("emitted varargs invocation".into()).into());
        }
        let count = signature.params.len();
        let new_object = opcode == 0x73;
        let receiver_count = usize::from(signature.has_this && !new_object);
        if stack.len() < count + receiver_count {
            return Err(invalid_il().into());
        }
        if new_object && (definition.name != ".ctor" || !signature.has_this) {
            return Err(invalid_il().into());
        }
        let mut values = stack.split_off(stack.len() - count);
        for (value, signature) in values.iter_mut().zip(&signature.params) {
            let ty = self.resolve_sig(
                method.assembly,
                signature,
                &method.type_args,
                &method.method_args,
            )?;
            *value = self.emit_stack_value(value.clone(), &ty)?;
        }
        let mut target = self.reflection_call_target(&method, &definition);
        let mut constructed = None;
        self.transient_roots.extend(values.iter().cloned());
        if new_object {
            self.ensure_method_initialized(&owner, &definition)?;
            if self.is_value_type(&owner)? {
                let initial = self.default_value(&owner)?;
                let array = self.make_array(owner.clone(), vec![initial])?;
                let address = ManagedByRef::ArrayElement { array, index: 0 };
                self.transient_roots.push(Value::ByRef(address.clone()));
                values.insert(0, Value::ByRef(address.clone()));
                constructed = Some(Value::ByRef(address));
            } else {
                let object = Value::Object(self.new_object(&owner)?);
                self.transient_roots.push(object.clone());
                values.insert(0, object.clone());
                constructed = Some(object);
            }
        } else if signature.has_this {
            let receiver = pop(stack)?;
            if opcode == 0x6f && matches!(receiver, Value::Null) {
                return Err(managed(
                    "System.NullReferenceException",
                    "null emitted callvirt receiver",
                )
                .into());
            }
            if self.is_value_type(&owner)? {
                let Value::ByRef(reference) = &receiver else {
                    return Err(invalid_il().into());
                };
                if self.address_element_type(reference)? != owner {
                    return Err(invalid_il().into());
                }
            } else if !self.assignable(&receiver, &owner)? {
                return Err(invalid_il().into());
            }
            if opcode == 0x6f {
                target = self.virtual_target(target, &receiver)?;
            }
            values.insert(0, receiver);
        } else {
            if opcode == 0x6f {
                return Err(invalid_il().into());
            }
        }
        self.transient_roots.extend(values.iter().cloned());
        let result = self.invoke_target(target, values)?;
        if let Some(value) = constructed {
            stack.push(if let Value::ByRef(address) = value {
                self.read_byref(&address)?
            } else {
                value
            });
        } else if let Some(value) = result {
            stack.push(value);
        }
        Ok(())
    }

    fn emit_field_instruction(
        &mut self,
        method: &Value,
        member: &Value,
        opcode: u16,
        stack: &mut Vec<Value>,
    ) -> VmResult<()> {
        let RuntimeToken::Field(handle) = self.reflected_token(member)? else {
            return Err(invalid_il().into());
        };
        let definition = self.assembly(handle.assembly)?.field(handle.token)?.clone();
        self.emit_access(method, &handle.owner, definition.flags, true)?;
        let ty = self.resolve_sig(
            handle.assembly,
            &definition.ty,
            &handle.owner.generic_args,
            &[],
        )?;
        let is_static = definition.flags & 0x10 != 0;
        if is_static != matches!(opcode, 0x7e..=0x80) {
            return Err(invalid_il().into());
        }
        if definition.flags & 0x40 != 0 {
            return Err(managed(
                "System.NotSupportedException",
                "literal field does not have a runtime storage slot",
            )
            .into());
        }
        let value = if matches!(opcode, 0x7d | 0x80) {
            Some(self.emit_stack_value(pop(stack)?, &ty)?)
        } else {
            None
        };
        let address = if is_static {
            self.static_field_address(&handle)?
        } else {
            match pop(stack)? {
                Value::Object(object) => {
                    if !self.assignable(&Value::Object(object), &handle.owner)? {
                        return Err(invalid_il().into());
                    }
                    ManagedByRef::Field {
                        object,
                        field: handle,
                    }
                }
                Value::ByRef(parent) => {
                    if self.address_element_type(&parent)? != handle.owner {
                        return Err(invalid_il().into());
                    }
                    ManagedByRef::StructField {
                        parent: Box::new(parent),
                        field: handle,
                    }
                }
                Value::Struct(value) if opcode == 0x7b => {
                    if value.ty != handle.owner {
                        return Err(invalid_il().into());
                    }
                    stack.push(value.fields.get(&handle).cloned().ok_or_else(invalid_il)?);
                    return Ok(());
                }
                Value::Null => {
                    return Err(managed(
                        "System.NullReferenceException",
                        "null emitted field receiver",
                    )
                    .into())
                }
                _ => return Err(invalid_il().into()),
            }
        };
        if let Some(value) = value {
            self.write_byref(&address, value)?;
        } else if matches!(opcode, 0x7c | 0x7f) {
            self.read_byref(&address)?;
            stack.push(Value::ByRef(address));
        } else {
            stack.push(self.read_byref(&address)?);
        }
        Ok(())
    }

    fn emit_array_instruction(
        &mut self,
        opcode: u16,
        operand: &Value,
        stack: &mut Vec<Value>,
    ) -> VmResult<()> {
        if opcode == 0x8d {
            let element = self.emit_type(operand, "elementType", false)?;
            let length = index(pop(stack)?)?;
            if length > i32::MAX as usize {
                return Err(managed("System.OverflowException", "emitted array length").into());
            }
            let initial = self.default_value(&element)?;
            self.heap
                .check_array_allocation_for_type(&element, length, 1, &initial)?;
            self.emit_work(length)?;
            let mut values = Vec::new();
            values
                .try_reserve_exact(length)
                .map_err(|_| managed("System.OutOfMemoryException", "emitted array storage"))?;
            values.resize(length, initial);
            stack.push(Value::Object(self.make_array(element, values)?));
            return Ok(());
        }
        if opcode == 0x8e {
            let array = pop(stack)?.as_object()?;
            let ObjectData::Array { elements, .. } = self.heap.get(array)? else {
                return Err(invalid_il().into());
            };
            stack.push(Value::NativeInt(elements.len() as isize));
            return Ok(());
        }
        let store = matches!(opcode, 0x9b..=0xa2 | 0xa4);
        let value = if store { Some(pop(stack)?) } else { None };
        let index = index(pop(stack)?)?;
        let array = pop(stack)?.as_object()?;
        let (element, count, rank, lower) = match self.heap.get(array)? {
            ObjectData::Array {
                element_type,
                elements,
                lengths,
                lower_bounds,
            } => (
                element_type.clone(),
                elements.len(),
                lengths.len(),
                lower_bounds[0],
            ),
            _ => return Err(invalid_il().into()),
        };
        if rank != 1 || lower != 0 {
            return Err(invalid_il().into());
        }
        if index >= count {
            return Err(managed(
                "System.IndexOutOfRangeException",
                "emitted array index outside bounds",
            )
            .into());
        }
        self.emit_memory_opcode_type(opcode, &element)?;
        if matches!(opcode, 0x8f | 0xa3 | 0xa4) {
            let requested = self.emit_type(operand, "elementType", false)?;
            let compatible = requested == element
                || opcode != 0x8f
                    && !self.is_value_type(&requested)?
                    && !self.is_value_type(&element)?
                    && self.type_assignable(&element, &requested)?;
            if !compatible {
                return Err(managed(
                    "System.ArrayTypeMismatchException",
                    "emitted typed array access mismatch",
                )
                .into());
            }
        }
        let address = ManagedByRef::ArrayElement { array, index };
        if let Some(value) = value {
            if opcode == 0xa2 && !self.assignable(&value, &element)? {
                return Err(managed(
                    "System.ArrayTypeMismatchException",
                    "emitted array reference store mismatch",
                )
                .into());
            }
            let value = self.emit_stack_value(value, &element)?;
            self.write_byref(&address, value)?;
        } else if opcode == 0x8f {
            stack.push(Value::ByRef(address));
        } else {
            let value = self.read_byref(&address)?;
            let conversion = match opcode {
                0x90 => Some(0x67),
                0x91 => Some(0xd2),
                0x92 => Some(0x68),
                0x93 => Some(0xd1),
                0x94 | 0x95 => Some(0x69),
                0x96 => Some(0x6a),
                0x97 => Some(0xd3),
                0x98 => Some(0x6b),
                0x99 => Some(0x6c),
                _ => None,
            };
            stack.push(if let Some(conversion) = conversion {
                numeric::convert(conversion, value)?
            } else {
                value
            });
        }
        Ok(())
    }

    pub(super) fn emit_execute(
        &mut self,
        method: &Value,
        values: &[Value],
    ) -> VmResult<Option<Value>> {
        let depth = self.reflection_interpreted_enter()?;
        let mark = self.transient_roots.len();
        self.transient_roots.push(method.clone());
        self.transient_roots.extend_from_slice(values);
        let result = self.emit_execute_inner(method, values);
        self.transient_roots.truncate(mark);
        self.reflection_interpreted_exit(depth);
        result
    }

    fn emit_execute_inner(&mut self, method: &Value, values: &[Value]) -> VmResult<Option<Value>> {
        let body = self.emit_freeze(method)?;
        self.transient_roots.push(body.clone());
        let code = self.array_elements(&self.emit_get(&body, CODE)?)?;
        let clauses = self.emit_exception_clauses(&body, code.len())?;
        let labels = self.array_elements(&self.emit_get(&body, LABELS)?)?;
        let locals = self.array_elements(&self.emit_get(&body, LOCALS)?)?;
        let (arguments, returned) = self.emit_signature(method)?;
        if values.len() != arguments.len() {
            return Err(invalid_il().into());
        }
        for ty in arguments.iter().chain(std::iter::once(&returned)) {
            if self.reflection_contains_generic_parameters(ty)?
                || self.generic_type_is_byref_like(ty)?
                || matches!(
                    self.compound_elements.get(ty),
                    Some((_, CompoundTypeKind::Pointer))
                )
            {
                return Err(Error::Unsupported(
                    "execution of an open, byref-like or unmanaged-pointer dynamic signature"
                        .into(),
                )
                .into());
            }
        }
        let mut types = arguments;
        let argument_count = types.len();
        for local in &locals {
            let Value::Token(RuntimeToken::Type(ty)) = self.emit_get(local, LOCAL_TYPE_FIELD)?
            else {
                return Err(invalid_il().into());
            };
            types.push(std::sync::Arc::unwrap_or_clone(ty));
        }
        let init = self.emit_get(&body, INIT_LOCALS)?.as_i32()? != 0;
        let mut initialized = vec![true; argument_count];
        initialized.resize(types.len(), init);
        let mut direct = Vec::new();
        let mut fields = Vec::new();
        let mut owned_cells = HashSet::default();
        for (index, ty) in types.iter().enumerate() {
            let byref = matches!(
                self.compound_elements.get(ty),
                Some((_, CompoundTypeKind::ByRef))
            );
            let value = if let Some(value) = values.get(index) {
                self.emit_stack_value(value.clone(), ty)?
            } else if byref {
                Value::Null
            } else {
                self.default_value(ty)?
            };
            let value = if byref {
                value
            } else {
                let array = self.make_array(ty.clone(), vec![value])?;
                owned_cells.insert(array);
                Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 })
            };
            self.transient_roots.push(value.clone());
            direct.push(byref);
            fields.push((ARGUMENT_BASE + index as u32, value));
        }
        let frame = self.emit_object("UnityClr.EmittedFrame", fields)?;
        self.transient_roots.push(frame.clone());
        let mut machine = EmitMachine {
            method: method.clone(),
            frame,
            code,
            labels,
            types,
            argument_count,
            local_count: locals.len(),
            initialized,
            direct,
            owned_cells,
            returned,
            clauses,
            handler_scope: 0,
        };
        self.emit_run_main(&mut machine)
    }

    pub(super) fn emit_step(
        &mut self,
        machine: &mut EmitMachine,
        cursor: &mut EmitCursor,
    ) -> VmResult<EmitStep> {
        let EmitMachine {
            method,
            frame,
            code,
            labels,
            types,
            argument_count,
            local_count,
            initialized,
            direct,
            owned_cells,
            returned,
            ..
        } = machine;
        let EmitCursor {
            pc,
            stack,
            exception,
        } = cursor;
        let destination = |vm: &Runtime, operand: &Value| -> VmResult<usize> {
            let label = vm.emit_record(operand, LABEL_TYPE, INDEX)? as usize;
            let at = labels.get(label).ok_or_else(invalid_il)?.as_i32()?;
            if at < 0 || at as usize >= code.len() {
                return Err(invalid_il().into());
            }
            Ok(at as usize)
        };
        if stack.len() > u16::MAX as usize {
            return Err(Error::ResourceLimit("emitted evaluation stack limit".into()).into());
        }
        let instruction = code.get(*pc).ok_or_else(invalid_il)?;
        let opcode = self.emit_get(instruction, INSTRUCTION)?.as_i32()? as u16;
        let operand = self.emit_get(instruction, OPERAND)?;
        *pc += 1;
        match opcode {
            0x00 | 0x01 => {}
            0x02..=0x13 | 0xfe09..=0xfe0e => {
                let (local, operation, number) = match opcode {
                    0x02..=0x05 => (false, 0, usize::from(opcode - 0x02)),
                    0x06..=0x09 => (true, 0, usize::from(opcode - 0x06)),
                    0x0a..=0x0d => (true, 2, usize::from(opcode - 0x0a)),
                    0x0e | 0xfe09 => (false, 0, operand.as_i32()? as usize),
                    0x0f | 0xfe0a => (false, 1, operand.as_i32()? as usize),
                    0x10 | 0xfe0b => (false, 2, operand.as_i32()? as usize),
                    0x11 | 0xfe0c => (true, 0, operand.as_i32()? as usize),
                    0x12 | 0xfe0d => (true, 1, operand.as_i32()? as usize),
                    _ => (true, 2, operand.as_i32()? as usize),
                };
                if number >= if local { *local_count } else { *argument_count } {
                    return Err(invalid_il().into());
                }
                let slot = number + if local { *argument_count } else { 0 };
                let value = self.emit_get(&frame, ARGUMENT_BASE + slot as u32)?;
                if operation == 2 {
                    let value = self.emit_stack_value(pop(stack)?, &types[slot])?;
                    if direct[slot] {
                        self.emit_set(&frame, ARGUMENT_BASE + slot as u32, value)?;
                    } else {
                        self.write_byref(
                            &address(self.emit_get(&frame, ARGUMENT_BASE + slot as u32)?)?,
                            value,
                        )?;
                    }
                    initialized[slot] = true;
                } else {
                    if !initialized[slot] {
                        return Err(Error::Unsupported(
                            "read/address of an uninitialized emitted local".into(),
                        )
                        .into());
                    }
                    if operation == 1 {
                        if direct[slot] {
                            return Err(Error::Unsupported(
                                "address of an emitted managed-reference slot".into(),
                            )
                            .into());
                        }
                        stack.push(value);
                    } else {
                        stack.push(if direct[slot] {
                            value
                        } else {
                            self.read_byref(&address(value)?)?
                        });
                    }
                }
            }
            0x14 => stack.push(Value::Null),
            0x15..=0x1e => stack.push(Value::I32(i32::from(opcode) - 0x16)),
            0x1f => stack.push(Value::I32(operand.as_i32()? as i8 as i32)),
            0x20 => stack.push(Value::I32(operand.as_i32()?)),
            0x21 => stack.push(Value::I64(operand.as_i64()?)),
            0x22 => stack.push(numeric::convert(0x6b, operand)?),
            0x23 => stack.push(numeric::convert(0x6c, operand)?),
            0x25 => stack.push(stack.last().cloned().ok_or_else(invalid_il)?),
            0x26 => {
                pop(stack)?;
            }
            0x28 | 0x6f | 0x73 => self.emit_call_instruction(method, &operand, opcode, stack)?,
            0x2a => {
                let result = if *returned == TypeHandle::builtin(1) {
                    None
                } else {
                    Some(self.emit_stack_value(pop(stack)?, &returned)?)
                };
                if !stack.is_empty() {
                    return Err(invalid_il().into());
                }
                if let Some(Value::ByRef(reference)) = &result {
                    if comes_from(reference, &owned_cells) {
                        return Err(Error::Unsupported(
                            "return of a reference to an emitted stack cell".into(),
                        )
                        .into());
                    }
                }
                return Ok(EmitStep::Return(result));
            }
            0x2b..=0x44 => {
                let kind = if opcode <= 0x37 {
                    opcode - 0x2b
                } else {
                    opcode - 0x38
                };
                let take = match kind {
                    0 => true,
                    1 => !truth(pop(stack)?)?,
                    2 => truth(pop(stack)?)?,
                    _ => {
                        let right = pop(stack)?;
                        let left = pop(stack)?;
                        match kind {
                            3 => numeric::compare(0xfe01, &left, &right)?,
                            4 => {
                                numeric::compare(0xfe01, &left, &right)?
                                    || numeric::compare(0xfe02, &left, &right)?
                            }
                            5 => numeric::compare(0xfe02, &left, &right)?,
                            6 => {
                                numeric::compare(0xfe01, &left, &right)?
                                    || numeric::compare(0xfe04, &left, &right)?
                            }
                            7 => numeric::compare(0xfe04, &left, &right)?,
                            8 => !numeric::compare(0xfe01, &left, &right)?,
                            9 => {
                                numeric::compare(0xfe01, &left, &right)?
                                    || numeric::compare(0xfe03, &left, &right)?
                            }
                            10 => numeric::compare(0xfe03, &left, &right)?,
                            11 => {
                                numeric::compare(0xfe01, &left, &right)?
                                    || numeric::compare(0xfe05, &left, &right)?
                            }
                            12 => numeric::compare(0xfe05, &left, &right)?,
                            _ => unreachable!(),
                        }
                    }
                };
                if take {
                    *pc = destination(self, &operand)?;
                }
            }
            0x45 => {
                let selected = pop(stack)?.as_i32()? as u32 as usize;
                let labels = self.array_elements(&operand)?;
                if let Some(label) = labels.get(selected) {
                    *pc = destination(self, label)?;
                }
            }
            0x46..=0x50 | 0x71 => {
                let reference = address(pop(stack)?)?;
                let storage = self.address_element_type(&reference)?;
                self.emit_memory_opcode_type(opcode, &storage)?;
                let value = self.read_byref(&reference)?;
                let conversion = match opcode {
                    0x46 => Some(0x67),
                    0x47 => Some(0xd2),
                    0x48 => Some(0x68),
                    0x49 => Some(0xd1),
                    0x4a | 0x4b => Some(0x69),
                    0x4c => Some(0x6a),
                    0x4d => Some(0xd3),
                    0x4e => Some(0x6b),
                    0x4f => Some(0x6c),
                    _ => None,
                };
                if opcode == 0x71 {
                    let ty = self.emit_type(&operand, "type", false)?;
                    if self.address_element_type(&reference)? != ty {
                        return Err(invalid_il().into());
                    }
                }
                stack.push(if let Some(conversion) = conversion {
                    numeric::convert(conversion, value)?
                } else {
                    value
                });
            }
            0x51..=0x57 | 0x81 | 0xdf => {
                let value = pop(stack)?;
                let reference = address(pop(stack)?)?;
                let ty = self.address_element_type(&reference)?;
                self.emit_memory_opcode_type(opcode, &ty)?;
                if opcode == 0x81 && ty != self.emit_type(&operand, "type", false)? {
                    return Err(invalid_il().into());
                }
                let value = self.emit_stack_value(value, &ty)?;
                self.write_byref(&reference, value)?;
            }
            0x58..=0x64 | 0xd6..=0xdb => {
                let right = pop(stack)?;
                let left = pop(stack)?;
                stack.push(numeric::binary(opcode, left, right)?);
            }
            0x65 | 0x66 => {
                let value = pop(stack)?;
                stack.push(numeric::unary(opcode, value)?);
            }
            0x67..=0x6e | 0x76 | 0x82..=0x8b | 0xb3..=0xba | 0xd1..=0xd5 | 0xe0 => {
                let value = pop(stack)?;
                stack.push(numeric::convert(opcode, value)?);
            }
            0x70 => {
                let ty = self.emit_type(&operand, "type", false)?;
                let source = address(pop(stack)?)?;
                let target = address(pop(stack)?)?;
                if self.address_element_type(&source)? != ty
                    || self.address_element_type(&target)? != ty
                {
                    return Err(invalid_il().into());
                }
                self.write_byref(&target, self.read_byref(&source)?)?;
            }
            0x72 => {
                self.string_value(&operand)?;
                stack.push(operand);
            }
            0x74 | 0x75 => {
                let ty = self.emit_type(&operand, "type", false)?;
                let value = pop(stack)?;
                if matches!(value, Value::Null) || self.assignable(&value, &ty)? {
                    stack.push(value);
                } else if opcode == 0x75 {
                    stack.push(Value::Null);
                } else {
                    return Err(managed(
                        "System.InvalidCastException",
                        "emitted castclass target mismatch",
                    )
                    .into());
                }
            }
            0x79 => {
                let ty = self.emit_type(&operand, "type", false)?;
                let object = pop(stack)?.as_object()?;
                match self.heap.get(object)? {
                    ObjectData::Boxed { ty: actual, .. } if *actual == ty => {
                        stack.push(Value::ByRef(ManagedByRef::Boxed(object)))
                    }
                    _ => {
                        return Err(managed(
                            "System.InvalidCastException",
                            "emitted unbox target mismatch",
                        )
                        .into())
                    }
                }
            }
            0x7a => {
                let value = pop(stack)?;
                let exception = value.as_object()?;
                let ty = self.builtin_type("System.Exception");
                if !self.assignable(&value, &ty)? {
                    return Err(invalid_il().into());
                }
                return Err(Trap::Exception(exception));
            }
            0x7b..=0x80 => self.emit_field_instruction(method, &operand, opcode, stack)?,
            0x8c => {
                let ty = self.emit_type(&operand, "type", false)?;
                let value = self.emit_stack_value(pop(stack)?, &ty)?;
                stack.push(self.box_for_type(value, &ty)?);
            }
            0x8d..=0xa4 => self.emit_array_instruction(opcode, &operand, stack)?,
            0xa5 => {
                let ty = self.emit_type(&operand, "type", false)?;
                let value = pop(stack)?;
                if matches!(value, Value::Null)
                    && self.is_value_type(&ty)?
                    && self.nullable_inner(&ty)?.is_none()
                {
                    return Err(managed(
                        "System.NullReferenceException",
                        "null emitted unbox.any value",
                    )
                    .into());
                }
                if !self.is_value_type(&ty)? && !self.assignable(&value, &ty)? {
                    return Err(managed(
                        "System.InvalidCastException",
                        "emitted unbox.any target mismatch",
                    )
                    .into());
                }
                stack.push(self.unbox_for_type(value, &ty)?);
            }
            0xc3 => {
                let value = pop(stack)?;
                if matches!(&value, Value::F32(n) if !n.is_finite())
                    || matches!(&value, Value::F64(n) if !n.is_finite())
                {
                    return Err(
                        managed("System.ArithmeticException", "non-finite emitted value").into(),
                    );
                }
                stack.push(value);
            }
            0xd0 => {
                stack.push(Value::Token(self.reflected_token(&operand)?));
            }
            0xfe01..=0xfe05 => {
                let right = pop(stack)?;
                let left = pop(stack)?;
                stack.push(Value::I32(i32::from(numeric::compare(
                    opcode, &left, &right,
                )?)));
            }
            0xfe15 => {
                let ty = self.emit_type(&operand, "type", false)?;
                let reference = address(pop(stack)?)?;
                if self.address_element_type(&reference)? != ty {
                    return Err(invalid_il().into());
                }
                let initial = self.default_value(&ty)?;
                self.write_byref(&reference, initial)?;
            }
            0xdd | 0xde => {
                stack.clear();
                return Ok(EmitStep::Leave(destination(self, &operand)?));
            }
            0xdc => {
                if !stack.is_empty() {
                    return Err(invalid_il().into());
                }
                return Ok(EmitStep::EndFinally);
            }
            0xfe11 => {
                let accepted = pop(stack)?.as_i32()? != 0;
                if !stack.is_empty() {
                    return Err(invalid_il().into());
                }
                return Ok(EmitStep::EndFilter(accepted));
            }
            0xfe1a => return Err(Trap::Exception(exception.ok_or_else(invalid_il)?)),
            0xfe1c => {
                let ty = self.emit_type(&operand, "type", false)?;
                stack.push(Value::I32(crate::runtime::interpreter::managed_size::of(
                    self, &ty,
                )?));
            }
            _ => return Err(Error::Unsupported(format!("dynamic IL opcode {opcode:04x}")).into()),
        }

        Ok(EmitStep::Continue)
    }
}
