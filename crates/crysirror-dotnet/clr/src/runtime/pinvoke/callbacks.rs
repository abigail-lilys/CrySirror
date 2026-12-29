//! Fixed reverse-P/Invoke thunks. Addresses are never reused: a native-held
//! stale pointer can never acquire another delegate. A thunk does not root its
//! target; a live managed caller must keep the delegate alive, as on the CLR.
use super::text_arrays::{ArrayPlan, TextEncoding};
use super::*;
use crate::heap::NativeValueLayout;
use std::cell::RefCell;
mod references;
// Mutex storage also compiles on targets without native atomic64 support.
// This lock is held only to read/update an error counter, never across FFI or
// managed execution; the actual reverse-call backend remains target-gated.
struct FailureCounter(Mutex<u64>);
impl FailureCounter {
    fn new() -> Self {
        Self(Mutex::new(0))
    }
    fn load(&self) -> u64 {
        *self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
    fn increment(&self) {
        let mut value = self.0.lock().unwrap_or_else(|error| error.into_inner());
        *value = value.wrapping_add(1);
    }
}
#[cfg(test)]
mod dev25_tests;
#[cfg(all(
    test,
    target_arch = "x86_64",
    target_os = "linux",
    target_pointer_width = "64"
))]
mod dev27_tests;

pub(super) const CAPACITY: usize = 256;
const MAX_DEPTH: usize = 64;
const NATIVE_FUNCTION: u32 = 0xf9e3_0001;

#[derive(Clone)]
struct Part {
    kind: NativeKind,
    ty: TypeHandle,
    layout: Option<NativeValueLayout>,
    custom: Option<custom::CustomPlan>,
    text: Option<TextEncoding>,
    array: Option<ArrayPlan>,
    by_ref: bool,
    input: bool,
    output: bool,
    blittable: bool,
}

// Custom-marshaled byrefs are distinct managed homes even when the native
// caller aliases two pointer slots. Native homes are read before managed entry
// and written in parameter order; no borrowed native pointer escapes this
// invocation or enters managed reference storage.
struct CustomHome {
    instance: Value,
    value: Value,
    pointer: usize,
    address: usize,
    by_ref: bool,
    input: bool,
    output: bool,
}

struct RefHome {
    part: Part,
    reference: ManagedByRef,
    address: usize,
}

enum OutputHome {
    Custom(CustomHome),
    Converted(RefHome),
    Reference(references::ReferenceHome),
}
#[derive(Clone)]
pub(super) struct Signature {
    parameters: Vec<Part>,
    result: Part,
    invocation: MethodSig,
    token: Option<u32>,
    flags: u16,
    deferred_error: Option<Error>,
}
struct Binding {
    object: ObjectRef,
    signature: Signature,
    failures: Arc<FailureCounter>,
}
#[derive(Default)]
struct Pool {
    entries: Vec<Arc<Binding>>,
}
static POOL: OnceLock<Mutex<Pool>> = OnceLock::new();
fn pool() -> &'static Mutex<Pool> {
    POOL.get_or_init(|| Mutex::new(Pool::default()))
}

struct Context {
    runtime: *mut Runtime,
    heap: u64,
    failure: Option<Trap>,
    external: Option<Arc<FailureCounter>>,
    sequence: u64,
}
thread_local! { static CONTEXTS: RefCell<Vec<*mut Context>> = const { RefCell::new(Vec::new()) }; }

pub(super) struct Scope {
    context: Box<Context>,
    active: bool,
}
impl Scope {
    pub fn enter(vm: &mut Runtime) -> Result<Self> {
        let heap = vm.heap.id();
        let external = pool()
            .lock()
            .map_err(|_| Error::Host("native callback registry is poisoned".into()))?
            .entries
            .iter()
            .find(|entry| u64::from(entry.object.heap_id) == heap)
            .map(|entry| entry.failures.clone());
        let sequence = external.as_ref().map_or(0, |counter| counter.load());
        let mut scope = Self {
            context: Box::new(Context {
                runtime: vm,
                heap,
                failure: None,
                external,
                sequence,
            }),
            active: false,
        };
        CONTEXTS.with(|contexts| -> Result<()> {
            let mut contexts = contexts.borrow_mut();
            if contexts.len() >= MAX_DEPTH {
                return Err(Error::ResourceLimit(
                    "native callback nesting exceeds 64 scopes".into(),
                ));
            }
            contexts
                .try_reserve(1)
                .map_err(|e| Error::ResourceLimit(e.to_string()))?;
            contexts.push(&mut *scope.context);
            Ok(())
        })?;
        scope.active = true;
        Ok(scope)
    }
    pub fn finish(mut self) -> Option<Trap> {
        self.leave();
        self.context.failure.take().or_else(|| self.context.external.as_ref()
            .filter(|counter| counter.load() != self.context.sequence)
            .map(|_| Error::Unsupported("a native callback ran on a foreign thread, outside its domain, or after its delegate died".into()).into()))
    }
    fn leave(&mut self) {
        if self.active {
            CONTEXTS.with(|contexts| {
                let removed = contexts.borrow_mut().pop();
                debug_assert_eq!(removed, Some(&mut *self.context as *mut _));
            });
            self.active = false;
        }
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        self.leave();
    }
}

#[repr(C)]
struct Frame {
    integer: [u64; 6],
    float: [u64; 8],
    stack: *const u64,
    integer_return: [u64; 2],
    float_return: [u64; 2],
}

impl Runtime {
    fn native_delegate_error(&mut self, parameter: &str, message: &str) -> Trap {
        self.reflection_instantiation_error("System.ArgumentException", message, Some(parameter))
    }

