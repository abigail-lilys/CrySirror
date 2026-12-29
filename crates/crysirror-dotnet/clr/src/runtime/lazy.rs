//! `System.Lazy<T>`. All state lives in fields of the managed object. The
//! monitor of the object serializes the thread-safe mode, so a second thread
//! waits for the running factory and the same thread re-enters it.
use super::*;

const LAZY: &str = "System.Lazy`1";
const FACTORY: u32 = 0xf961_0001;
const VALUE: u32 = 0xf961_0002;
const FAILURE: u32 = 0xf961_0003;
const MODE: u32 = 0xf961_0004;
const RUNNING: u32 = 0xf961_0005;

const PUBLICATION_ONLY: i32 = 1;
const THREAD_SAFE: i32 = 2;

fn unsupported(method: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("Lazy intrinsic {} {:?}", method.name, method.signature)).into()
}

impl Runtime {
    pub(crate) fn lazy_call(&mut self, method: &ExternalMethod, args: &[Value]) -> Option<VmResult<Option<Value>>> {
        if self.base_type_name(&method.owner).ok()? != LAZY {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = self.lazy_call_inner(method, args);
        self.transient_roots.truncate(mark);
        Some(result)
    }

    fn lazy_field(&self, object: ObjectRef, token: u32) -> Result<Option<Value>> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => Ok(fields.get(&FieldHandle::new(usize::MAX, token, ty.clone())).cloned()),
            _ => Err(invalid("Lazy receiver is not an instance")),
        }
    }

    fn lazy_store(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        let ObjectData::Instance { ty, fields } = self.heap.get_mut(object)? else {
            return Err(invalid("Lazy receiver is not an instance"));
        };
        fields.insert(FieldHandle::new(usize::MAX, token, ty.clone()), value);
        Ok(())
    }

    fn lazy_call_inner(&mut self, method: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        let sig = &method.signature;
        if !sig.has_this || sig.explicit_this || sig.generic_arity != 0 || sig.calling_convention != 0
            || sig.sentinel.is_some() || args.len() != sig.params.len() + 1 || method.owner.generic_args.len() != 1
        {
            return Err(unsupported(method));
        }
        let receiver = self.deref(&args[0])?;
        if matches!(receiver, Value::Null) {
            return Err(managed("System.NullReferenceException", "null Lazy receiver").into());
        }
        let object = receiver.as_object()?;
        let element = method.owner.generic_args[0].clone();
        match (method.name.as_str(), sig.params.len()) {
            (".ctor", 0..=2) => {
                let mut factory_type = self.builtin_type("System.Func`1");
                factory_type.generic_args = (vec![element.clone()]).into();
                let mode_type = self.builtin_type("System.Threading.LazyThreadSafetyMode");
                let boolean = self.builtin_type("System.Boolean");
                let mut mode = THREAD_SAFE;
                for (i, (param, value)) in sig.params.iter().zip(&args[1..]).enumerate() {
                    let ty = self.resolve_sig(method.assembly, param, &method.owner.generic_args, &method.method_args)?;
                    if ty == factory_type && i == 0 {
                        if matches!(value, Value::Null) {
                            return Err(managed("System.ArgumentNullException", "valueFactory").into());
                        }
                        self.lazy_store(object, FACTORY, value.clone())?;
                    } else if *param == TypeSig::Var(0) && sig.params.len() == 1 {
                        self.lazy_store(object, VALUE, value.clone())?;
                    } else if ty == boolean && i + 1 == sig.params.len() {
                        mode = if value.as_i32()? != 0 { THREAD_SAFE } else { 0 };
                    } else if ty == mode_type && i + 1 == sig.params.len() {
                        mode = value.as_i32()?;
                        if !(0..=THREAD_SAFE).contains(&mode) {
                            return Err(managed("System.ArgumentOutOfRangeException", "mode").into());
                        }
                    } else {
                        return Err(unsupported(method));
                    }
                }
                self.lazy_store(object, MODE, Value::I32(mode))?;
                Ok(None)
            }
            ("get_Value", 0) => self.lazy_value(object, &element).map(Some),
            ("get_IsValueCreated", 0) => Ok(Some(Value::I32(i32::from(self.lazy_field(object, VALUE)?.is_some())))),
            ("GetType" | "GetHashCode" | "Equals", _) => self.object_call(method, args),
            _ => Err(unsupported(method)),
        }
    }

    fn lazy_value(&mut self, object: ObjectRef, element: &TypeHandle) -> VmResult<Value> {
        if let Some(value) = self.lazy_field(object, VALUE)? {
            return Ok(value);
        }
        let mode = self.lazy_field(object, MODE)?.ok_or_else(|| invalid("Lazy was not constructed"))?.as_i32()?;
        if mode != THREAD_SAFE {
            return self.lazy_create(object, element, mode);
        }
        self.monitor_acquire(object, None)?;
        let result = self.lazy_create(object, element, mode);
        self.monitor_exit(object)?;
        result
    }

    fn lazy_create(&mut self, object: ObjectRef, element: &TypeHandle, mode: i32) -> VmResult<Value> {
        // Another thread may have finished while this one waited.
        if let Some(value) = self.lazy_field(object, VALUE)? {
            return Ok(value);
        }
        if let Some(failure) = self.lazy_field(object, FAILURE)? {
            return Err(Trap::Exception(failure.as_object()?));
        }
        let factory = self.lazy_field(object, FACTORY)?;
        if mode != PUBLICATION_ONLY {
            if self.lazy_field(object, RUNNING)?.is_some_and(|v| v != Value::I32(0)) {
                return Err(managed(
                    "System.InvalidOperationException",
                    "ValueFactory attempted to access the Value property of this instance.",
                )
                .into());
            }
            self.lazy_store(object, RUNNING, Value::I32(1))?;
        }
        let from_factory = factory.is_some();
        let result = match factory {
            None => self.weak_create_default(element),
            Some(factory) => self.lazy_invoke(factory),
        };
        if mode != PUBLICATION_ONLY {
            self.lazy_store(object, RUNNING, Value::I32(0))?;
        }
        match result {
            Ok(value) => {
                // Without exclusion the first finished factory wins.
                if let Some(first) = self.lazy_field(object, VALUE)? {
                    return Ok(first);
                }
                self.lazy_store(object, VALUE, value.clone())?;
                self.lazy_store(object, FACTORY, Value::Null)?;
                Ok(value)
            }
            Err(Trap::Exception(e)) => {
                // Only a factory's exception is remembered, not one of T's
                // constructor.
                if from_factory && mode != PUBLICATION_ONLY {
                    self.lazy_store(object, FAILURE, Value::Object(e))?;
                }
                Err(Trap::Exception(e))
            }
            Err(other) => Err(other),
        }
    }

    fn lazy_invoke(&mut self, factory: Value) -> VmResult<Value> {
        let method = ExternalMethod {
            owner: self.value_type(&factory)?,
            name: "Invoke".into(),
            signature: MethodSig {
                has_this: true,
                explicit_this: false,
                generic_arity: 0,
                params: vec![],
                return_type: TypeSig::Var(0),
                calling_convention: 0,
                sentinel: None,
            },
            assembly: 0,
            method_args: vec![],
            method_token: None,
        };
        self.delegate_call(&method, &[factory])?.ok_or_else(|| invalid("Lazy value factory returned void").into())
    }
}
