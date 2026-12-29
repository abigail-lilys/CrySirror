//! Type-initializer entry points share the ordinary per-constructed-type state.
//! BeforeFieldInit uses a documented lazy policy: field access or an explicit
//! RunClassConstructor initializes the type. Module initializers still precede
//! every managed method, independently of that policy.
use super::*;
use super::builtins::ReflectionFlags;
#[cfg(test)]
mod tests;

const MESSAGE: u32 = 0xff00_0021;
const INNER: u32 = 0xff00_0022;
const TRACE: u32 = 0xff00_0023;
const TYPE_NAME: u32 = 0xff00_0027;
const REFLECTION_TOKEN_BASE: u32 = 0x06ef_3500;

// Public descriptors independently recorded from the pinned CoreCLR 8.0.22
// fixture, validation/dev34/typeinit/candidate-03/metadata.json. The internal
// identities are disjoint from collection, delegate, and GC intrinsic rows.
struct InitializationMethod {
    owner: &'static str,
    name: &'static str,
    token: u32,
    flags: u16,
    result: &'static str,
    parameters: &'static [(&'static str, &'static str, u32)],
}

const INITIALIZATION_METHODS: &[InitializationMethod] = &[
    InitializationMethod {
        owner: "System.Runtime.CompilerServices.RuntimeHelpers", name: "RunClassConstructor",
        token: 100688353, flags: 150, result: "System.Void",
        parameters: &[("type", "System.RuntimeTypeHandle", 134257909)],
    },
    InitializationMethod {
        owner: "System.Type", name: "get_TypeHandle", token: 100665683, flags: 2502,
        result: "System.RuntimeTypeHandle", parameters: &[],
    },
    InitializationMethod {
        owner: "System.Type", name: "GetTypeFromHandle", token: 100665545, flags: 150,
        result: "System.Type", parameters: &[("handle", "System.RuntimeTypeHandle", 134221560)],
    },
    InitializationMethod {
        owner: "System.TypeInitializationException", name: ".ctor", token: 100672583, flags: 6278,
        result: "System.Void", parameters: &[
            ("fullTypeName", "System.String", 134231726),
            ("innerException", "System.Exception", 134231727),
        ],
    },
    InitializationMethod {
        owner: "System.TypeInitializationException", name: "get_TypeName", token: 100672588,
        flags: 2182, result: "System.String", parameters: &[],
    },
];

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

impl Runtime {
    pub(crate) fn initialization_reflection_members(
        &mut self,
        owner: &TypeHandle,
    ) -> Option<Result<Vec<MethodHandle>>> {
        if !owner.is_builtin() || !owner.generic_args.is_empty() { return None; }
        let name = self.base_type_name(owner).ok()?;
        let indexes: Vec<_> = INITIALIZATION_METHODS.iter().enumerate()
            .filter(|(_, record)| record.owner == name).map(|(index, _)| index).collect();
        if indexes.is_empty() { return None; }
        for index in &indexes {
            let record = &INITIALIZATION_METHODS[*index];
            self.builtin_type(record.result);
            for (_, ty, _) in record.parameters { self.builtin_type(ty); }
        }
        Some(Ok(indexes.into_iter().map(|index|
            MethodHandle::new(usize::MAX, REFLECTION_TOKEN_BASE + index as u32)).collect()))
    }

    pub(crate) fn initialization_reflection_has_name(
        &self,
        owner: &TypeHandle,
        flags: ReflectionFlags,
        name: Option<&str>,
    ) -> Result<bool> {
        let Some(name) = name else { return Ok(false); };
        if !owner.is_builtin() || !owner.generic_args.is_empty() { return Ok(false); }
        let owner = self.base_type_name(owner)?;
        for record in INITIALIZATION_METHODS.iter().filter(|record| record.owner == owner) {
            if flags.matches_name(record.name, name)? { return Ok(true); }
        }
        Ok(false)
    }

    fn initialization_signature(&self, name: &str) -> Result<TypeSig> {
        Ok(match name {
            "System.Void" => TypeSig::Void,
            "System.String" => TypeSig::String,
            name => {
                let token = *self.builtins.get(name)
                    .ok_or_else(|| invalid("type-initialization signature is not registered"))?;
                if name == "System.RuntimeTypeHandle" { TypeSig::ValueType(token) }
                else { TypeSig::Class(token) }
            }
        })
    }