    pub(super) fn native_callback_signature(&mut self, ty: &TypeHandle) -> VmResult<Signature> {
        if !abi::TYPED_AVAILABLE {
            return Err(Error::Unsupported(
                "native callbacks require the Linux x86-64 System V backend".into(),
            )
            .into());
        }
        if !self.delegate_type(ty)?
            || matches!(
                self.base_type_name(ty)?.as_str(),
                "System.Delegate" | "System.MulticastDelegate"
            )
        {
            return Err(self.native_delegate_error("t", "Type must be a concrete delegate."));
        }
        if !ty.generic_args.is_empty() || self.reflection_contains_generic_parameters(ty)? {
            return Err(
                self.native_delegate_error("delegate", "The delegate type must not be generic.")
            );
        }
        let (invocation, token) = if ty.is_builtin() {
            if !matches!(
                self.base_type_name(ty)?.as_str(),
                "System.Action" | "System.Threading.ThreadStart"
            ) {
                return Err(Error::Unsupported(
                    "native callback builtin delegate signature".into(),
                )
                .into());
            }
            (
                MethodSig {
                    has_this: true,
                    explicit_this: false,
                    generic_arity: 0,
                    return_type: TypeSig::Void,
                    params: vec![],
                    calling_convention: 0,
                    sentinel: None,
                },
                None,
            )
        } else {
            let image = self.assembly(ty.assembly)?;
            let method = image
                .type_def(ty.token)?
                .methods
                .iter()
                .filter_map(|&token| image.method(token).ok())
                .find(|m| m.name == "Invoke" && m.signature.has_this)
                .ok_or_else(|| invalid("delegate has no Invoke method"))?;
            (method.signature.clone(), Some(method.token))
        };
        if invocation.generic_arity != 0
            || invocation.sentinel.is_some()
            || invocation.params.len() > 64
        {
            return Err(Error::Unsupported(
                "generic, vararg or over-64-argument native callback".into(),
            )
            .into());
        }
        let mut flags = CALLCONV_CDECL;
        if !ty.is_builtin() {
            let image = self.assembly(ty.assembly)?;
            for attribute in image.custom_attributes_for(ty.token) {
                if image.custom_attribute_type_name(attribute)?
                    != "System.Runtime.InteropServices.UnmanagedFunctionPointerAttribute"
                {
                    continue;
                }
                let decoded = crate::metadata::decode_custom_attribute(
                    &attribute.value,
                    &[crate::metadata::AttributeType::I4],
                    |name| {
                        Ok(crate::metadata::AttributeType::Enum {
                            name: name.to_owned(),
                            underlying: Box::new(crate::metadata::AttributeType::I4),
                        })
                    },
                )?;
                let convention = match decoded.fixed_arguments.first().map(|a| &a.value) {
                    Some(crate::metadata::AttributeValueData::Scalar(
                        crate::metadata::Constant::I4(value),
                    )) => *value,
                    _ => return Err(invalid("UnmanagedFunctionPointer calling convention").into()),
                };
                if !matches!(convention, 1..=3) {
                    return Err(
                        Error::Unsupported("native callback calling convention".into()).into(),
                    );
                }
                for named in decoded.named_arguments {
                    match (named.name.as_str(), named.value.value) {
                        (
                            "CharSet",
                            crate::metadata::AttributeValueData::Scalar(
                                crate::metadata::Constant::I4(3),
                            ),
                        ) => flags |= CHARSET_UNICODE,
                        (
                            "SetLastError",
                            crate::metadata::AttributeValueData::Scalar(
                                crate::metadata::Constant::Bool(true),
                            ),
                        ) => flags |= SET_LAST_ERROR,
                        (
                            "CharSet",
                            crate::metadata::AttributeValueData::Scalar(
                                crate::metadata::Constant::I4(0..=4),
                            ),
                        ) => {}
                        (
                            _,
                            crate::metadata::AttributeValueData::Scalar(
                                crate::metadata::Constant::Bool(false),
                            ),
                        ) => {}
                        _ => {
                            return Err(Error::Unsupported(
                                "native callback UnmanagedFunctionPointer option".into(),
                            )
                            .into())
                        }
                    }
                }
            }
        }
        let wide = flags & CHARSET_MASK == CHARSET_UNICODE;
        let mut parts = Vec::new();
        let mut deferred_error = None;
        for (index, sig) in std::iter::once(&invocation.return_type)
            .chain(invocation.params.iter())
            .enumerate()
        {
            let (sig, by_ref) = match sig {
                TypeSig::ByRef(inner) => {
                    if index == 0 {
                        deferred_error.get_or_insert_with(|| managed(
                            "System.Runtime.InteropServices.MarshalDirectiveException",
                            "Cannot marshal 'return value': Invalid managed/unmanaged type combination.",
                        ));
                    }
                    (&**inner, true)
                }
                _ => (sig, false),
            };
            if matches!(sig, TypeSig::ByRef(_) | TypeSig::Pinned(_)) {
                return Err(Error::Unsupported(
                    "native callback ref/out values need scoped native-frame alias leases".into(),
                )
                .into());
            }
            let part_ty = self.resolve_sig(ty.assembly, sig, &[], &[])?;
            let parameter_flags = token
                .and_then(|token| {
                    self.assembly(ty.assembly)
                        .ok()?
                        .params
                        .iter()
                        .find(|p| p.method == token && usize::from(p.sequence) == index)
                        .map(|p| p.flags)
                })
                .unwrap_or(0);
            let descriptor = token.and_then(|token| {
                let image = self.assembly(ty.assembly).ok()?;
                let parameter = image
                    .params
                    .iter()
                    .find(|p| p.method == token && usize::from(p.sequence) == index)?;
                image
                    .field_marshals
                    .iter()
                    .find(|m| m.parent == parameter.token)
                    .map(|m| m.native_type.clone())
            });
            let custom = if descriptor
                .as_ref()
                .is_some_and(|d| d.first() == Some(&0x2c))
            {
                let method = ExternalMethod {
                    owner: ty.clone(),
                    name: "Invoke".into(),
                    signature: invocation.clone(),
                    assembly: ty.assembly,
                    method_args: vec![],
                    method_token: token,
                };
                Some(self.native_custom_plan(&method, sig, descriptor.as_deref().unwrap())?)
            } else {
                None
            };
            let mut kind = if custom.is_some() {
                NativeKind::NativeInt
            } else {
                self.native_kind(ty.assembly, sig, &[], &[], wide || descriptor.is_some())?
            };
            let text = if matches!(kind, NativeKind::String | NativeKind::Builder) {
                Some(TextEncoding::from_descriptor(wide, descriptor.as_deref())?)
            } else {
                None
            };
            let array = if kind == NativeKind::Array {
                if index == 0 {
                    deferred_error.get_or_insert_with(|| managed(
                        "System.Runtime.InteropServices.MarshalDirectiveException",
                        "Cannot marshal 'return value': Invalid managed/unmanaged type combination.",
                    ));
                    None
                } else {
                    let method = ExternalMethod {
                        owner: ty.clone(),
                        name: "Invoke".into(),
                        signature: invocation.clone(),
                        assembly: ty.assembly,
                        method_args: vec![],
                        method_token: token,
                    };
                    Some(self.native_array_plan(&method, sig, descriptor.as_deref(), wide)?)
                }
            } else {
                None
            };
            if custom.is_none() && text.is_none() && array.is_none() && kind != NativeKind::Array {
                if let Some(descriptor) = descriptor {
                    kind = layout::descriptor_kind(kind, &descriptor)?;
                }
            }
            if let NativeKind::Handle(family) = kind {
                let message = if index == 0 {
                    "Cannot marshal 'return value': SafeHandles cannot be returned from managed to unmanaged.".to_owned()
                } else {
                    format!("Cannot marshal 'parameter #{index}': {} cannot be marshaled from unmanaged to managed.",
                        if family == Family::Safe { "SafeHandles" } else { "CriticalHandles" })
                };
                deferred_error.get_or_insert_with(|| {
                    managed(
                        "System.Runtime.InteropServices.MarshalDirectiveException",
                        &message,
                    )
                });
            }
            if index != 0 && kind == NativeKind::Void {
                return Err(managed(
                    "System.Runtime.InteropServices.MarshalDirectiveException",
                    "A native callback parameter cannot be Void.",
                )
                .into());
            }
            let layout = if kind == NativeKind::Structure {
                Some(self.pinvoke_struct_layout(&part_ty)?)
            } else {
                None
            };
            let blittable = if by_ref
                && custom.is_none()
                && text.is_none()
                && array.is_none()
                && !matches!(
                    kind,
                    NativeKind::Delegate | NativeKind::Handle(_) | NativeKind::Array
                )
                && part_ty != TypeHandle::builtin(2)
            {
                if let Some(native_layout) = &layout {
                    self.pinvoke_is_blittable(&part_ty)?
                        && layout::same_storage(
                            native_layout,
                            &self.reference_free_value_layout(&part_ty)?,
                        )
                } else {
                    layout::same_storage(
                        &layout::scalar_layout(kind)?,
                        &self.reference_free_value_layout(&part_ty)?,
                    )
                }
            } else {
                false
            };
            if blittable {
                // read_byref can run through an immutable Runtime borrow, so
                // its codec must be validated before publishing a native ref.
                self.memory_view_layout(&part_ty)?;
            }
            // CSTR/UTF8 strings and delegates use CLR's c_fInOnly rule for
            // by-value arguments. Their [Out] metadata neither suppresses the
            // input conversion nor permits copyback into the caller's buffer.
            let force_input = !by_ref
                && custom.is_none()
                && (kind == NativeKind::Delegate
                    || kind == NativeKind::String && matches!(text, Some(TextEncoding::Utf8)));
            parts.push(Part {
                kind,
                ty: part_ty,
                layout,
                custom,
                text,
                array,
                by_ref,
                input: force_input || parameter_flags & 1 != 0 || parameter_flags & 2 == 0,
                output: !force_input
                    && (parameter_flags & 2 != 0
                        || (by_ref || kind == NativeKind::Builder) && parameter_flags & 1 == 0),
                blittable,
            });
        }
        let result = parts.remove(0);
        Ok(Signature {
            parameters: parts,
            result,
            invocation,
            token,
            flags,
            deferred_error,
        })
    }

