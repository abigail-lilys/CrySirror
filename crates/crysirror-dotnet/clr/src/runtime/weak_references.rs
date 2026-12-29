//! Managed short/long weak references and conditional weak tables.
//! Conditional edges and weak-target clearing are owned by the actual heap
//! collector, not simulated by probing whether an object slot is occupied.
use super::*;
mod enumeration;

#[cfg(test)]
mod tests;

const WEAK: &str = "System.WeakReference";
const GENERIC: &str = "System.WeakReference`1";
const TABLE: &str = "System.Runtime.CompilerServices.ConditionalWeakTable`2";

#[derive(Clone)]
enum Shape {
    Type(TypeHandle),
    ByRef(TypeHandle),
}
fn intrinsic(token: u32) -> Shape {
    Shape::Type(TypeHandle::builtin(token))
}
fn unsupported(method: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "weak reference/table overload {} {:?}",
        method.name, method.signature
    ))
    .into()
}
fn null(name: &str) -> Error {
    managed("System.ArgumentNullException", name)
}
fn object(value: &Value) -> Result<Option<ObjectRef>> {
    if matches!(value, Value::Null) {
        Ok(None)
    } else {
        value.as_object().map(Some)
    }
}
fn value(target: Option<ObjectRef>) -> Value {
    target.map(Value::Object).unwrap_or(Value::Null)
}

