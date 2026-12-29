//! Dynamic methods retain their typed IL, operands, locals and branch targets
//! in the managed heap. Creating a delegate freezes an executable snapshot;
//! no process-global registry extends the lifetime of a generated method.
use super::*;
mod builders;
mod exception_builder;
mod exceptions;
pub(super) mod execute;
use exception_builder::{OPEN_REGIONS, REGIONS};
mod invoke;
mod opcodes_dev25;
#[cfg(test)]
mod tests_dev25;
use opcodes_dev25::{by_code, by_field, OpCodeRecord};

const DYNAMIC: &str = "System.Reflection.Emit.DynamicMethod";
const GENERATOR: &str = "System.Reflection.Emit.ILGenerator";
const OPCODE: &str = "System.Reflection.Emit.OpCode";
const LABEL_TYPE: &str = "System.Reflection.Emit.Label";
const LOCAL_TYPE: &str = "System.Reflection.Emit.LocalBuilder";
const INTERNAL: &str = "UnityClr.EmittedDelegate";
const DELEGATE_TOKEN: u32 = 0xfd25_0002;
const NAME: u32 = 0xf725_0001;
const RETURNED: u32 = 0xf725_0002;
const PARAMETERS: u32 = 0xf725_0003;
const OWNER: u32 = 0xf725_0004;
const SKIP: u32 = 0xf725_0005;
const CODE: u32 = 0xf725_0006;
const LOCALS: u32 = 0xf725_0007;
const LABELS: u32 = 0xf725_0008;
const IL_GENERATOR: u32 = 0xf725_0009;
const FROZEN: u32 = 0xf725_000a;
const INIT_LOCALS: u32 = 0xf725_000b;
const METHOD: u32 = 0xf725_000c;
const INSTRUCTION: u32 = 0xf725_000d;
const OPERAND: u32 = 0xf725_000e;
const OFFSET: u32 = 0xf725_000f;
const INDEX: u32 = 0xf725_0010;
const FLAGS: u32 = 0xf725_0011;
const LOCAL_TYPE_FIELD: u32 = 0xf725_0012;
const FIRST: u32 = 0xf725_0013;
const CLOSED: u32 = 0xf725_0014;
const CACHE: u32 = 0xf725_0015;
const DELEGATE_TYPE: u32 = 0xf725_0016;
const PARAMETER_INFOS: u32 = 0xf725_0017;
const ARGUMENT_BASE: u32 = 0xf727_0000;

fn emit_unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "Reflection.Emit member/signature {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn invalid_il() -> Error {
    managed(
        "System.InvalidProgramException",
        "invalid emitted method body",
    )
}