    pub(super) fn native_callback_pointer(
        &mut self,
        value: &Value,
        ty: &TypeHandle,
    ) -> VmResult<usize> {
        if matches!(value, Value::Null) {
            return Ok(0);
        }
        let object = value.as_object()?;
        let actual = self.object_type_data(self.heap.get(object)?);
        if !self.type_assignable(&actual, ty)? {
            return Err(invalid("native delegate argument type mismatch").into());
        }
        if let ObjectData::Delegate { invocations, .. } = self.heap.get(object)? {
            if invocations.len() == 1
                && invocations[0].method.assembly == usize::MAX
                && invocations[0].method.token == NATIVE_FUNCTION
            {
                return Ok(invocations[0].target.as_native_int()? as usize);
            }
        }
        let signature = self.native_callback_signature(&actual)?;
        let mut table = pool()
            .lock()
            .map_err(|_| Error::Host("native callback registry is poisoned".into()))?;
        if let Some(index) = table
            .entries
            .iter()
            .position(|entry| entry.object == object)
        {
            return thunk(index);
        }
        if table.entries.len() == CAPACITY {
            return Err(Error::ResourceLimit(
                "native callback thunk capacity of 256 permanent addresses is exhausted".into(),
            )
            .into());
        }
        table
            .entries
            .try_reserve(1)
            .map_err(|e| Error::ResourceLimit(e.to_string()))?;
        let failures = table
            .entries
            .iter()
            .find(|entry| entry.object.heap_id == object.heap_id)
            .map(|entry| entry.failures.clone())
            .unwrap_or_else(|| Arc::new(FailureCounter::new()));
        let index = table.entries.len();
        table.entries.push(Arc::new(Binding {
            object,
            signature,
            failures,
        }));
        thunk(index)
    }