impl Runtime {
    pub(crate) fn weak_references_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if let Some(result) = self.weak_enumeration_call(method, args) {
            return Some(result);
        }
        let name = self.base_type_name(&method.owner).ok()?;
        if !method.owner.is_builtin() || !matches!(name.as_str(), WEAK | GENERIC | TABLE) {
            return None;
        }
        Some((|| {
            let arity = match name.as_str() {
                GENERIC => 1,
                TABLE => 2,
                _ => 0,
            };
            if method.owner.generic_args.len() != arity
                || !method.signature.has_this
                || args.is_empty()
            {
                return Err(unsupported(method));
            }
            let receiver = self.deref(&args[0])?;
            if matches!(receiver, Value::Null) {
                return Err(managed(
                    "System.NullReferenceException",
                    "weak reference/table receiver",
                )
                .into());
            }
            let actual = self.value_type(&receiver)?;
            if actual != method.owner
                && !(name == WEAK && self.type_assignable(&actual, &method.owner)?)
            {
                return Err(unsupported(method));
            }
            for parameter in &method.owner.generic_args {
                if self.is_value_type(parameter)? {
                    return Err(Error::TypeLoad(
                        "weak reference/table type arguments must be reference types".into(),
                    )
                    .into());
                }
            }
            let object = receiver.as_object()?;
            let mark = self.transient_roots.len();
            self.transient_roots.extend_from_slice(args);
            let result = if matches!(
                method.name.as_str(),
                "GetType" | "GetHashCode" | "ToString" | "Equals"
            ) {
                let valid = match method.name.as_str() {
                    "GetType" => {
                        let result = Shape::Type(self.builtin_type("System.Type"));
                        self.weak_signature(method, args, &[], &result)
                    }
                    "GetHashCode" => self.weak_signature(method, args, &[], &intrinsic(8)),
                    "ToString" => self.weak_signature(method, args, &[], &intrinsic(14)),
                    "Equals" => self.weak_signature(method, args, &[intrinsic(28)], &intrinsic(2)),
                    _ => false,
                };
                if valid {
                    self.object_call(method, args)
                } else {
                    Err(unsupported(method))
                }
            } else if name == TABLE {
                self.weak_table_call(method, args, object)
            } else {
                self.weak_reference_call(method, args, object, name == GENERIC)
            };
            self.transient_roots.truncate(mark);
            result
        })())
    }

    fn weak_signature(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        params: &[Shape],
        result: &Shape,
    ) -> bool {
        self.weak_signature_generic(method, args, params, result, 0)
    }

    fn weak_signature_generic(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        params: &[Shape],
        result: &Shape,
        arity: usize,
    ) -> bool {
        let signature = &method.signature;
        !signature.explicit_this
            && signature.has_this
            && signature.calling_convention == 0
            && signature.generic_arity as usize == arity
            && method.method_args.len() == arity
            && signature.sentinel.is_none()
            && signature.params.len() == params.len()
            && args.len() == params.len() + 1
            && signature
                .params
                .iter()
                .zip(params)
                .all(|(sig, shape)| self.weak_shape(method, sig, shape))
            && self.weak_shape(method, &signature.return_type, result)
    }

    fn weak_shape(&mut self, method: &ExternalMethod, signature: &TypeSig, shape: &Shape) -> bool {
        let (signature, expected) = match (shape, signature) {
            (Shape::Type(expected), signature) => (signature, expected),
            (Shape::ByRef(expected), TypeSig::ByRef(inner)) => (&**inner, expected),
            _ => return false,
        };
        if self
            .resolve_sig(
                method.assembly,
                signature,
                &method.owner.generic_args,
                &method.method_args,
            )
            .ok()
            .as_ref()
            != Some(expected)
        {
            return false;
        }
        match signature {
            TypeSig::Class(_) => self.is_value_type(expected) == Ok(false),
            TypeSig::ValueType(_) => self.is_value_type(expected) == Ok(true),
            TypeSig::GenericInst {
                is_value_type,
                args,
                ..
            } => {
                self.is_value_type(expected) == Ok(*is_value_type)
                    && args.len() == expected.generic_args.len()
                    && args
                        .iter()
                        .zip(&expected.generic_args)
                        .all(|(arg, expected)| {
                            self.weak_shape(method, arg, &Shape::Type(expected.clone()))
                        })
            }
            _ => true,
        }
    }

    fn weak_reference_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        owner: ObjectRef,
        generic: bool,
    ) -> VmResult<Option<Value>> {
        let element = if generic {
            method.owner.generic_args[0].clone()
        } else {
            TypeHandle::builtin(28)
        };
        let target = Shape::Type(element.clone());
        let valid = match method.name.as_str() {
            ".ctor" => {
                self.weak_signature(method, args, std::slice::from_ref(&target), &intrinsic(1))
                    || self.weak_signature(
                        method,
                        args,
                        &[target.clone(), intrinsic(2)],
                        &intrinsic(1),
                    )
            }
            "get_Target" if !generic => self.weak_signature(method, args, &[], &target),
            "set_Target" if !generic => {
                self.weak_signature(method, args, std::slice::from_ref(&target), &intrinsic(1))
            }
            "get_IsAlive" | "get_TrackResurrection" if !generic => {
                self.weak_signature(method, args, &[], &intrinsic(2))
            }
            "SetTarget" if generic => {
                self.weak_signature(method, args, std::slice::from_ref(&target), &intrinsic(1))
            }
            "TryGetTarget" if generic => self.weak_signature(
                method,
                args,
                &[Shape::ByRef(element.clone())],
                &intrinsic(2),
            ),
            _ => false,
        };
        if !valid {
            return Err(unsupported(method));
        }
        match method.name.as_str() {
            ".ctor" => {
                if !self.value_fits(&args[1], &element)? {
                    return Err(invalid("weak target generic identity").into());
                }
                self.heap.initialize_managed_weak(
                    owner,
                    object(&args[1])?,
                    args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) != 0,
                )?;
                Ok(None)
            }
            "set_Target" | "SetTarget" => {
                if !self.value_fits(&args[1], &element)? {
                    return Err(invalid("weak target generic identity").into());
                }
                self.heap
                    .set_managed_weak_target(owner, object(&args[1])?)?;
                Ok(None)
            }
            "get_Target" => Ok(Some(value(self.heap.managed_weak_target(owner)?))),
            "get_IsAlive" => Ok(Some(Value::I32(i32::from(
                self.heap.managed_weak_target(owner)?.is_some(),
            )))),
            "get_TrackResurrection" => Ok(Some(Value::I32(i32::from(
                self.heap.managed_weak_tracks_resurrection(owner)?,
            )))),
            "TryGetTarget" => {
                let Value::ByRef(output) = &args[1] else {
                    return Err(invalid("TryGetTarget output must be a managed byref").into());
                };
                let target = self.heap.managed_weak_target(owner)?;
                self.write_byref(output, value(target))?;
                Ok(Some(Value::I32(i32::from(target.is_some()))))
            }
            _ => Err(unsupported(method)),
        }
    }

    fn weak_table_call(
        &mut self,
        method: &ExternalMethod,
        args: &[Value],
        owner: ObjectRef,
    ) -> VmResult<Option<Value>> {
        let key_type = method.owner.generic_args[0].clone();
        let value_type = method.owner.generic_args[1].clone();
        let key = Shape::Type(key_type.clone());
        let result = Shape::Type(value_type.clone());
        let mut callback = self.builtin_type(
            "System.Runtime.CompilerServices.ConditionalWeakTable`2+CreateValueCallback",
        );
        callback.generic_args = method.owner.generic_args.clone();
        let mut factory = self.builtin_type("System.Func`2");
        factory.generic_args = (vec![key_type.clone(), value_type.clone()]).into();
        let value_overload = method.name == "GetOrAdd"
            && self.weak_signature(method, args, &[key.clone(), result.clone()], &result);
        let factory_overload = method.name == "GetOrAdd"
            && self.weak_signature(method, args, &[key.clone(), Shape::Type(factory)], &result);
        let argument_overload = if method.name == "GetOrAdd" && method.method_args.len() == 1 {
            let argument = method.method_args[0].clone();
            let mut factory = self.builtin_type("System.Func`3");
            factory.generic_args = (vec![key_type.clone(), argument.clone(), value_type.clone()]).into();
            self.weak_signature_generic(
                method,
                args,
                &[key.clone(), Shape::Type(factory), Shape::Type(argument)],
                &result,
                1,
            )
        } else {
            false
        };
        let valid = match method.name.as_str() {
            ".ctor" | "Clear" => self.weak_signature(method, args, &[], &intrinsic(1)),
            "Add" | "AddOrUpdate" => {
                self.weak_signature(method, args, &[key.clone(), result.clone()], &intrinsic(1))
            }
            "TryAdd" => {
                self.weak_signature(method, args, &[key.clone(), result.clone()], &intrinsic(2))
            }
            "Remove" => {
                self.weak_signature(method, args, std::slice::from_ref(&key), &intrinsic(2))
                    || self.weak_signature(
                        method,
                        args,
                        &[key.clone(), Shape::ByRef(value_type.clone())],
                        &intrinsic(2),
                    )
            }
            "GetOrAdd" => value_overload || factory_overload || argument_overload,
            "TryGetValue" => self.weak_signature(
                method,
                args,
                &[key.clone(), Shape::ByRef(value_type.clone())],
                &intrinsic(2),
            ),
            "GetValue" => {
                self.weak_signature(method, args, &[key.clone(), Shape::Type(callback)], &result)
            }
            "GetOrCreateValue" => {
                self.weak_signature(method, args, std::slice::from_ref(&key), &result)
            }
            _ => false,
        };
        if !valid {
            return Err(unsupported(method));
        }
        if method.name == ".ctor" {
            self.heap.initialize_ephemeron_table(owner)?;
            return Ok(None);
        }
        if method.name == "Clear" {
            self.heap.ephemeron_clear(owner)?;
            return Ok(None);
        }
        if (factory_overload || argument_overload) && matches!(args[2], Value::Null) {
            return Err(null("valueFactory").into());
        }
        let key = object(&args[1])?.ok_or_else(|| null("key"))?;
        if !self.value_fits(&args[1], &key_type)? {
            return Err(invalid("conditional weak table key identity").into());
        }
        if method.name == "GetValue" && matches!(args[2], Value::Null) {
            return Err(null("createValueCallback").into());
        }
        match method.name.as_str() {
            "Add" | "TryAdd" | "AddOrUpdate" => {
                if !self.value_fits(&args[2], &value_type)? {
                    return Err(invalid("conditional weak table value identity").into());
                }
                let inserted = self.heap.ephemeron_insert(
                    owner,
                    key,
                    object(&args[2])?,
                    method.name == "AddOrUpdate",
                )?;
                if !inserted && method.name == "Add" {
                    return Err(
                        managed("System.ArgumentException", "key is already present").into(),
                    );
                }
                Ok((method.name == "TryAdd").then_some(Value::I32(i32::from(inserted))))
            }
            "Remove" => {
                if args.len() == 3 {
                    let Value::ByRef(output) = &args[2] else {
                        return Err(invalid("Remove output must be a managed byref").into());
                    };
                    let found = self.heap.ephemeron_get(owner, key)?;
                    self.write_byref(output, value(found.flatten()))?;
                }
                Ok(Some(Value::I32(i32::from(
                    self.heap.ephemeron_remove(owner, key)?,
                ))))
            }
            "TryGetValue" => {
                let Value::ByRef(output) = &args[2] else {
                    return Err(invalid("TryGetValue output must be a managed byref").into());
                };
                let found = self.heap.ephemeron_get(owner, key)?;
                self.write_byref(output, value(found.flatten()))?;
                Ok(Some(Value::I32(i32::from(found.is_some()))))
            }
            "GetValue" | "GetOrCreateValue" | "GetOrAdd" => {
                if value_overload && !self.value_fits(&args[2], &value_type)? {
                    return Err(invalid("conditional weak table value identity").into());
                }
                if argument_overload && !self.value_fits(&args[3], &method.method_args[0])? {
                    return Err(invalid("conditional weak table factory argument identity").into());
                }
                if let Some(found) = self.heap.ephemeron_get(owner, key)? {
                    return Ok(Some(value(found)));
                }
                let created = if value_overload {
                    args[2].clone()
                } else if method.name == "GetValue" || factory_overload || argument_overload {
                    let mut inputs = vec![Value::Object(key)];
                    if argument_overload {
                        inputs.push(args[3].clone());
                    }
                    self.async_invoke_delegate(args[2].clone(), inputs)?
                        .ok_or_else(|| invalid("conditional weak table factory returned void"))?
                } else {
                    self.weak_create_default(&value_type)?
                };
                let _created_root = object(&created)?
                    .map(|created| self.heap.root(created))
                    .transpose()?;
                if !self.value_fits(&created, &value_type)? {
                    return Err(invalid("CreateValueCallback returned an incompatible type").into());
                }
                // A callback can reenter this table or hand the domain to an
                // OS thread that inserts the same key. The stored winner is
                // authoritative; callback execution is not under a table lock.
                if let Some(found) = self.heap.ephemeron_get(owner, key)? {
                    return Ok(Some(value(found)));
                }
                self.heap
                    .ephemeron_insert(owner, key, object(&created)?, false)?;
                Ok(Some(created))
            }
            _ => Err(unsupported(method)),
        }
    }

    pub(super) fn weak_create_default(&mut self, ty: &TypeHandle) -> VmResult<Value> {
        if ty.is_builtin() && *ty != TypeHandle::builtin(28) {
            let name = self.base_type_name(ty)?;
            // These selected builtins have public, parameterless constructors.
            // Route through the same initializer as ordinary newobj, retaining
            // the new receiver across any constructor collection or callback.
            if matches!(
                name.as_str(),
                "System.Collections.Generic.List`1"
                    | "System.Collections.Generic.Dictionary`2"
                    | "System.Collections.Generic.Queue`1"
                    | "System.Collections.Generic.Stack`1"
                    | "System.Collections.Generic.HashSet`1"
                    | "System.Collections.Generic.LinkedList`1"
                    | "System.Collections.Generic.PriorityQueue`2"
                    | "System.Collections.Generic.SortedSet`1"
                    | "System.Collections.Generic.SortedDictionary`2"
                    | "System.Collections.Generic.SortedList`2"
                    | "System.Collections.Concurrent.ConcurrentQueue`1"
                    | "System.Collections.Concurrent.ConcurrentStack`1"
                    | "System.Collections.Concurrent.ConcurrentBag`1"
                    | "System.Collections.Concurrent.ConcurrentDictionary`2"
                    | "System.Text.StringBuilder"
                    | "System.IO.MemoryStream"
                    | "System.Diagnostics.Stopwatch"
                    | "System.Threading.AsyncLocal`1"
                    | "System.Threading.ThreadLocal`1"
                    | "System.Lazy`1"
                    | "System.Threading.CancellationTokenSource"
                    | "System.Threading.ManualResetEventSlim"
                    | "System.Threading.ReaderWriterLockSlim"
                    | "System.Threading.Mutex"
                    | "System.Threading.Tasks.TaskCompletionSource`1"
                    | TABLE
            ) {
                let object = self.new_object(ty)?;
                let _root = self.heap.root(object)?;
                let constructor = ExternalMethod {
                    owner: ty.clone(),
                    name: ".ctor".into(),
                    assembly: usize::MAX,
                    method_args: vec![],
                    method_token: None,
                    signature: MethodSig {
                        has_this: true,
                        explicit_this: false,
                        generic_arity: 0,
                        calling_convention: 0,
                        sentinel: None,
                        params: vec![],
                        return_type: TypeSig::Void,
                    },
                };
                self.call_external(&constructor, &[Value::Object(object)])?;
                return Ok(Value::Object(object));
            }
            if matches!(name.as_str(), "System.String" | WEAK | GENERIC) || name.ends_with(']') {
                return Err(managed(
                    "System.MissingMethodException",
                    "matching public parameterless constructor not found",
                )
                .into());
            }
            return Err(Error::Unsupported(format!(
                "ConditionalWeakTable.GetOrCreateValue default constructor for {name}"
            ))
            .into());
        }
        if !ty.is_builtin() {
            let assembly = self.assembly(ty.assembly)?;
            let definition = assembly.type_def(ty.token)?;
            if definition.flags & 0x80 != 0 {
                return Err(managed(
                    "System.MissingMethodException",
                    "cannot instantiate an abstract or interface type",
                )
                .into());
            }
            // Validate availability before Activator allocates/registers the
            // instance. Missing/private constructors must not leave a newly
            // finalizable object whose constructor could never be invoked.
            let mut public_default = false;
            for token in &definition.methods {
                let method = assembly.method(*token)?;
                if method.name == ".ctor"
                    && method.flags & 7 == 6
                    && method.signature.has_this
                    && method.signature.params.is_empty()
                {
                    public_default = true;
                    break;
                }
            }
            if !public_default {
                return Err(managed(
                    "System.MissingMethodException",
                    "matching public parameterless constructor not found",
                )
                .into());
            }
        }
        let method = ExternalMethod {
            owner: self.builtin_type("System.Activator"),
            name: "CreateInstance".into(),
            assembly: usize::MAX,
            method_args: vec![ty.clone()],
            method_token: None,
            signature: MethodSig {
                has_this: false,
                explicit_this: false,
                generic_arity: 1,
                calling_convention: 0,
                sentinel: None,
                params: vec![],
                return_type: TypeSig::MVar(0),
            },
        };
        self.call_external(&method, &[])?
            .ok_or_else(|| invalid("Activator.CreateInstance returned void").into())
    }
}