impl Runtime {
    fn emit_work(&mut self, amount: usize) -> VmResult<()> {
        self.steps = self
            .steps
            .checked_add(amount as u64)
            .ok_or_else(|| Error::ResourceLimit("emitted work overflow".into()))?;
        if self
            .config
            .max_steps
            .is_some_and(|limit| self.steps > limit)
        {
            return Err(
                Error::ResourceLimit("maximum emitted execution count exceeded".into()).into(),
            );
        }
        self.thread_safepoint()?;
        Ok(())
    }
    fn emit_error(&mut self, ty: &str, message: &str, parameter: Option<&str>) -> Trap {
        self.reflection_instantiation_error(ty, message, parameter)
    }
    fn emit_get(&self, object: &Value, token: u32) -> Result<Value> {
        match self.heap.get(object.as_object()?)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&field(ty, token))
                .cloned()
                .ok_or_else(|| invalid("emitted object field is absent")),
            _ => Err(invalid("emitted object identity")),
        }
    }
    fn emit_set(&mut self, object: &Value, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object.as_object()?)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(field(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("emitted object identity")),
        }
    }
    fn emit_object(&mut self, name: &str, values: Vec<(u32, Value)>) -> Result<Value> {
        let ty = self.builtin_type(name);
        let fields = values
            .into_iter()
            .map(|(token, value)| (field(&ty, token), value))
            .collect();
        Ok(Value::Object(
            self.heap.allocate(ObjectData::Instance { ty, fields })?,
        ))
    }
    fn emit_array(&mut self, name: &str, values: Vec<Value>) -> Result<Value> {
        let ty = self.builtin_type(name);
        Ok(Value::Object(self.make_array(ty, values)?))
    }
    fn emit_append(&mut self, array: &Value, value: Value) -> Result<()> {
        let object = array.as_object()?;
        let (element, length) = match self.heap.get(object)? {
            ObjectData::Array {
                element_type,
                elements,
                ..
            } => (element_type.clone(), elements.len()),
            _ => return Err(invalid("emitted collection storage")),
        };
        self.heap.check_array_replacement_for_type(
            object,
            &element,
            length
                .checked_add(1)
                .ok_or_else(|| invalid("emitted collection length overflow"))?,
            1,
            &value,
        )?;
        let ObjectData::Array {
            elements, lengths, ..
        } = self.heap.get_mut(object)?
        else {
            unreachable!()
        };
        elements
            .try_reserve(1)
            .map_err(|_| managed("System.OutOfMemoryException", "emitted collection capacity"))?;
        elements.push(value)?;
        lengths[0] += 1;
        Ok(())
    }
    fn emit_type(
        &mut self,
        value: &Value,
        parameter: &str,
        allow_void: bool,
    ) -> VmResult<TypeHandle> {
        if matches!(value, Value::Null) {
            return Err(self.emit_error(
                "System.ArgumentNullException",
                "type is null",
                Some(parameter),
            ));
        }
        let ty = self.reflected_type(value)?;
        if (!allow_void && ty == TypeHandle::builtin(1))
            || self.reflection_contains_generic_parameters(&ty)?
        {
            return Err(self.emit_error(
                "System.ArgumentException",
                "type must be closed and non-void",
                Some(parameter),
            ));
        }
        if self.generic_type_is_byref_like(&ty)?
            || matches!(
                self.compound_elements.get(&ty),
                Some((_, CompoundTypeKind::Pointer))
            )
        {
            return Err(Error::Unsupported(
                "emitted byref-like or unmanaged pointer signature".into(),
            )
            .into());
        }
        Ok(ty)
    }
    fn emit_type_list(&mut self, value: &Value) -> VmResult<Vec<TypeHandle>> {
        if matches!(value, Value::Null) {
            return Ok(Vec::new());
        }
        let mut types = Vec::new();
        for value in self.array_elements(value)? {
            if matches!(value, Value::Null) {
                return Err(self.emit_error(
                    "System.ArgumentException",
                    "invalid type in dynamic method signature",
                    None,
                ));
            }
            let ty = self.reflected_type(&value)?;
            if ty == TypeHandle::builtin(1) {
                return Err(self.emit_error(
                    "System.ArgumentException",
                    "void parameter in dynamic method signature",
                    None,
                ));
            }
            types.push(ty);
        }
        Ok(types)
    }
    fn emit_signature(&mut self, method: &Value) -> VmResult<(Vec<TypeHandle>, TypeHandle)> {
        let parameters = self.emit_type_list(&self.emit_get(method, PARAMETERS)?)?;
        let Value::Token(RuntimeToken::Type(returned)) = self.emit_get(method, RETURNED)? else {
            return Err(invalid("dynamic return type").into());
        };
        Ok((parameters, std::sync::Arc::unwrap_or_clone(returned)))
    }
    fn emit_is_method(&self, value: &Value) -> bool {
        value
            .object_ref()
            .and_then(|object| self.heap.get(object).ok())
            .is_some_and(|data| match data {
                ObjectData::Instance { ty, fields } => {
                    self.base_type_name(ty).ok().as_deref() == Some(DYNAMIC)
                        && fields.contains_key(&field(ty, RETURNED))
                }
                _ => false,
            })
    }
    fn emit_record(&self, value: &Value, name: &str, token: u32) -> Result<i32> {
        let value = self.deref(value)?;
        let Value::Struct(record) = value else {
            return Err(invalid("emitted value record required"));
        };
        if !record.ty.is_builtin() || self.base_type_name(&record.ty)? != name {
            return Err(invalid("emitted value record identity"));
        }
        record
            .fields
            .get(&field(&record.ty, token))
            .map(Value::as_i32)
            .transpose()
            .map(|n| n.unwrap_or(0))
    }
    fn emit_value_record(&mut self, name: &str, token: u32, value: i32) -> Value {
        let ty = self.builtin_type(name);
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(field(&ty, token), Value::I32(value))]),
        }))
    }
    pub(super) fn emit_default_value(&mut self, ty: &TypeHandle) -> Option<Result<Value>> {
        if !ty.is_builtin() || !ty.generic_args.is_empty() {
            return None;
        }
        let name = self.base_type_name(ty).ok()?;
        match name.as_str() {
            OPCODE
            | LABEL_TYPE
            | "System.RuntimeTypeHandle"
            | "System.RuntimeMethodHandle"
            | "System.RuntimeFieldHandle" => {
                Some(Ok(Value::Struct(Box::new(StructValue::new(ty.clone())))))
            }
            _ => None,
        }
    }
    pub(super) fn emit_field_type(&mut self, owner: &TypeHandle, name: &str) -> Option<TypeHandle> {
        if !owner.is_builtin()
            || !owner.generic_args.is_empty()
            || self.base_type_name(owner).ok()?.as_str() != "System.Reflection.Emit.OpCodes"
        {
            return None;
        }
        by_field(name)?;
        Some(self.builtin_type(OPCODE))
    }
    pub(super) fn emit_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<(FieldHandle, TypeHandle)>> {
        let Some(ty) = self.emit_field_type(owner, name) else {
            return Ok(None);
        };
        let record = by_field(name).ok_or_else(|| invalid("opcode field missing"))?;
        let key = field(owner, 0xf729_0000 | u32::from(record.code));
        let value = self.emit_value_record(OPCODE, INSTRUCTION, i32::from(record.code));
        self.statics.insert(key.clone(), value);
        Ok(Some((key, ty)))
    }
    fn emit_opcode(&self, value: &Value) -> Result<OpCodeRecord> {
        let code = self.emit_record(value, OPCODE, INSTRUCTION)? as u16;
        let mut record = by_code(code).ok_or_else(|| invalid("unknown emitted opcode value"))?;
        let Value::Struct(value) = self.deref(value)? else {
            return Err(invalid("opcode record"));
        };
        if !value.fields.contains_key(&field(&value.ty, INSTRUCTION)) {
            record.size = 0;
            record.operand = 0;
            record.flow = 0;
            record.kind = 0;
            record.pop = 0;
            record.push = 0;
        }
        Ok(record)
    }
    fn emit_constructor(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        parameters: &[&str],
    ) -> VmResult<()> {
        if parameters.len() < 3
            || parameters[..3] != ["System.String", "System.Type", "System.Type[]"]
        {
            return Err(emit_unsupported(e));
        }
        let (owner, skip) = match &parameters[3..] {
            [] => (Value::Null, false),
            ["System.Boolean"] => (Value::Null, args[4].as_i32()? != 0),
            ["System.Type"] => (args[4].clone(), false),
            ["System.Type", "System.Boolean"] => (args[4].clone(), args[5].as_i32()? != 0),
            _ => return Err(emit_unsupported(e)),
        };
        if matches!(owner, Value::Null) && parameters.get(3) == Some(&"System.Type") {
            return Err(self.emit_error(
                "System.ArgumentNullException",
                "owner is null",
                Some("owner"),
            ));
        }
        if matches!(args[1], Value::Null) {
            return Err(self.emit_error(
                "System.ArgumentNullException",
                "method name is null",
                Some("name"),
            ));
        }
        self.string_value(&args[1])?;
        let types = self.emit_type_list(&args[3])?;
        let returned = if matches!(args[2], Value::Null) {
            TypeHandle::builtin(1)
        } else {
            self.reflected_type(&args[2])?
        };
        if !matches!(owner, Value::Null) {
            let ty = self.reflected_type(&owner)?;
            if self.generic_type_is_interface(&ty)?
                || self.reflection_contains_generic_parameters(&ty)?
                || self.compound_elements.contains_key(&ty)
            {
                return Err(self.emit_error(
                    "System.ArgumentException",
                    "invalid dynamic method owner",
                    None,
                ));
            }
        }
        let mut values = Vec::new();
        for ty in types {
            values.push(Value::Object(
                self.reflection_object(RuntimeToken::Type(ty.into()))?,
            ));
        }
        let parameters = self.emit_array("System.Type", values)?;
        self.transient_roots.push(parameters.clone());
        let mut fields = vec![
            (NAME, args[1].clone()),
            (RETURNED, Value::Token(RuntimeToken::Type(returned.into()))),
            (PARAMETERS, parameters),
            (OWNER, owner),
            (SKIP, Value::I32(i32::from(skip))),
            (FROZEN, Value::Null),
            (INIT_LOCALS, Value::I32(1)),
            (OFFSET, Value::I32(0)),
            (IL_GENERATOR, Value::Null),
        ];
        for token in [CODE, LOCALS, CACHE, REGIONS, OPEN_REGIONS] {
            let array = self.emit_array("System.Object", Vec::new())?;
            self.transient_roots.push(array.clone());
            fields.push((token, array));
        }
        let labels = self.emit_array("System.Int32", Vec::new())?;
        fields.push((LABELS, labels));
        for (token, value) in fields {
            self.emit_set(&args[0], token, value)?;
        }
        Ok(())
    }
    fn emit_freeze(&mut self, method: &Value) -> VmResult<Value> {
        let frozen = self.emit_get(method, FROZEN)?;
        if !matches!(frozen, Value::Null) {
            return Ok(frozen);
        }
        let code = self.array_elements(&self.emit_get(method, CODE)?)?;
        if code.is_empty() {
            return Err(self.emit_error(
                "System.InvalidOperationException",
                "dynamic method has an empty body",
                None,
            ));
        }
        if !self
            .array_elements(&self.emit_get(method, OPEN_REGIONS)?)?
            .is_empty()
        {
            return Err(self.emit_error(
                "System.NotSupportedException",
                "unclosed exception block",
                None,
            ));
        }
        let labels = self.array_elements(&self.emit_get(method, LABELS)?)?;
        for instruction in &code {
            let flag = self.emit_get(instruction, FLAGS)?.as_i32()?;
            let operand = self.emit_get(instruction, OPERAND)?;
            let destinations = if flag == 1 {
                vec![operand]
            } else if flag == 2 {
                self.array_elements(&operand)?
            } else {
                Vec::new()
            };
            for label in destinations {
                let index = self.emit_record(&label, LABEL_TYPE, INDEX)? as usize;
                if index >= labels.len() || labels[index].as_i32()? < 0 {
                    return Err(self.emit_error(
                        "System.ArgumentException",
                        "unmarked or invalid label",
                        None,
                    ));
                }
                if self.emit_get(instruction, INSTRUCTION)?.as_i32()? as u16 == 0x2b
                    || by_code(self.emit_get(instruction, INSTRUCTION)?.as_i32()? as u16)
                        .is_some_and(|row| row.operand == 15)
                {
                    let target = labels[index].as_i32()? as usize;
                    let to = if target == code.len() {
                        self.emit_get(method, OFFSET)?.as_i32()?
                    } else {
                        self.emit_get(&code[target], OFFSET)?.as_i32()?
                    };
                    let from = self.emit_get(instruction, OFFSET)?.as_i32()? + 2;
                    if !(-128..=127).contains(&(to - from)) {
                        return Err(self.emit_error(
                            "System.NotSupportedException",
                            "short branch target is too far",
                            None,
                        ));
                    }
                }
            }
        }
        let locals = self.array_elements(&self.emit_get(method, LOCALS)?)?;
        let regions = self.array_elements(&self.emit_get(method, REGIONS)?)?;
        let mut fields = Vec::new();
        for (key, element, values) in [
            (CODE, "System.Object", code),
            (LOCALS, "System.Object", locals),
            (LABELS, "System.Int32", labels),
            (REGIONS, "System.Object", regions),
        ] {
            let array = self.emit_array(element, values)?;
            self.transient_roots.push(array.clone());
            fields.push((key, array));
        }
        fields.push((INIT_LOCALS, self.emit_get(method, INIT_LOCALS)?));
        let frozen = self.emit_object("UnityClr.EmittedBody", fields)?;
        self.emit_set(method, FROZEN, frozen.clone())?;
        Ok(frozen)
    }
    fn emit_delegate_context(
        &mut self,
        method: &Value,
        delegate: &TypeHandle,
        first: Value,
        closed: bool,
    ) -> VmResult<Value> {
        let mut live = Vec::new();
        for weak in self.array_elements(&self.emit_get(method, CACHE)?)? {
            if let Some(object) = self.heap.managed_weak_target(weak.as_object()?)? {
                let value = Value::Object(object);
                if self.emit_get(&value, DELEGATE_TYPE)?
                    == Value::Token(RuntimeToken::Type(delegate.clone().into()))
                    && self.emit_get(&value, FIRST)? == first
                    && (self.emit_get(&value, CLOSED)?.as_i32()? != 0) == closed
                {
                    return Ok(value);
                }
                live.push(weak);
            }
        }
        let context = self.emit_object(
            "UnityClr.EmittedDelegateContext",
            vec![
                (METHOD, method.clone()),
                (
                    DELEGATE_TYPE,
                    Value::Token(RuntimeToken::Type(delegate.clone().into())),
                ),
                (FIRST, first),
                (CLOSED, Value::I32(i32::from(closed))),
            ],
        )?;
        self.transient_roots.push(context.clone());
        let weak = self.emit_object("System.WeakReference", Vec::new())?;
        self.heap
            .initialize_managed_weak(weak.as_object()?, context.object_ref(), false)?;
        live.push(weak);
        let cache = self.emit_array("System.Object", live)?;
        self.emit_set(method, CACHE, cache)?;
        Ok(context)
    }
    fn emit_create_delegate(
        &mut self,
        method: &Value,
        ty: &Value,
        first: Value,
    ) -> VmResult<Value> {
        let delegate = self.emit_type(ty, "delegateType", false)?;
        let (parameters, returned) = self.reflection_delegate_signature(&delegate)?;
        let (expected, target_result) = self.emit_signature(method)?;
        let closed = expected.len() == parameters.len() + 1;
        if expected.len() != parameters.len() + usize::from(closed)
            || !matches!(first, Value::Null) && !closed
        {
            return Err(argument("dynamic delegate signature mismatch").into());
        }
        if closed
            && (self.is_value_type(&expected[0])? || !self.assignable(&first, &expected[0])?)
        {
            return Err(argument("closed dynamic delegate target mismatch").into());
        }
        for (source, target) in parameters.iter().zip(&expected[usize::from(closed)..]) {
            if source != target
                && (self.is_value_type(source)?
                    || self.is_value_type(target)?
                    || !self.type_assignable(source, target)?)
            {
                return Err(argument("dynamic delegate parameter mismatch").into());
            }
        }
        if returned != target_result
            && (self.is_value_type(&returned)?
                || self.is_value_type(&target_result)?
                || !self.type_assignable(&target_result, &returned)?)
        {
            return Err(argument("dynamic delegate return type mismatch").into());
        }
        self.emit_freeze(method)?;
        let context = self.emit_delegate_context(method, &delegate, first, closed)?;
        self.transient_roots.push(context.clone());
        Ok(Value::Object(self.heap.allocate(ObjectData::Delegate {
            ty: delegate.clone(),
            invocations: vec![DelegateTarget {
                method: MethodHandle {
                    assembly: usize::MAX,
                    token: DELEGATE_TOKEN,
                    type_args: (vec![delegate]).into(),
                    method_args: (Vec::new()).into(),
                },
                target: context,
            }],
        })?))
    }
    pub(super) fn emitted_delegate_target(
        &mut self,
        invocation: &DelegateTarget,
        arguments: &[Value],
    ) -> Option<VmResult<(CallTarget, Vec<Value>)>> {
        if invocation.method.assembly != usize::MAX || invocation.method.token != DELEGATE_TOKEN {
            return None;
        }
        Some((|| {
            let delegate = invocation
                .method
                .type_args
                .first()
                .ok_or_else(|| invalid("emitted delegate type absent"))?;
            if invocation.method.type_args.len() != 1 || !invocation.method.method_args.is_empty() {
                return Err(invalid("emitted delegate descriptor").into());
            }
            let (mut types, returned) = self.reflection_delegate_signature(delegate)?;
            let count = types.len();
            types.push(returned);
            if count != arguments.len() {
                return Err(argument("emitted delegate argument count").into());
            }
            let external = ExternalMethod {
                assembly: usize::MAX,
                owner: self.builtin_type(INTERNAL),
                name: "Invoke".into(),
                method_token: Some(DELEGATE_TOKEN),
                method_args: types,
                signature: MethodSig {
                    has_this: true,
                    explicit_this: false,
                    calling_convention: 0,
                    sentinel: None,
                    generic_arity: 0,
                    params: (0..count).map(|i| TypeSig::MVar(i as u32)).collect(),
                    return_type: TypeSig::MVar(count as u32),
                },
            };
            let mut values = vec![invocation.target.clone()];
            values.extend_from_slice(arguments);
            Ok((CallTarget::External(std::sync::Arc::new(external)), values))
        })())
    }
    pub(crate) fn reflection_generated_delegate_property(
        &mut self,
        invocation: &DelegateTarget,
        property: &str,
    ) -> Option<Result<Value>> {
        if invocation.method.assembly != usize::MAX || invocation.method.token != DELEGATE_TOKEN {
            return None;
        }
        Some(match property {
            "get_Method" => self.emit_get(&invocation.target, METHOD),
            "get_Target" => self.emit_get(&invocation.target, FIRST),
            _ => Err(invalid("generated delegate property")),
        })
    }
    pub(super) fn emitted_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        let dynamic_receiver =
            e.signature.has_this && args.first().is_some_and(|value| self.emit_is_method(value));
        let parameter_receiver = e.signature.has_this
            && args.first().is_some_and(|value| {
                self.emit_get(value, INDEX).is_ok()
                    && self
                        .emit_get(value, METHOD)
                        .is_ok_and(|method| self.emit_is_method(&method))
            })
            && matches!(
                owner.as_str(),
                "System.Reflection.ParameterInfo" | "System.Object"
            );
        // A builder object answers inherited Module/Assembly/Type members.
        let builder_receiver = if e.signature.has_this
            && owner.starts_with("System.Reflection.")
            && !owner.starts_with("System.Reflection.Emit.")
            && matches!(args.first(), Some(Value::Object(_)))
        {
            let receiver = args[0].clone();
            self.value_type(&receiver).ok().and_then(|t| self.base_type_name(&t).ok())
                .filter(|name| Self::emit_builder_owner(name))
        } else {
            None
        };
        if let Some(receiver) = builder_receiver.filter(|r| *r != owner) {
            let mark = self.transient_roots.len();
            self.transient_roots.extend_from_slice(args);
            let result = (|| {
                let (parameters, returned) = self.reflection_shape(e, args, 0)?;
                let parameters = parameters.iter().map(String::as_str).collect::<Vec<_>>();
                self.emit_builder_call(e, args, &parameters, &returned, &receiver)
            })();
            self.transient_roots.truncate(mark);
            return Some(result);
        }
        if !owner.starts_with("System.Reflection.Emit.")
            && owner != INTERNAL
            && !dynamic_receiver
            && !parameter_receiver
            && !(owner == "System.Reflection.LocalVariableInfo"
                && args
                    .first()
                    .is_some_and(|value| self.emit_get(value, LOCAL_TYPE_FIELD).is_ok()))
        {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = (|| {
            self.emit_work(1)?;
            if owner == INTERNAL {
                if e.assembly != usize::MAX
                    || e.method_token != Some(DELEGATE_TOKEN)
                    || e.name != "Invoke"
                    || !e.signature.has_this
                    || e.signature.explicit_this
                    || e.signature.calling_convention != 0
                    || e.signature.sentinel.is_some()
                    || e.signature.generic_arity != 0
                    || args.len() != e.signature.params.len() + 1
                    || e.method_args.len() != args.len()
                    || e.signature.return_type != TypeSig::MVar(e.signature.params.len() as u32)
                    || !e
                        .signature
                        .params
                        .iter()
                        .enumerate()
                        .all(|(i, ty)| ty == &TypeSig::MVar(i as u32))
                {
                    return Err(emit_unsupported(e));
                }
                let Value::Token(RuntimeToken::Type(delegate)) =
                    self.emit_get(&args[0], DELEGATE_TYPE)?
                else {
                    return Err(invalid("emitted delegate identity").into());
                };
                let (mut parameters, result) = self.reflection_delegate_signature(&delegate)?;
                parameters.push(result);
                if parameters != e.method_args {
                    return Err(emit_unsupported(e));
                }
                let method = self.emit_get(&args[0], METHOD)?;
                let mut values = Vec::new();
                if self.emit_get(&args[0], CLOSED)?.as_i32()? != 0 {
                    values.push(self.emit_get(&args[0], FIRST)?);
                }
                values.extend_from_slice(&args[1..]);
                return self.emit_execute(&method, &values);
            }
            let (parameters, returned) = self.reflection_shape(e, args, 0)?;
            let parameters = parameters.iter().map(String::as_str).collect::<Vec<_>>();
            if owner == "System.Reflection.Emit.OpCodes"
                && !e.signature.has_this
                && e.name == "TakesSingleByteArgument"
                && parameters == [OPCODE]
                && returned == "System.Boolean"
            {
                let operand = self.emit_opcode(&args[0])?.operand;
                return Ok(Some(Value::I32(i32::from(matches!(operand, 15 | 16 | 18)))));
            }
            if owner == OPCODE || owner == LABEL_TYPE {
                return self.emit_value_api(e, args, &parameters, &returned, &owner);
            }
            if Self::emit_builder_owner(&owner) && e.signature.has_this && !dynamic_receiver {
                return self.emit_builder_call(e, args, &parameters, &returned, &owner);
            }
            if !e.signature.has_this {
                return Err(emit_unsupported(e));
            }
            if owner == DYNAMIC && e.name == ".ctor" && returned == "System.Void" {
                self.emit_constructor(e, args, &parameters)?;
                return Ok(None);
            }
            if parameter_receiver {
                return self.emit_parameter_api(e, args, &parameters, &returned);
            }
            if dynamic_receiver {
                return self.emit_method_api(e, args, &parameters, &returned);
            }
            if owner == GENERATOR {
                return self.emit_generator_api(e, args, &parameters, &returned);
            }
            if matches!(
                owner.as_str(),
                LOCAL_TYPE | "System.Reflection.LocalVariableInfo"
            ) {
                return match (e.name.as_str(), parameters.as_slice(), returned.as_str()) {
                    ("get_LocalIndex", [], "System.Int32") => {
                        Ok(Some(self.emit_get(&args[0], INDEX)?))
                    }
                    ("get_IsPinned", [], "System.Boolean") => {
                        Ok(Some(self.emit_get(&args[0], FLAGS)?))
                    }
                    ("get_LocalType", [], "System.Type") => {
                        let Value::Token(RuntimeToken::Type(ty)) =
                            self.emit_get(&args[0], LOCAL_TYPE_FIELD)?
                        else {
                            return Err(invalid("local type").into());
                        };
                        Ok(Some(Value::Object(
                            self.reflection_object(RuntimeToken::Type(ty))?,
                        )))
                    }
                    _ => Err(emit_unsupported(e)),
                };
            }
            Err(emit_unsupported(e))
        })();
        self.transient_roots.truncate(mark);
        Some(result)
    }
    fn emit_method_api(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        returned: &str,
    ) -> VmResult<Option<Value>> {
        let method = &args[0];
        match (e.name.as_str(), params, returned) {
            ("GetILGenerator", [] | ["System.Int32"], GENERATOR) => {
                let existing = self.emit_get(method, IL_GENERATOR)?;
                if !matches!(existing, Value::Null) {
                    return Ok(Some(existing));
                }
                let generator = self.emit_object(
                    "System.Reflection.Emit.DynamicILGenerator",
                    vec![(METHOD, method.clone())],
                )?;
                self.emit_set(method, IL_GENERATOR, generator.clone())?;
                Ok(Some(generator))
            }
            (
                "CreateDelegate",
                ["System.Type"] | ["System.Type", "System.Object"],
                "System.Delegate",
            ) => self
                .emit_create_delegate(
                    method,
                    &args[1],
                    args.get(2).cloned().unwrap_or(Value::Null),
                )
                .map(Some),
            ("get_Name", [], "System.String") => Ok(Some(self.emit_get(method, NAME)?)),
            ("get_ReturnType", [], "System.Type") => {
                let (_, ty) = self.emit_signature(method)?;
                Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(ty.into()))?,
                )))
            }
            ("get_DeclaringType" | "get_ReflectedType", [], "System.Type") => Ok(Some(Value::Null)),
            ("get_Attributes", [], "System.Reflection.MethodAttributes") => {
                Ok(Some(Value::I32(0x16)))
            }
            ("get_CallingConvention", [], "System.Reflection.CallingConventions") => {
                Ok(Some(Value::I32(1)))
            }
            ("GetMethodImplementationFlags", [], "System.Reflection.MethodImplAttributes") => {
                Ok(Some(Value::I32(8)))
            }
            ("GetBaseDefinition", [], "System.Reflection.MethodInfo") => Ok(Some(method.clone())),
            ("get_InitLocals", [], "System.Boolean") => {
                Ok(Some(self.emit_get(method, INIT_LOCALS)?))
            }
            ("set_InitLocals", ["System.Boolean"], "System.Void") => {
                self.emit_set(
                    method,
                    INIT_LOCALS,
                    Value::I32(i32::from(args[1].as_i32()? != 0)),
                )?;
                Ok(None)
            }
            ("get_IsStatic" | "get_IsPublic", [], "System.Boolean") => Ok(Some(Value::I32(1))),
            (
                "get_IsGenericMethod"
                | "get_IsGenericMethodDefinition"
                | "get_ContainsGenericParameters"
                | "get_IsAbstract"
                | "get_IsVirtual",
                [],
                "System.Boolean",
            ) => Ok(Some(Value::I32(0))),
            ("get_MethodHandle", [], "System.RuntimeMethodHandle") => Err(self.emit_error(
                "System.InvalidOperationException",
                "dynamic method does not expose a stable method handle",
                None,
            )),
            ("GetParameters", [], "System.Reflection.ParameterInfo[]") => {
                self.emit_parameters(method).map(Some)
            }
            ("get_ReturnParameter", [], "System.Reflection.ParameterInfo") => {
                let (_, ty) = self.emit_signature(method)?;
                self.emit_object(
                    "System.Reflection.RuntimeParameterInfo",
                    vec![
                        (METHOD, method.clone()),
                        (INDEX, Value::I32(-1)),
                        (LOCAL_TYPE_FIELD, Value::Token(RuntimeToken::Type(ty.into()))),
                        (NAME, Value::Null),
                        (FLAGS, Value::I32(0)),
                    ],
                )
                .map(Some)
                .map_err(Into::into)
            }
            ("Invoke", ["System.Object", "System.Object[]"], "System.Object") => self
                .emit_reflect_invoke(method, &args[2], 0, &Value::Null, &Value::Null)
                .map(Some),
            (
                "Invoke",
                ["System.Object", "System.Reflection.BindingFlags", "System.Reflection.Binder", "System.Object[]", "System.Globalization.CultureInfo"],
                "System.Object",
            ) => self
                .emit_reflect_invoke(method, &args[4], args[2].as_i32()?, &args[3], &args[5])
                .map(Some),
            (
                "DefineParameter",
                ["System.Int32", "System.Reflection.ParameterAttributes", "System.String"],
                "System.Reflection.Emit.ParameterBuilder",
            ) => {
                let parameters = self.emit_parameters(method)?;
                let values = self.array_elements(&parameters)?;
                let index = args[1].as_i32()?;
                if index < 0 || index as usize > values.len() {
                    return Err(self.emit_error(
                        "System.ArgumentOutOfRangeException",
                        "parameter position",
                        None,
                    ));
                }
                if index > 0 {
                    self.emit_set(&values[index as usize - 1], NAME, args[3].clone())?;
                    self.emit_set(&values[index as usize - 1], FLAGS, args[2].clone())?;
                }
                Ok(Some(Value::Null))
            }
            _ => Err(emit_unsupported(e)),
        }
    }
    fn emit_parameters(&mut self, method: &Value) -> VmResult<Value> {
        let parameters = if let Ok(value) = self.emit_get(method, PARAMETER_INFOS) {
            self.array_elements(&value)?
        } else {
            let (types, _) = self.emit_signature(method)?;
            let mut parameters = Vec::new();
            for (index, ty) in types.into_iter().enumerate() {
                let parameter = self.emit_object(
                    "System.Reflection.RuntimeParameterInfo",
                    vec![
                        (METHOD, method.clone()),
                        (INDEX, Value::I32(index as i32)),
                        (LOCAL_TYPE_FIELD, Value::Token(RuntimeToken::Type(ty.into()))),
                        (NAME, Value::Null),
                        (FLAGS, Value::I32(0)),
                    ],
                )?;
                self.transient_roots.push(parameter.clone());
                parameters.push(parameter);
            }
            let array = self.emit_array("System.Reflection.ParameterInfo", parameters.clone())?;
            self.emit_set(method, PARAMETER_INFOS, array)?;
            parameters
        };
        self.emit_array("System.Reflection.ParameterInfo", parameters)
            .map_err(Into::into)
    }
    fn emit_value_api(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        returned: &str,
        owner: &str,
    ) -> VmResult<Option<Value>> {
        let token = if owner == OPCODE { INSTRUCTION } else { INDEX };
        let value = self.emit_record(&args[0], owner, token)?;
        if e.signature.has_this && params.is_empty() {
            if e.name == "GetHashCode" && returned == "System.Int32" {
                return Ok(Some(Value::I32(if owner == OPCODE {
                    value as i16 as i32
                } else {
                    value
                })));
            }
            if owner == OPCODE {
                let opcode = self.emit_opcode(&args[0])?;
                let number = match e.name.as_str() {
                    "get_Value" if returned == "System.Int16" => opcode.code as i16 as i32,
                    "get_Size" if returned == "System.Int32" => opcode.size as i32,
                    "get_OperandType" if returned == "System.Reflection.Emit.OperandType" => {
                        opcode.operand
                    }
                    "get_FlowControl" if returned == "System.Reflection.Emit.FlowControl" => {
                        opcode.flow
                    }
                    "get_OpCodeType" if returned == "System.Reflection.Emit.OpCodeType" => {
                        opcode.kind
                    }
                    "get_StackBehaviourPop"
                        if returned == "System.Reflection.Emit.StackBehaviour" =>
                    {
                        opcode.pop
                    }
                    "get_StackBehaviourPush"
                        if returned == "System.Reflection.Emit.StackBehaviour" =>
                    {
                        opcode.push
                    }
                    "get_Name" | "ToString" if returned == "System.String" => {
                        return Ok(Some(if opcode.size == 0 {
                            Value::Null
                        } else {
                            Value::Object(self.string(opcode.name)?)
                        }))
                    }
                    _ => return Err(emit_unsupported(e)),
                };
                return Ok(Some(Value::I32(number)));
            }
        }
        if matches!(e.name.as_str(), "Equals" | "op_Equality" | "op_Inequality")
            && args.len() == 2
            && returned == "System.Boolean"
        {
            let other = if params.last() == Some(&"System.Object") {
                match &args[1] {
                    Value::Object(object) => match self.heap.get(*object)? {
                        ObjectData::Boxed { value, .. } => {
                            self.emit_record(value, owner, token).ok()
                        }
                        _ => None,
                    },
                    _ => None,
                }
            } else {
                self.emit_record(&args[1], owner, token).ok()
            };
            let equal = other == Some(value);
            return Ok(Some(Value::I32(i32::from(if e.name == "op_Inequality" {
                !equal
            } else {
                equal
            }))));
        }
        Err(emit_unsupported(e))
    }
    fn emit_generator_api(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        params: &[&str],
        returned: &str,
    ) -> VmResult<Option<Value>> {
        let method = self.emit_get(&args[0], METHOD)?;
        if let Some(result) = self.emit_exception_builder(e, args, params, returned, &method) {
            return result;
        }
        match (e.name.as_str(), params, returned) {
            ("get_ILOffset", [], "System.Int32") => Ok(Some(self.emit_get(&method, OFFSET)?)),
            ("DefineLabel", [], LABEL_TYPE) => self.emit_define_label(&method).map(Some),
            ("MarkLabel", [LABEL_TYPE], "System.Void") => {
                self.emit_mark_label(&method, &args[1])?;
                Ok(None)
            }
            ("DeclareLocal", ["System.Type"] | ["System.Type", "System.Boolean"], LOCAL_TYPE) => {
                let ty = self.emit_type(&args[1], "localType", false)?;
                let locals = self.emit_get(&method, LOCALS)?;
                let index = self.array_elements(&locals)?.len();
                if index >= 65535 {
                    return Err(Error::ResourceLimit("emitted local count".into()).into());
                }
                let pinned = args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) != 0;
                let local = self.emit_object(
                    LOCAL_TYPE,
                    vec![
                        (METHOD, method.clone()),
                        (INDEX, Value::I32(index as i32)),
                        (LOCAL_TYPE_FIELD, Value::Token(RuntimeToken::Type(ty.into()))),
                        (FLAGS, Value::I32(i32::from(pinned))),
                    ],
                )?;
                self.emit_append(&locals, local.clone())?;
                Ok(Some(local))
            }
            ("Emit", _, "System.Void") if params.first() == Some(&OPCODE) && params.len() <= 2 => {
                self.emit_instruction(e, &method, &args[1..], params)?;
                Ok(None)
            }
            (
                "EmitCall",
                [OPCODE, "System.Reflection.MethodInfo", "System.Type[]"],
                "System.Void",
            ) => {
                if !matches!(args[3], Value::Null) && !self.array_elements(&args[3])?.is_empty() {
                    return Err(Error::Unsupported("emitted varargs call".into()).into());
                }
                self.emit_instruction(
                    e,
                    &method,
                    &args[1..3],
                    &[OPCODE, "System.Reflection.MethodInfo"],
                )?;
                Ok(None)
            }
            _ => Err(emit_unsupported(e)),
        }
    }
    fn emit_instruction(
        &mut self,
        e: &ExternalMethod,
        method: &Value,
        args: &[Value],
        params: &[&str],
    ) -> VmResult<()> {
        let mut opcode = self.emit_opcode(&args[0])?;
        if opcode.size == 0 {
            return Err(Error::Unsupported("default OpCode has no encoding".into()).into());
        }
        let mut operand = args.get(1).cloned().unwrap_or(Value::Null);
        let mut flag = 0;
        let mut supplied_size = 0;
        if params.len() == 2 {
            match params[1] {
                "System.Int32" => {
                    let number = operand.as_i32()?;
                    let (code, size) = match opcode.code {
                        0x20 if (-1..=8).contains(&number) => ((0x16i32 + number) as u16, 0),
                        0x20 if (-128..=127).contains(&number) => (0x1f, 1),
                        0xfe09 if (0..=3).contains(&number) => (0x02 + number as u16, 0),
                        0xfe09 if (0..=255).contains(&number) => (0x0e, 1),
                        0xfe09 if (0..=65535).contains(&number) => (0xfe09, 2),
                        0xfe0a if (0..=255).contains(&number) => (0x0f, 1),
                        0xfe0a if (0..=65535).contains(&number) => (0xfe0a, 2),
                        0xfe0b if (0..=255).contains(&number) => (0x10, 1),
                        0xfe0b if (0..=65535).contains(&number) => (0xfe0b, 2),
                        _ => (opcode.code, 4),
                    };
                    opcode = by_code(code).ok_or_else(|| invalid("optimized opcode"))?;
                    supplied_size = size;
                }
                "System.Byte" | "System.SByte" => supplied_size = 1,
                "System.Int16" => supplied_size = 2,
                "System.Int64" | "System.Double" => supplied_size = 8,
                "System.Single" => supplied_size = 4,
                LABEL_TYPE => {
                    self.emit_record(&operand, LABEL_TYPE, INDEX)?;
                    flag = 1;
                    supplied_size = if opcode.operand == 15 { 1 } else { 4 };
                }
                "System.Reflection.Emit.Label[]" => {
                    let labels = self.array_elements(&operand)?;
                    for label in &labels {
                        self.emit_record(label, LABEL_TYPE, INDEX)?;
                    }
                    supplied_size = 4usize
                        .checked_add(
                            labels
                                .len()
                                .checked_mul(4)
                                .ok_or_else(|| invalid("emitted switch size"))?,
                        )
                        .ok_or_else(|| invalid("emitted switch size"))?;
                    operand = self.emit_array(LABEL_TYPE, labels)?;
                    self.transient_roots.push(operand.clone());
                    flag = 2;
                }
                LOCAL_TYPE => {
                    if matches!(operand, Value::Null) {
                        return Err(self.emit_error(
                            "System.ArgumentNullException",
                            "local is null",
                            Some("local"),
                        ));
                    }
                    if self.emit_get(&operand, METHOD)? != *method {
                        return Err(self.emit_error(
                            "System.ArgumentException",
                            "local belongs to another method",
                            Some("local"),
                        ));
                    }
                    let index = self.emit_get(&operand, INDEX)?.as_i32()?;
                    let code = match opcode.code {
                        0xfe0c if index < 4 => 0x06 + index as u16,
                        0xfe0e if index < 4 => 0x0a + index as u16,
                        0xfe0c if index <= 255 => 0x11,
                        0xfe0d if index <= 255 => 0x12,
                        0xfe0e if index <= 255 => 0x13,
                        code => code,
                    };
                    opcode = by_code(code).ok_or_else(|| invalid("local opcode"))?;
                    supplied_size = if opcode.operand == 5 {
                        0
                    } else if opcode.operand == 18 {
                        1
                    } else {
                        2
                    };
                    operand = Value::I32(index);
                }
                "System.Type" => {
                    self.emit_type(&operand, "cls", true)?;
                    supplied_size = 4;
                }
                "System.Reflection.MethodInfo" | "System.Reflection.ConstructorInfo" => {
                    if matches!(operand, Value::Null) {
                        return Err(self.emit_error(
                            "System.ArgumentNullException",
                            "method is null",
                            Some("meth"),
                        ));
                    }
                    if !self.emit_is_method(&operand) {
                        self.reflection_member_method(&operand)?;
                    }
                    supplied_size = 4;
                }
                "System.Reflection.FieldInfo" => {
                    if matches!(operand, Value::Null) {
                        return Err(self.emit_error(
                            "System.ArgumentNullException",
                            "field is null",
                            Some("field"),
                        ));
                    }
                    if !matches!(self.reflected_token(&operand)?, RuntimeToken::Field(_)) {
                        return Err(invalid("emitted field descriptor").into());
                    }
                    supplied_size = 4;
                }
                "System.String" => {
                    self.string_value(&operand)?;
                    supplied_size = 4;
                }
                _ => return Err(emit_unsupported(e)),
            }
        }
        let expected_size = match opcode.operand {
            5 => 0,
            15 | 16 | 18 => 1,
            14 => 2,
            3 | 7 => 8,
            11 => supplied_size,
            _ => 4,
        };
        if supplied_size != expected_size {
            return Err(Error::Unsupported(
                "mismatched Emit operand width would form a raw malformed IL stream".into(),
            )
            .into());
        }
        if flag == 1 && !matches!(opcode.operand, 0 | 15) || flag == 2 && opcode.operand != 11 {
            return Err(Error::Unsupported("label used with non-branch opcode".into()).into());
        }
        if flag == 0 && matches!(opcode.operand, 0 | 15 | 11) {
            return Err(
                Error::Unsupported("numeric raw-offset Emit branch operands".into()).into(),
            );
        }
        self.emit_append_instruction(method, opcode, operand, flag, supplied_size)
    }
    fn emit_append_instruction(
        &mut self,
        method: &Value,
        opcode: OpCodeRecord,
        operand: Value,
        flag: i32,
        supplied_size: usize,
    ) -> VmResult<()> {
        let offset = self.emit_get(method, OFFSET)?.as_i32()?;
        let length = opcode
            .size
            .checked_add(supplied_size)
            .ok_or_else(|| invalid("emitted body length"))?;
        let next = offset
            .checked_add(
                i32::try_from(length)
                    .map_err(|_| Error::ResourceLimit("emitted body too large".into()))?,
            )
            .ok_or_else(|| Error::ResourceLimit("emitted body too large".into()))?;
        let instruction = self.emit_object(
            "UnityClr.EmittedInstruction",
            vec![
                (INSTRUCTION, Value::I32(i32::from(opcode.code))),
                (OPERAND, operand),
                (FLAGS, Value::I32(flag)),
                (OFFSET, Value::I32(offset)),
            ],
        )?;
        self.emit_append(&self.emit_get(method, CODE)?, instruction)?;
        self.emit_set(method, OFFSET, Value::I32(next))?;
        Ok(())
    }
}