    fn callback_decode(&mut self, part: &Part, data: &[u8]) -> Result<Value> {
        if let Some(layout) = &part.layout {
            let mut value = self.default_value(&part.ty)?;
            self.pinvoke_decode_value(&part.ty, layout, data, &mut value)?;
            self.pinvoke_normalize_values(&part.ty, &mut value, true)?;
            Ok(value)
        } else {
            let mut word = [0; 8];
            word[..data.len().min(8)].copy_from_slice(&data[..data.len().min(8)]);
            let mut value = unmarshal_word(u64::from_ne_bytes(word) as usize, part.kind)?;
            if part.ty == TypeHandle::builtin(2) {
                value = Value::I32(i32::from(value.as_i32()? != 0));
            }
            Ok(value)
        }
    }

    unsafe fn native_callback_invoke(
        &mut self,
        binding: &Binding,
        frame: &mut Frame,
    ) -> VmResult<()> { unsafe {
        use crate::resource_limits::{check_limit, checked_add};
        // CLR creates function-pointer identity before constructing the reverse
        // stub. Unsupported managed/unmanaged combinations fail on invocation.
        if let Some(error) = &binding.signature.deferred_error {
            return Err(error.clone().into());
        }
        let mut bytes = std::mem::size_of::<Frame>();
        for part in binding
            .signature
            .parameters
            .iter()
            .chain(std::iter::once(&binding.signature.result))
        {
            let size = part.layout.as_ref().map_or(8, |layout| layout.size);
            check_limit(
                "single native callback allocation",
                self.resource_limits().max_native_allocation_bytes,
                size,
            )?;
            bytes = checked_add(bytes, size, "native callback marshaling")?;
            if part.by_ref {
                bytes = checked_add(bytes, 8, "native callback pointer home")?;
            }
        }
        self.native_marshaling_reserve(bytes)?;
        let root_mark = self.transient_roots.len();
        let lease = match self.begin_native_callback_lease() {
            Ok(lease) => lease,
            Err(error) => {
                self.native_marshaling_release(bytes);
                return Err(error.into());
            }
        };
        let mut dynamic = 0usize;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.native_callback_invoke_admitted(binding, frame, &lease, &mut dynamic)
        }));
        self.end_native_callback_lease(lease);
        self.native_marshaling_release(dynamic);
        self.native_marshaling_release(bytes);
        self.transient_roots.truncate(root_mark);
        match result {
            Ok(result) => result,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }}

    unsafe fn native_callback_invoke_admitted(
        &mut self,
        binding: &Binding,
        frame: &mut Frame,
        lease: &super::super::native_memory::NativeCallbackLease,
        dynamic: &mut usize,
    ) -> VmResult<()> { unsafe {
        let mut cleanup = Vec::<(Value, Value)>::new();
        let result = self.native_callback_invoke_body(binding, frame, &mut cleanup, lease, dynamic);
        if let Err(Trap::Exception(object)) = &result {
            self.transient_roots.push(Value::Object(*object));
        }
        let mut error = None;
        for (instance, value) in cleanup {
            let value = if let Value::ByRef(reference) = &value {
                match self.read_byref(reference) {
                    Ok(value) => value,
                    Err(failure) => {
                        if error.is_none() {
                            error = Some(failure.into());
                        }
                        continue;
                    }
                }
            } else {
                value
            };
            if !matches!(value, Value::Null) {
                if let Err(failure) =
                    self.native_custom_invoke(&instance, "CleanUpManagedData", value)
                {
                    if let Trap::Exception(object) = &failure {
                        self.transient_roots.push(Value::Object(*object));
                    }
                    if error.is_none() {
                        error = Some(failure);
                    }
                }
            }
        }
        match error {
            Some(error) => Err(error),
            None => result,
        }
    }}

    unsafe fn native_callback_invoke_body(
        &mut self,
        binding: &Binding,
        frame: &mut Frame,
        cleanup: &mut Vec<(Value, Value)>,
        lease: &super::super::native_memory::NativeCallbackLease,
        dynamic: &mut usize,
    ) -> VmResult<()> { unsafe {
        let _root = self.heap.root(binding.object)?;
        self.heap.sync_pins_from_native()?;
        self.sync_native_mirrors_from_native()?;
        let hidden = binding
            .signature
            .result
            .layout
            .as_ref()
            .map(abi::classify)
            .transpose()?
            .is_some_and(|classes| classes.is_none());
        // Capture ABI words first so LPArray SizeParamIndex can refer to a
        // later argument. Pointees remain live native homes and are read only
        // at their conversion point, after custom-marshaler factories.
        let raw_arguments = binding.signature.raw_arguments(frame, hidden)?;
        let mut args = Vec::with_capacity(binding.signature.parameters.len());
        let mut homes = Vec::new();
        let mut instances = Vec::new();
        for part in &binding.signature.parameters {
            instances.push(
                part.custom
                    .as_ref()
                    .map(|plan| self.native_custom_instance(plan))
                    .transpose()?,
            );
        }
        for ((part, instance), data) in binding
            .signature
            .parameters
            .iter()
            .zip(&instances)
            .zip(&raw_arguments)
        {
            let value = if let Some(instance) = instance {
                let address = usize::from_ne_bytes(
                    data[..8].try_into().expect("custom callback pointer word"),
                );
                if part.by_ref && address == 0 {
                    return Err(managed(
                        "System.NullReferenceException",
                        "Object reference not set to an instance of an object.",
                    )
                    .into());
                }
                // The native callback contract supplies a pointer-sized home.
                // Out-only homes are never read; a null slot is rejected above.
                let pointer = if !part.input {
                    0
                } else if part.by_ref {
                    std::ptr::read_unaligned(address as *const usize)
                } else {
                    address
                };
                let mut value = if pointer == 0 {
                    Value::Null
                } else {
                    self.native_custom_invoke(
                        instance,
                        "MarshalNativeToManaged",
                        Value::NativeInt(pointer as isize),
                    )?
                    .ok_or_else(|| invalid("reverse custom marshaler returned void"))?
                };
                self.transient_roots.push(value.clone());
                cleanup.push((instance.clone(), value.clone()));
                if !self.assignable(&value, &part.ty)? {
                    return Err(managed(
                        "System.InvalidCastException",
                        "Reverse custom marshaler returned an incompatible value.",
                    )
                    .into());
                }
                if part.by_ref {
                    let array = self.heap.allocate(ObjectData::Array {
                        element_type: part.ty.clone(),
                        lengths: vec![1],
                        lower_bounds: vec![0],
                        elements: vec![value].into(),
                    })?;
                    value = Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 });
                    self.transient_roots.push(value.clone());
                    cleanup.last_mut().expect("custom cleanup home").1 = value.clone();
                }
                homes.push(OutputHome::Custom(CustomHome {
                    instance: instance.clone(),
                    value: value.clone(),
                    pointer,
                    address,
                    by_ref: part.by_ref,
                    input: part.input,
                    output: part.output,
                }));
                value
            } else if part.text.is_some()
                || part.array.is_some()
                || part.kind == NativeKind::Delegate
            {
                let (value, home) = self.native_callback_reference_input(
                    part,
                    data,
                    &binding.signature,
                    &raw_arguments,
                    dynamic,
                )?;
                homes.push(OutputHome::Reference(home));
                value
            } else if part.by_ref {
                let address =
                    usize::from_ne_bytes(data[..8].try_into().expect("callback byref word"));
                let native_layout = match &part.layout {
                    Some(layout) => layout.clone(),
                    None => layout::scalar_layout(part.kind)?,
                };
                self.borrow_native_callback_region(lease, address, native_layout.size)?;
                if part.blittable {
                    Value::ByRef(ManagedByRef::Native {
                        address,
                        element: part.ty.clone().into(),
                        read_only: false,
                    })
                } else {
                    let value = if part.input {
                        let raw = self.native_memory_read(address, native_layout.size)?;
                        self.callback_decode(part, &raw)?
                    } else {
                        self.default_value(&part.ty)?
                    };
                    self.transient_roots.push(value.clone());
                    let array = self.heap.allocate(ObjectData::Array {
                        element_type: part.ty.clone(),
                        lengths: vec![1],
                        lower_bounds: vec![0],
                        elements: vec![value].into(),
                    })?;
                    let reference = ManagedByRef::ArrayElement { array, index: 0 };
                    homes.push(OutputHome::Converted(RefHome {
                        part: part.clone(),
                        reference: reference.clone(),
                        address,
                    }));
                    Value::ByRef(reference)
                }
            } else {
                self.callback_decode(part, &data)?
            };
            self.transient_roots.push(value.clone());
            args.push(value);
        }
        let return_instance = binding
            .signature
            .result
            .custom
            .as_ref()
            .map(|plan| self.native_custom_instance(plan))
            .transpose()?;
        let invocation = self.async_invoke_delegate(Value::Object(binding.object), args);
        if let Err(Trap::Exception(object)) = &invocation {
            self.transient_roots.push(Value::Object(*object));
        }
        // Mirror writes are observable even if the managed callback throws.
        let sync = self
            .heap
            .sync_pins_to_native()
            .and_then(|()| self.sync_native_mirrors_to_native());
        let result = invocation?;
        sync?;
        let part = &binding.signature.result;
        if part.kind == NativeKind::Void {
            if result.is_some() {
                return Err(invalid("void native callback returned a value").into());
            }
        } else {
            let mut result = result.ok_or_else(|| invalid("native callback returned no value"))?;
            self.transient_roots.push(result.clone());
            if let Some(instance) = return_instance {
                cleanup.push((instance.clone(), result.clone()));
                frame.integer_return[0] = if matches!(result, Value::Null) {
                    0
                } else {
                    self.native_custom_invoke(&instance, "MarshalManagedToNative", result)?
                        .ok_or_else(|| invalid("reverse custom return conversion returned void"))?
                        .as_native_int()? as u64
                };
            } else if part.text.is_some() || part.kind == NativeKind::Delegate {
                frame.integer_return[0] =
                    self.native_callback_reference_return(part, &result, dynamic)? as u64;
            } else if let Some(layout) = &part.layout {
                self.pinvoke_normalize_values(&part.ty, &mut result, false)?;
                let mut data = vec![0u8; layout.size];
                self.pinvoke_encode_value(&part.ty, layout, &result, &mut data)?;
                if hidden {
                    let target = frame.integer[0] as *mut u8;
                    if target.is_null() {
                        return Err(invalid("native callback hidden return is null").into());
                    }
                    std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
                    frame.integer_return[0] = target as u64;
                } else {
                    let classes = abi::classify(layout)?.expect("register aggregate");
                    let (mut gp, mut fp) = (0, 0);
                    for (index, class) in classes.iter().enumerate() {
                        let mut word = [0u8; 8];
                        let begin = index * 8;
                        let count = data.len().saturating_sub(begin).min(8);
                        word[..count].copy_from_slice(&data[begin..begin + count]);
                        let word = u64::from_ne_bytes(word);
                        match class {
                            abi::Class::Integer => {
                                frame.integer_return[gp] = word;
                                gp += 1;
                            }
                            abi::Class::Sse => {
                                frame.float_return[fp] = word;
                                fp += 1;
                            }
                            abi::Class::None => {}
                        }
                    }
                }
            } else {
                if part.ty == TypeHandle::builtin(2) {
                    result = Value::I32(i32::from(result.as_i32()? != 0));
                }
                let word = marshal_word(&result, part.kind)? as u64;
                if matches!(part.kind, NativeKind::F32 | NativeKind::F64) {
                    frame.float_return[0] = word;
                } else {
                    frame.integer_return[0] = word;
                }
            }
        }
        // A reverse stub converts its return first and then unmarshals its
        // argument homes. This is observable in custom marshaler callbacks.
        for home in homes {
            let home = match home {
                OutputHome::Custom(home) => home,
                OutputHome::Reference(home) => {
                    self.native_callback_reference_output(home, dynamic)?;
                    continue;
                }
                OutputHome::Converted(home) => {
                    if !home.part.output {
                        continue;
                    }
                    let mut value = self.read_byref(&home.reference)?;
                    let raw = if let Some(layout) = &home.part.layout {
                        self.pinvoke_normalize_values(&home.part.ty, &mut value, false)?;
                        let mut raw = vec![0; layout.size];
                        self.pinvoke_encode_value(&home.part.ty, layout, &value, &mut raw)?;
                        raw
                    } else {
                        let size = layout::scalar_layout(home.part.kind)?.size;
                        if home.part.ty == TypeHandle::builtin(2) {
                            value = Value::I32(i32::from(value.as_i32()? != 0));
                        }
                        marshal_word(&value, home.part.kind)?.to_ne_bytes()[..size].to_vec()
                    };
                    self.native_memory_write(home.address, &raw)?;
                    continue;
                }
            };
            if !home.output {
                continue;
            }
            if home.by_ref && home.input && home.pointer != 0 {
                match self.native_custom_invoke(
                    &home.instance,
                    "CleanUpNativeData",
                    Value::NativeInt(home.pointer as isize),
                ) {
                    Err(Trap::Exception(_))
                    | Err(Trap::Error(Error::Managed { .. }))
                    | Err(Trap::Error(Error::ManagedObject(_)))
                    | Ok(_) => {}
                    Err(error) => return Err(error),
                }
            }
            let value = if let Value::ByRef(reference) = &home.value {
                self.read_byref(reference)?
            } else {
                home.value
            };
            let pointer = if matches!(value, Value::Null) {
                0
            } else {
                self.native_custom_invoke(&home.instance, "MarshalManagedToNative", value)?
                    .ok_or_else(|| invalid("reverse custom argument conversion returned void"))?
                    .as_native_int()? as usize
            };
            if home.by_ref {
                std::ptr::write_unaligned(home.address as *mut usize, pointer);
            }
        }
        Ok(())
    }}

    pub(in crate::runtime) fn native_callback_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        if owner == "UnityClr.NativeFunction" {
            return Some((|| {
                if e.method_token != Some(NATIVE_FUNCTION)
                    || e.name != "Invoke"
                    || e.owner.generic_args.len() != 1
                {
                    return Err(invalid("native function delegate target identity").into());
                }
                let ty = e.owner.generic_args[0].clone();
                let signature = self.native_callback_signature(&ty)?;
                let mut expected = signature.invocation.clone();
                expected.has_this = false;
                expected.params.insert(0, TypeSig::I);
                if e.signature != expected || args.len() != expected.params.len() {
                    return Err(invalid("native function delegate target signature").into());
                }
                let pointer = args[0].as_native_int()? as usize;
                if pointer == 0 {
                    return Err(invalid("native function delegate has a null entrypoint").into());
                }
                let mut invocation = signature.invocation;
                invocation.has_this = false;
                let target = ExternalMethod {
                    owner: ty.clone(),
                    name: "Invoke".into(),
                    signature: invocation,
                    assembly: ty.assembly,
                    method_args: vec![],
                    method_token: signature.token,
                };
                let map = ImplMap {
                    flags: signature.flags,
                    member: signature.token.unwrap_or(0),
                    import_name: "<native function pointer>".into(),
                    module_name: "<native function pointer>".into(),
                };
                self.call_native_import(&target, &map, &args[1..], Some(pointer))
            })());
        }
        if owner != "System.Runtime.InteropServices.Marshal"
            || !matches!(
                e.name.as_str(),
                "GetFunctionPointerForDelegate" | "GetDelegateForFunctionPointer"
            )
        {
            return None;
        }
        Some((|| {
            let native = TypeHandle::builtin(24);
            if e.name == "GetFunctionPointerForDelegate" {
                let generic = e.method_args.len() == 1;
                let parameter = if generic {
                    e.method_args[0].clone()
                } else {
                    self.builtin_type("System.Delegate")
                };
                if !self.async_signature_shape(
                    e,
                    args,
                    false,
                    usize::from(generic),
                    &[parameter.clone()],
                    &native,
                ) {
                    return Err(invalid("GetFunctionPointerForDelegate signature").into());
                }
                let value = if generic {
                    self.box_for_type(args[0].clone(), &parameter)?
                } else {
                    args[0].clone()
                };
                if matches!(value, Value::Null) {
                    return Err(self.reflection_instantiation_error(
                        "System.ArgumentNullException",
                        "Value cannot be null.",
                        Some("d"),
                    ));
                }
                let ty = self.object_type_data(self.heap.get(value.as_object()?)?);
                if !self.delegate_type(&ty)? {
                    return Err(managed(
                        "System.InvalidCastException",
                        "Object must be a delegate.",
                    )
                    .into());
                }
                if self.game_host {
                    return Ok(Some(Value::NativeInt(self.game_callback_handle(value.as_object()?)?)));
                }
                return Ok(Some(Value::NativeInt(
                    self.native_callback_pointer(&value, &ty)? as isize,
                )));
            }
            let generic = e.method_args.len() == 1;
            let type_object = self.builtin_type("System.Type");
            let parameters = if generic {
                vec![native]
            } else {
                vec![native, type_object]
            };
            let returns = if generic {
                e.method_args[0].clone()
            } else {
                self.builtin_type("System.Delegate")
            };
            if !self.async_signature_shape(
                e,
                args,
                false,
                usize::from(generic),
                &parameters,
                &returns,
            ) {
                return Err(invalid("GetDelegateForFunctionPointer signature").into());
            }
            if !generic && matches!(args[1], Value::Null) {
                return Err(self.reflection_instantiation_error(
                    "System.ArgumentNullException",
                    "Value cannot be null.",
                    Some("t"),
                ));
            }
            let pointer = args[0].as_native_int()? as usize;
            if pointer == 0 {
                return Err(self.reflection_instantiation_error(
                    "System.ArgumentNullException",
                    "Value cannot be null.",
                    Some("ptr"),
                ));
            }
            let ty = if generic {
                e.method_args[0].clone()
            } else {
                self.reflected_type(&args[1])?
            };
            if !ty.generic_args.is_empty()
                || self.reflection_contains_generic_parameters(&ty)?
                || !self.delegate_type(&ty)?
                || self.base_type_name(&ty)? == "System.Delegate"
            {
                return Err(self.native_delegate_error(
                    if generic { "TDelegate" } else { "t" },
                    "Type must be a non-generic delegate.",
                ));
            }
            if self.game_host {
                return Ok(Some(Value::Object(self.game_callback(pointer as isize, &ty)?)));
            }
            let value = self.native_delegate_from_pointer(pointer, &ty)?;
            if generic && !self.assignable(&value, &ty)? {
                return Err(managed(
                    "System.InvalidCastException",
                    "Native pointer belongs to a different managed delegate type.",
                )
                .into());
            }
            Ok(Some(value))
        })())
    }

    pub(super) fn native_delegate_from_pointer(
        &mut self,
        pointer: usize,
        ty: &TypeHandle,
    ) -> VmResult<Value> {
        if pointer == 0 {
            return Ok(Value::Null);
        }
        let binding = {
            let table = pool()
                .lock()
                .map_err(|_| Error::Host("native callback registry is poisoned".into()))?;
            table.entries.iter().enumerate().find_map(|(index, entry)| {
                (thunk(index).ok() == Some(pointer)).then(|| entry.clone())
            })
        };
        if let Some(binding) = binding {
            if u64::from(binding.object.heap_id) != self.heap.id() || !self.heap.is_live(binding.object) {
                return Err(Error::Host(
                    "native callback pointer refers to another domain or a collected delegate"
                        .into(),
                )
                .into());
            }
            return Ok(Value::Object(binding.object));
        }
        self.native_callback_signature(ty)?;
        let mut method = MethodHandle::new(usize::MAX, NATIVE_FUNCTION);
        method.type_args.push(ty.clone());
        Ok(Value::Object(self.heap.allocate(ObjectData::Delegate {
            ty: ty.clone(),
            invocations: vec![DelegateTarget {
                method,
                target: Value::NativeInt(pointer as isize),
            }],
        })?))
    }

    pub(crate) fn native_function_delegate_target(
        &mut self,
        invocation: &DelegateTarget,
        arguments: &[Value],
    ) -> Option<VmResult<(CallTarget, Vec<Value>)>> {
        if invocation.method.assembly != usize::MAX || invocation.method.token != NATIVE_FUNCTION {
            return None;
        }
        Some((|| {
            if invocation.method.type_args.len() != 1 || !invocation.method.method_args.is_empty() {
                return Err(invalid("native delegate descriptor").into());
            }
            let ty = invocation.method.type_args[0].clone();
            let mut signature = self.native_callback_signature(&ty)?.invocation;
            if arguments.len() != signature.params.len() {
                return Err(invalid("native delegate argument count").into());
            }
            signature.has_this = false;
            signature.params.insert(0, TypeSig::I);
            let mut owner = self.builtin_type("UnityClr.NativeFunction");
            owner.generic_args.push(ty.clone());
            let target = ExternalMethod {
                owner,
                name: "Invoke".into(),
                signature,
                assembly: ty.assembly,
                method_args: vec![],
                method_token: Some(NATIVE_FUNCTION),
            };
            let mut args = vec![invocation.target.clone()];
            args.extend_from_slice(arguments);
            Ok((CallTarget::External(std::sync::Arc::new(target)), args))
        })())
    }
}