    pub(crate) fn initialization_reflection_definition(&self, token: u32) -> Option<Result<MethodDef>> {
        let index = token.checked_sub(REFLECTION_TOKEN_BASE)? as usize;
        let record = INITIALIZATION_METHODS.get(index)?;
        Some((|| Ok(MethodDef {
            token,
            owner: *self.builtins.get(record.owner)
                .ok_or_else(|| invalid("type-initialization reflection owner is not registered"))?,
            flags: record.flags, impl_flags: 0, name: record.name.into(), body: None,
            signature: MethodSig {
                has_this: record.flags & 0x10 == 0, explicit_this: false, generic_arity: 0,
                params: record.parameters.iter().map(|(_, ty, _)| self.initialization_signature(ty))
                    .collect::<Result<_>>()?,
                return_type: self.initialization_signature(record.result)?,
                calling_convention: 0, sentinel: None,
            },
        }))())
    }

    pub(crate) fn initialization_reflection_metadata_token(&self, method: &MethodHandle) -> Option<u32> {
        if method.assembly != usize::MAX { return None; }
        let index = method.token.checked_sub(REFLECTION_TOKEN_BASE)? as usize;
        Some(INITIALIZATION_METHODS.get(index)?.token)
    }

    pub(crate) fn initialization_reflection_parameter_metadata(
        &self,
        method: &MethodHandle,
        sequence: u16,
    ) -> Option<(u32, Option<&'static str>, u16)> {
        if method.assembly != usize::MAX || sequence == 0 { return None; }
        let index = method.token.checked_sub(REFLECTION_TOKEN_BASE)? as usize;
        let parameter = INITIALIZATION_METHODS.get(index)?.parameters.get(sequence as usize - 1)?;
        Some((parameter.2, Some(parameter.0), 0))
    }

    /// A beforefieldinit method never triggers the type initializer, but
    /// still requires module initialization. This shortcut is for calls only:
    /// static field accesses must keep using the ordinary initialization path.
    pub(crate) fn method_init_satisfied(&self, owner: &TypeHandle) -> bool {
        self.type_initialized(owner)
            || (owner.token != 0x0200_0001
                && self.assembly(owner.assembly).and_then(|a| a.type_def(owner.token))
                    .is_ok_and(|def| def.flags & 0x0010_0000 != 0)
                && self.type_initialized(&TypeHandle::new(owner.assembly, 0x0200_0001)))
    }

    pub(crate) fn ensure_method_initialized(
        &mut self,
        owner: &TypeHandle,
        definition: &MethodDef,
    ) -> VmResult<()> {
        if owner.is_builtin() || definition.name == ".cctor" {
            return Ok(());
        }
        // A lazy type initializer must not make the entire module lazy.
        if owner.token != 0x0200_0001 {
            self.ensure_initialized(&TypeHandle::new(owner.assembly, 0x0200_0001))?;
        }
        let flags = self.assembly(owner.assembly)?.type_def(owner.token)?.flags;
        if flags & 0x0010_0000 != 0 {
            return Ok(());
        }
        // ECMA I.8.9.5, with the default-interface-method augmentation.
        // A reference instance method called directly with a null receiver is
        // not itself a type-initializer trigger; its constructor was the normal
        // trigger for non-null instances.
        if !definition.signature.has_this
            || definition.name == ".ctor"
            || flags & 0x20 != 0
            || self.is_value_type(owner)?
        {
            self.ensure_initialized(owner)?;
        }
        Ok(())
    }

    pub(crate) fn runtime_type_handle_value(&mut self, value: &Value) -> Result<Option<TypeHandle>> {
        match self.deref(value)? {
            Value::Token(RuntimeToken::Type(ty)) => {
                // Validate the metadata identity without initializing or
                // requiring a closed type. Open type handles are valid values.
                self.check_type_nesting(&ty, 0)?;
                self.validate_constructed_type(&ty)?;
                Ok(Some(std::sync::Arc::unwrap_or_clone(ty)))
            }
            Value::Struct(value)
                if value.ty.is_builtin()
                    && self.base_type_name(&value.ty)? == "System.RuntimeTypeHandle"
                    && value.fields.is_empty() => Ok(None),
            _ => Err(invalid("invalid RuntimeTypeHandle value")),
        }
    }