fn thunk(index: usize) -> VmResult<usize> {
    if index >= CAPACITY {
        return Err(invalid("native callback thunk index").into());
    }
    #[cfg(all(
        target_arch = "x86_64",
        target_pointer_width = "64",
        target_os = "linux"
    ))]
    {
        Ok(unity_clr_dev25_reverse_stubs as *const () as usize + index * 16)
    }
    #[cfg(not(all(
        target_arch = "x86_64",
        target_pointer_width = "64",
        target_os = "linux"
    )))]
    {
        Err(Error::Unsupported("fixed native callback thunks on this target".into()).into())
    }
}

unsafe fn dispatch(index: usize, frame: &mut Frame) { unsafe {
    let binding = pool()
        .lock()
        .ok()
        .and_then(|pool| pool.entries.get(index).cloned());
    let Some(binding) = binding else {
        return;
    };
    let context = CONTEXTS.with(|contexts| contexts.borrow().last().copied());
    let Some(context) = context else {
        binding.failures.increment();
        return;
    };
    if (*context).heap != u64::from(binding.object.heap_id) {
        binding.failures.increment();
        (*context).failure = Some(
            Error::Unsupported("native callback belongs to another runtime domain".into()).into(),
        );
        return;
    }
    if (*context).failure.is_some() {
        return;
    }
    let vm = &mut *(*context).runtime;
    let result = if vm.heap.is_live(binding.object) {
        vm.native_callback_invoke(&binding, frame)
    } else {
        Err(Error::Host("native callback target has already been collected".into()).into())
    };
    if let Err(error) = result {
        if let Trap::Exception(object) = &error {
            vm.transient_roots.push(Value::Object(*object));
        }
        (*context).failure = Some(error);
    }
}}

#[cfg(all(
    target_arch = "x86_64",
    target_pointer_width = "64",
    target_os = "linux"
))]
#[unsafe(no_mangle)]
unsafe extern "C" fn unity_clr_dev25_reverse_dispatch(index: usize, frame: *mut Frame) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        dispatch(index, &mut *frame)
    }));
    if result.is_err() {
        CONTEXTS.with(|contexts| {
            if let Some(context) = contexts.borrow().last().copied() {
                (*context).failure =
                    Some(Error::Host("Rust panic inside native callback".into()).into());
            }
        });
    }
}
#[cfg(all(
    target_arch = "x86_64",
    target_pointer_width = "64",
    target_os = "linux"
))]
unsafe extern "C" {
    fn unity_clr_dev25_reverse_stubs();
}

#[cfg(all(
    target_arch = "x86_64",
    target_pointer_width = "64",
    target_os = "linux"
))]
core::arch::global_asm!(
    r#"
    .text
    .p2align 4
    .global unity_clr_dev25_reverse_stubs
    .hidden unity_clr_dev25_reverse_stubs
    .hidden unity_clr_dev25_reverse_dispatch
    .type unity_clr_dev25_reverse_stubs,@function
unity_clr_dev25_reverse_stubs:
    .set unity_clr_dev25_callback_index,0
    .rept 256
    .byte 0x41,0xba
    .long unity_clr_dev25_callback_index
    .byte 0xe9
    .long unity_clr_dev25_reverse_common-.-4
    .fill 5,1,0x90
    .set unity_clr_dev25_callback_index,unity_clr_dev25_callback_index+1
    .endr
    .size unity_clr_dev25_reverse_stubs,.-unity_clr_dev25_reverse_stubs
    .p2align 4
    .type unity_clr_dev25_reverse_common,@function
unity_clr_dev25_reverse_common:
    .cfi_startproc
    push rbp
    .cfi_def_cfa_offset 16
    .cfi_offset rbp,-16
    mov rbp,rsp
    .cfi_def_cfa_register rbp
    sub rsp,160
    mov [rsp],rdi
    mov [rsp+8],rsi
    mov [rsp+16],rdx
    mov [rsp+24],rcx
    mov [rsp+32],r8
    mov [rsp+40],r9
    movq [rsp+48],xmm0
    movq [rsp+56],xmm1
    movq [rsp+64],xmm2
    movq [rsp+72],xmm3
    movq [rsp+80],xmm4
    movq [rsp+88],xmm5
    movq [rsp+96],xmm6
    movq [rsp+104],xmm7
    lea rax,[rbp+16]
    mov [rsp+112],rax
    mov qword ptr [rsp+120],0
    mov qword ptr [rsp+128],0
    mov qword ptr [rsp+136],0
    mov qword ptr [rsp+144],0
    mov rdi,r10
    mov rsi,rsp
    call unity_clr_dev25_reverse_dispatch
    mov rax,[rsp+120]
    mov rdx,[rsp+128]
    movq xmm0,[rsp+136]
    movq xmm1,[rsp+144]
    mov rsp,rbp
    pop rbp
    .cfi_restore rbp
    .cfi_def_cfa rsp,8
    ret
    .cfi_endproc
    .size unity_clr_dev25_reverse_common,.-unity_clr_dev25_reverse_common
"#
);