    pub(crate) fn run_class_constructor_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let handle = self.builtin_type("System.RuntimeTypeHandle");
        if !e.owner.is_builtin()
            || !e.owner.generic_args.is_empty()
            || !self.async_signature_shape(e, args, false, 0, &[handle], &TypeHandle::builtin(1))
        {
            return Err(Error::Unsupported("RunClassConstructor requires its exact static RuntimeTypeHandle -> Void signature".into()).into());
        }
        let Some(ty) = self.runtime_type_handle_value(&args[0])? else {
            return Err(self.reflection_instantiation_error(
                "System.ArgumentException", "Handle is not initialized.", Some("type")));
        };
        // CoreCLR accepts handles for open definitions and parameters without
        // creating any static state. Their closed instantiations initialize
        // independently when explicitly requested or otherwise triggered.
        if self.reflection_contains_generic_parameters(&ty)? {
            return Ok(None);
        }
        let mark = self.transient_roots.len();
        self.transient_roots.push(Value::Token(RuntimeToken::Type(ty.clone().into())));
        let result = self.ensure_initialized(&ty);
        self.transient_roots.truncate(mark);
        result?;
        Ok(None)
    }

    pub(crate) fn new_type_initialization_exception(
        &mut self,
        failed_type: &TypeHandle,
        inner: ObjectRef,
    ) -> Result<ObjectRef> {
        let _inner = self.heap.root(inner)?;
        // CoreCLR's TypeName names the generic definition, not its particular
        // type arguments. The failure cache is still keyed by the closed type.
        let name = self.base_type_name(failed_type)?;
        let name = self.string(&name)?;
        let _name = self.heap.root(name)?;
        let ty = self.builtin_type("System.TypeInitializationException");
        let object = self.heap.allocate(ObjectData::Instance { ty, fields: crate::value::FieldMap::new() })?;
        self.store_type_initialization_exception(object, Value::Object(name), Value::Object(inner))?;
        Ok(object)
    }

    pub(crate) fn type_initialization_exception_constructor(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        object: ObjectRef,
    ) -> VmResult<Option<Value>> {
        let exception = self.builtin_type("System.Exception");
        if !e.owner.is_builtin()
            || !e.owner.generic_args.is_empty()
            || !self.async_signature_shape(e, args, true, 0,
                &[TypeHandle::builtin(14), exception], &TypeHandle::builtin(1))
        {
            return Err(Error::Unsupported("TypeInitializationException requires its String, Exception constructor".into()).into());
        }
        self.store_type_initialization_exception(object, args[1].clone(), args[2].clone())?;
        Ok(None)
    }

    fn store_type_initialization_exception(
        &mut self,
        object: ObjectRef,
        type_name: Value,
        inner: Value,
    ) -> Result<()> {
        let _object = self.heap.root(object)?;
        let _inner = inner.object_ref().map(|value| self.heap.root(value)).transpose()?;
        let _name = type_name.object_ref().map(|value| self.heap.root(value)).transpose()?;
        let mut message: Vec<u16> = "The type initializer for '".encode_utf16().collect();
        if !matches!(type_name, Value::Null) {
            message.extend(self.string_value(&type_name)?);
        }
        message.extend("' threw an exception.".encode_utf16());
        let message = self.string_utf16(message)?;
        let ty = match self.heap.get(object)? {
            ObjectData::Instance { ty, .. } | ObjectData::Exception { ty, .. } => ty.clone(),
            _ => return Err(invalid("type-initialization exception requires an exception instance")),
        };
        *self.heap.get_mut(object)? = ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(&ty, MESSAGE), Value::Object(message)),
                (field(&ty, INNER), inner),
                (field(&ty, TRACE), Value::Null),
                (field(&ty, TYPE_NAME), type_name),
            ]),
        };
        Ok(())
    }

    pub(crate) fn type_initialization_exception_name(&mut self, object: ObjectRef) -> Result<Value> {
        if let ObjectData::Instance { ty, fields } = self.heap.get(object)? {
            if let Some(value @ Value::Object(_)) = fields.get(&field(ty, TYPE_NAME)) {
                return Ok(value.clone());
            }
        }
        // Older intrinsic initializers retain their compact Exception payload.
        // Their existing cache is the authoritative failed-type identity.
        let failed_type = self.type_init.iter().find_map(|(ty, state)| {
            matches!(state, TypeInit::Failed(Trap::Exception(value)) if *value == object)
                .then(|| ty.clone())
        });
        let name = failed_type.map(|ty| self.base_type_name(&ty)).transpose()?.unwrap_or_default();
        Ok(Value::Object(self.string(&name)?))
    }

    pub(crate) fn wrap_type_initialization_for_reflection(&mut self, error: Trap) -> Trap {
        let error = self.normalize_trap(error);
        let Trap::Exception(inner) = &error else { return error; };
        if self.exception_details(*inner).ok().and_then(|(ty, ..)| self.base_type_name(&ty).ok()).as_deref()
            != Some("System.TypeInitializationException")
        {
            return error;
        }
        let inner = *inner;
        let result = (|| -> Result<ObjectRef> {
            let _root = self.heap.root(inner)?;
            let ty = self.builtin_type("System.Reflection.TargetInvocationException");
            self.heap.allocate(ObjectData::Exception {
                ty, message: "Exception has been thrown by the target of an invocation.".into(),
                inner: Some(inner), stack_trace: vec![],
            })
        })();
        match result { Ok(object) => Trap::Exception(object), Err(error) => error.into() }
    }
}