impl Signature {
    unsafe fn raw_arguments(&self, frame: &Frame, hidden: bool) -> Result<Vec<Vec<u8>>> { unsafe {
        let (mut integer, mut float, mut stack) = (usize::from(hidden), 0usize, 0usize);
        let mut arguments = Vec::with_capacity(self.parameters.len());
        for part in &self.parameters {
            let classes = if part.by_ref {
                Some(vec![abi::Class::Integer])
            } else if let Some(layout) = &part.layout {
                abi::classify(layout)?
            } else {
                Some(vec![
                    if matches!(part.kind, NativeKind::F32 | NativeKind::F64) {
                        abi::Class::Sse
                    } else {
                        abi::Class::Integer
                    },
                ])
            };
            let size = if part.by_ref {
                8
            } else {
                part.layout
                    .as_ref()
                    .map_or(if part.kind == NativeKind::F32 { 4 } else { 8 }, |layout| {
                        layout.size
                    })
            };
            let align = if part.by_ref {
                8
            } else {
                part.layout.as_ref().map_or(8, |layout| layout.align.max(8))
            };
            let mut data = vec![0u8; size];
            let gp = classes.as_ref().map_or(0, |classes| {
                classes
                    .iter()
                    .filter(|&&c| c == abi::Class::Integer)
                    .count()
            });
            let fp = classes.as_ref().map_or(0, |classes| {
                classes.iter().filter(|&&c| c == abi::Class::Sse).count()
            });
            if let Some(classes) = classes.filter(|_| integer + gp <= 6 && float + fp <= 8) {
                for (index, class) in classes.iter().enumerate() {
                    let bits = match class {
                        abi::Class::Integer => {
                            let bits = frame.integer[integer];
                            integer += 1;
                            bits
                        }
                        abi::Class::Sse => {
                            let bits = frame.float[float];
                            float += 1;
                            bits
                        }
                        abi::Class::None => 0,
                    }
                    .to_ne_bytes();
                    let begin = index * 8;
                    let count = size.saturating_sub(begin).min(8);
                    data[begin..begin + count].copy_from_slice(&bits[..count]);
                }
            } else {
                if align > 16 || !align.is_power_of_two() {
                    return Err(Error::Unsupported("native callback stack alignment".into()).into());
                }
                stack = stack
                    .checked_add(align - 1)
                    .map(|n| n & !(align - 1))
                    .ok_or_else(|| invalid("native callback stack offset overflow"))?;
                if stack.checked_add(size).is_none_or(|end| end > 4096) {
                    return Err(Error::ResourceLimit(
                        "native callback stack arguments exceed 4096 bytes".into(),
                    )
                    .into());
                }
                // This is the native caller's ABI-owned argument area. Its shape
                // was fixed before the thunk escaped, not a guest raw-memory API.
                std::ptr::copy_nonoverlapping(
                    (frame.stack as *const u8).add(stack),
                    data.as_mut_ptr(),
                    size,
                );
                stack += size.max(1).div_ceil(8) * 8;
            }
            arguments.push(data);
        }
        Ok(arguments)
    }}
}
