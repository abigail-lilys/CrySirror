//! Explicit class-library implementations for the supported runtime profile.
//! Unknown methods and overloads fail with `Unsupported`; no successful stub
//! is used to hide a missing managed or native implementation.
use super::*;
mod array_intrinsics;
mod collections_marshal;
mod dispatch_intrinsics;
mod game_intrinsics;
pub(super) use game_intrinsics::mono_hash::installed_string_hash;
mod math_intrinsics;
mod ieee_math;
mod integral_math;
mod reflection_intrinsics;
mod scalar_intrinsics;
mod string_intrinsics;

const DATA: u32 = 0xff00_0001;
const VERSION: u32 = 0xff00_0002;
const CAPACITY: u32 = 0xff00_0003;
const ENUM_OWNER: u32 = 0xff00_0011;
const ENUM_INDEX: u32 = 0xff00_0012;
const ENUM_VERSION: u32 = 0xff00_0013;
const EXCEPTION_MESSAGE: u32 = 0xff00_0021;
const EXCEPTION_INNER: u32 = 0xff00_0022;
const EXCEPTION_TRACE: u32 = 0xff00_0023;
const PARAMETER_TYPE: u32 = 0xff00_0031;
const PARAMETER_POSITION: u32 = 0xff00_0032;
const PARAMETER_NAME: u32 = 0xff00_0033;
const PARAMETER_ATTRIBUTES: u32 = 0xff00_0034;

/// The member-discovery subset of System.Reflection.BindingFlags.
#[derive(Clone, Copy)]
pub(crate) struct ReflectionFlags(pub(crate) u32);
impl ReflectionFlags {
    pub(crate) const DEFAULT: Self = Self(4 | 8 | 16);

    pub(crate) fn parse(value: &Value) -> Result<Self> {
        let flags = value.as_i32()? as u32;
        if flags & !0x7f != 0 {
            return Err(Error::Unsupported(
                "reflection discovery supports only IgnoreCase, DeclaredOnly, Instance, Static, Public, NonPublic and FlattenHierarchy".into(),
            ));
        }
        Ok(Self(flags))
    }
    fn declared_only(self) -> bool {
        self.0 & 2 != 0
    }
    pub(crate) fn matches_name(self, candidate: &str, name: &str) -> Result<bool> {
        if self.0 & 1 == 0 {
            return Ok(candidate == name);
        }
        if !candidate.is_ascii() || !name.is_ascii() {
            return Err(Error::Unsupported(
                "IgnoreCase reflection of non-ASCII member names requires invariant Unicode casing"
                    .into(),
            ));
        }
        Ok(candidate.eq_ignore_ascii_case(name))
    }
    fn includes(self, attributes: u16, inherited: bool) -> bool {
        let access = attributes & 7;
        let is_static = attributes & 0x10 != 0;
        if inherited && (self.declared_only() || access <= 1) {
            return false;
        }
        if self.0 & if access == 6 { 16 } else { 32 } == 0 {
            return false;
        }
        if self.0 & if is_static { 8 } else { 4 } == 0 {
            return false;
        }
        !is_static || !inherited || self.0 & 64 != 0
    }
}

/// Reflection descriptors for the actual Object intrinsics. The assembly-id
/// sentinel is private to these descriptors and is never passed to the loader.
fn object_reflection_methods() -> Vec<MethodDef> {
    [
        ("ToString", 0x01c6, true, vec![], TypeSig::String),
        ("Equals", 0x01c6, true, vec![TypeSig::Object], TypeSig::Bool),
        ("GetHashCode", 0x01c6, true, vec![], TypeSig::I4),
        ("GetType", 0x0086, true, vec![], TypeSig::Object),
        (
            "Equals",
            0x0096,
            false,
            vec![TypeSig::Object, TypeSig::Object],
            TypeSig::Bool,
        ),
        (
            "ReferenceEquals",
            0x0096,
            false,
            vec![TypeSig::Object, TypeSig::Object],
            TypeSig::Bool,
        ),
        ("Finalize", 0x01c4, true, vec![], TypeSig::Void),
        ("MemberwiseClone", 0x0084, true, vec![], TypeSig::Object),
    ]
    .into_iter()
    .enumerate()
    .map(
        |(index, (name, flags, has_this, parameters, result))| MethodDef {
            token: 0x0600_0001 + index as u32,
            owner: 28,
            flags,
            impl_flags: 0x1000,
            name: name.into(),
            signature: signature(has_this, parameters, result),
            body: None,
        },
    )
    .collect()
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("class-library method {} {:?}", e.name, e.signature)).into()
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn null_argument(message: &str) -> Error {
    managed("System.ArgumentNullException", message)
}
fn count_i32(count: usize) -> Result<i32> {
    i32::try_from(count).map_err(|_| managed("System.OverflowException", "length exceeds Int32"))
}
fn index(value: &Value) -> Result<usize> {
    usize::try_from(value.as_i32()?).map_err(|_| range("index or count is negative"))
}
fn boolean(value: bool) -> Option<Value> {
    Some(Value::I32(i32::from(value)))
}
fn synthetic(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn signature(has_this: bool, params: Vec<TypeSig>, return_type: TypeSig) -> MethodSig {
    MethodSig {
        has_this,
        explicit_this: false,
        generic_arity: 0,
        params,
        return_type,
        calling_convention: 0,
        sentinel: None,
    }
}

/// The hash of an object's identity, stable for its lifetime.
fn identity_hash(object: ObjectRef) -> i32 {
    (object.slot.wrapping_mul(0x9e37_79b9) ^ object.generation) as i32
}

impl Runtime {
    /// Construct the managed InvalidCastException(String) for translated code.
    pub fn invalid_cast_error(&mut self, message: &str) -> Error {
        self.translated_exception("System.InvalidCastException", message)
    }

    /// Construct ArgumentOutOfRangeException(String), whose argument is ParamName.
    pub fn argument_out_of_range_error(&mut self, param_name: &str) -> Error {
        self.translated_exception("System.ArgumentOutOfRangeException", param_name)
    }

    fn translated_exception(&mut self, class: &str, text: &str) -> Error {
        let result = (|| -> VmResult<ObjectRef> {
            let ty = self.builtin_type(class);
            let object = self.new_object(&ty)?;
            let _object_root = self.root(object)?;
            let argument = self.string(text)?;
            let _argument_root = self.root(argument)?;
            let method = ExternalMethod { owner: ty, name: ".ctor".into(),
                signature: signature(true, vec![TypeSig::String], TypeSig::Void),
                assembly: usize::MAX, method_args: vec![], method_token: None };
            let key = MethodKey::new(class, ".ctor", &["System.String"], false);
            self.exception_call(&method, &[Value::Object(object), Value::Object(argument)], &key)?;
            Ok(object)
        })();
        self.transport_error(match result { Ok(object) => Trap::Exception(object), Err(error) => error })
    }

    pub(crate) fn call_external(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(Value::MethodPtr((MethodHandle {
            assembly: e.assembly,
            token: e.method_token.unwrap_or(0),
            type_args: (vec![e.owner.clone()]).into(),
            method_args: (e.method_args.clone()).into(),
        }).into()));
        let result = dispatch_intrinsics::call(self, e, args);
        self.transient_roots.truncate(mark);
        result
    }

    fn string_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        key: &MethodKey,
    ) -> VmResult<Option<Value>> {
        string_intrinsics::call(self, e, args, key)
    }

    fn string_equal(&self, a: &Value, b: &Value) -> Result<bool> {
        match (a, b) {
            (Value::Null, Value::Null) => Ok(true),
            (Value::Null, _) | (_, Value::Null) => Ok(false),
            _ => Ok(self.string_value(a)? == self.string_value(b)?),
        }
    }

    fn console_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        key: &MethodKey,
    ) -> VmResult<Option<Value>> {
        if !matches!(e.name.as_str(), "Write" | "WriteLine") || e.signature.has_this {
            return Err(unsupported(e));
        }
        let mut text = Vec::new();
        match args.len() {
            0 => {}
            1 => {
                if key.parameter_types[0] == "System.Char" {
                    text.push(args[0].as_i32()? as u16);
                } else if key.parameter_types[0] == "System.Boolean" {
                    text.extend(
                        if args[0].as_i32()? == 0 {
                            "False"
                        } else {
                            "True"
                        }
                        .encode_utf16(),
                    );
                } else if key.parameter_types[0] == "System.UInt32" {
                    text.extend((args[0].as_i32()? as u32).to_string().encode_utf16());
                } else if key.parameter_types[0] == "System.UInt64" {
                    text.extend((args[0].as_i64()? as u64).to_string().encode_utf16());
                } else if key.parameter_types[0] == "System.Char[]" {
                    if !matches!(args[0], Value::Null) {
                        for v in self.array_elements(&args[0])? {
                            text.push(v.as_i32()? as u16);
                        }
                    }
                } else {
                    text = self.intrinsic_text(&args[0], true)?;
                }
            }
            _ => return Err(unsupported(e)),
        }
        self.output.push_str(&String::from_utf16_lossy(&text));
        if e.name == "WriteLine" {
            self.output.push('\n');
        }
        Ok(None)
    }

    pub(crate) fn object_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        match (
            e.name.as_str(),
            e.signature.has_this,
            e.signature.params.len(),
        ) {
            (".ctor", true, 0) => Ok(None),
            ("ReferenceEquals", false, 2) => Ok(boolean(args[0] == args[1])),
            ("Equals", false, 2) => Ok(boolean(self.intrinsic_equal(&args[0], &args[1])?)),
            ("Equals", true, 1) => Ok(boolean(self.intrinsic_equal(&args[0], &args[1])?)),
            ("GetType", true, 0) => {
                let ty = self.exact_value_type(&args[0])?;
                let object = self.reflection_object(RuntimeToken::Type(ty.into()))?;
                Ok(Some(Value::Object(object)))
            }
            ("ToString", true, 0) => {
                let actual = self.value_type(&args[0])?;
                let exception = self.builtin_type("System.Exception");
                if actual.is_builtin() && self.type_assignable(&actual, &exception)? {
                    // Guest overrides were selected by virtual dispatch before
                    // reaching Object's intrinsic. Builtin exception instances
                    // retain the same override with either payload layout.
                    let key = self.external_key(e)?;
                    return self.exception_call(e, args, &key);
                }
                if actual.is_builtin() && actual.generic_args.is_empty() {
                    let name = self.base_type_name(&actual)?;
                    if matches!(name.as_str(), "System.SByte" | "System.Byte" | "System.Int16" | "System.UInt16"
                        | "System.Int32" | "System.UInt32" | "System.Int64" | "System.UInt64" | "System.IntPtr"
                        | "System.UIntPtr" | "System.Int128" | "System.UInt128" | "System.Half" | "System.Single"
                        | "System.Double" | "System.Decimal") {
                        let receiver = match &args[0] {
                            Value::Object(object) => match self.heap.get(*object)? {
                                ObjectData::Boxed { value, .. } => value.clone(),
                                _ => args[0].clone(),
                            },
                            _ => args[0].clone(),
                        };
                        let mut numeric = e.clone();
                        numeric.owner = actual;
                        let result = if name == "System.Decimal" { self.decimal_call(&numeric, &[receiver]) }
                            else { self.numeric_types_call(&numeric, &[receiver]) };
                        if let Some(result) = result { return result; }
                    }
                }
                let text = self.intrinsic_text(&args[0], false)?;
                Ok(Some(Value::Object(self.string_utf16(text)?)))
            }
            ("GetHashCode", true, 0) => {
                let object = args[0].as_object()?;
                if let ObjectData::Boxed { ty, value } = self.heap.get(object)?.clone() {
                    return Ok(Some(Value::I32(self.modern_hash(&value,&ty)?)));
                }
                Ok(Some(Value::I32(identity_hash(object))))
            }
            ("MemberwiseClone", true, 0) => {
                let data = self.heap.get(args[0].as_object()?)?.clone();
                let ty = self.object_type_data(&data);
                let object = self.heap.allocate(data)?;
                self.register_allocated_finalizer(object, &ty)?;
                Ok(Some(Value::Object(object)))
            }
            // System.Object's base finalizer has an empty body. Managed
            // overrides are registered separately in the managed finalizer queue.
            ("Finalize", true, 0) => Ok(None),
            _ => Err(unsupported(e)),
        }
    }

    pub(crate) fn intrinsic_text(&mut self, value: &Value, dispatch: bool) -> VmResult<Vec<u16>> {
        let value = self.deref(value)?;
        if dispatch {
            if let Some(text) = reference_tuple::text(self, &value)? {
                return Ok(text);
            }
            if let Some(text) = net_primitives::display(self, &value)? {
                return Ok(text.encode_utf16().collect());
            }
            if let Some(text) = uri::text(self, &value)? {
                return Ok(text);
            }
        }
        if let Some(text) = self.enum_text(&value)? {
            return Ok(text);
        }
        if let Some(text) = self.core_identity_text(&value)? {
            return Ok(text);
        }
        if let Some((s,n)) = standard_format::parts(self,&value)? {
            return Ok(standard_format::format_text(s,n).encode_utf16().collect());
        }
        if let Some(text) = self.numeric_types_text(&value)? {
            return Ok(text.encode_utf16().collect());
        }
        if let Some(text) = self.big_integer_text(&value)? {
            return Ok(text.encode_utf16().collect());
        }
        if let Some(text) = self.decimal_text(&value)? {
            return Ok(text.encode_utf16().collect());
        }
        if let Some(text) = guid::text(self, &value)? {
            return Ok(text.encode_utf16().collect());
        }
        if let Some(text) = self.time_text(&value)? {
            return Ok(text);
        }
        if let Some(text) = json::text(self, &value)? {
            return Ok(text);
        }
        if let Some(text) = regex::text_value(self, &value)? {
            return Ok(text);
        }
        let text = match &value {
            Value::Null => String::new(),
            Value::I32(v) => v.to_string(),
            Value::I64(v) => v.to_string(),
            Value::NativeInt(v) => v.to_string(),
            Value::F32(v) => {
                if v.is_finite() {
                    v.to_string()
                } else {
                    float_text(*v as f64)
                }
            }
            Value::F64(v) => float_text(*v),
            Value::Object(object) => match self.heap.get(*object)?.clone() {
                ObjectData::String(text) => return Ok(text),
                ObjectData::Boxed { ty, value } => {
                    if ty == TypeHandle::builtin(2) {
                        if value.as_i32()? == 0 {
                            "False".into()
                        } else {
                            "True".into()
                        }
                    } else if ty == TypeHandle::builtin(3) {
                        return Ok(vec![value.as_i32()? as u16]);
                    } else if ty == TypeHandle::builtin(9) {
                        (value.as_i32()? as u32).to_string()
                    } else if ty == TypeHandle::builtin(11) {
                        (value.as_i64()? as u64).to_string()
                    } else if ty == TypeHandle::builtin(25) {
                        match value {
                            Value::NativeInt(value) => (value as usize).to_string(),
                            _ => {
                                return Err(invalid(
                                    "boxed UIntPtr payload is not a native integer",
                                )
                                .into())
                            }
                        }
                    } else {
                        // A struct's own ToString, on the box's contents.
                        if dispatch && matches!(value, Value::Struct(_)) && !ty.is_builtin() {
                            let this = Value::ByRef(ManagedByRef::Boxed(*object));
                            if let Some(text) = self.managed_text(&ty, &Value::Object(*object), this)? {
                                return Ok(text);
                            }
                        }
                        return self.intrinsic_text(&value, dispatch);
                    }
                }
                ObjectData::Exception { ty, message, .. } => {
                    format!("{}: {message}", self.type_name(&ty)?)
                }
                ObjectData::Reflection {
                    target: RuntimeToken::Type(ty),
                    ..
                } => self.reflection_display_type_name(&ty, 0)?,
                ObjectData::Reflection { ty, target: RuntimeToken::Field(field) } => {
                    if let Some(row) = self.intrinsic_literal_field(&field)? {
                        format!("Int32 {}", row.name)
                    } else { self.type_name(&ty)? }
                }
                data => {
                    let ty = self.object_type_data(&data);
                    if dispatch && !ty.is_builtin()
                        && let Some(text) = self.managed_text(&ty, &value, value.clone())?
                    {
                        return Ok(text);
                    }
                    self.type_name(&ty)?
                }
            },
            Value::Struct(s) => self.type_name(&s.ty)?,
            _ => return Err(invalid("value cannot be formatted as a managed object").into()),
        };
        Ok(text.encode_utf16().collect())
    }

    /// The result of an overridden `ToString`, if `value` has one.
    fn managed_text(&mut self, ty: &TypeHandle, value: &Value, this: Value) -> VmResult<Option<Vec<u16>>> {
        let ext = ExternalMethod {
            owner: self.builtin_type("System.Object"),
            name: "ToString".into(),
            signature: signature(true, vec![], TypeSig::String),
            assembly: ty.assembly,
            method_args: vec![],
            method_token: None,
        };
        let CallTarget::Managed(m) = self.virtual_target(CallTarget::External(std::sync::Arc::new(ext)), value)? else {
            return Ok(None);
        };
        Ok(Some(match self.invoke_managed(m, vec![this])? {
            None | Some(Value::Null) => vec![],
            Some(text) => self.string_value(&text)?,
        }))
    }

    fn scalar_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        key: &MethodKey,
    ) -> VmResult<Option<Value>> {
        scalar_intrinsics::call(self, e, args, key)
    }

    pub(crate) fn math_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        key: &MethodKey,
    ) -> VmResult<Option<Value>> {
        math_intrinsics::call(self, e, args, key)
    }
}

fn number(value: &Value) -> Result<f64> {
    match value {
        Value::I32(v) => Ok(*v as f64),
        Value::I64(v) => Ok(*v as f64),
        Value::F32(v) => Ok(*v as f64),
        Value::F64(v) => Ok(*v),
        _ => Err(invalid("expected numeric value")),
    }
}
fn float_text(value: f64) -> String {
    if value.is_nan() {
        "NaN".into()
    } else if value == f64::INFINITY {
        "Infinity".into()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".into()
    } else {
        value.to_string()
    }
}
fn parse_scalar(name: &str, text: &str) -> Result<Value> {
    fn integer_error(e: std::num::ParseIntError) -> Error {
        match e.kind() {
            std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow => managed(
                "System.OverflowException",
                "integer is outside the target range",
            ),
            _ => managed("System.FormatException", "input is not an integer"),
        }
    }
    match name {
        "System.Int32" => text.parse::<i32>().map(Value::I32).map_err(integer_error),
        "System.UInt32" => text
            .parse::<u32>()
            .map(|x| Value::I32(x as i32))
            .map_err(integer_error),
        "System.Int64" => text.parse::<i64>().map(Value::I64).map_err(integer_error),
        "System.UInt64" => text
            .parse::<u64>()
            .map(|x| Value::I64(x as i64))
            .map_err(integer_error),
        "System.Int16" => text
            .parse::<i16>()
            .map(|x| Value::I32(x as i32))
            .map_err(integer_error),
        "System.UInt16" => text
            .parse::<u16>()
            .map(|x| Value::I32(x as i32))
            .map_err(integer_error),
        "System.SByte" => text
            .parse::<i8>()
            .map(|x| Value::I32(x as i32))
            .map_err(integer_error),
        "System.Byte" => text
            .parse::<u8>()
            .map(|x| Value::I32(x as i32))
            .map_err(integer_error),
        "System.Single" => text
            .parse::<f32>()
            .map(Value::F32)
            .map_err(|_| managed("System.FormatException", "invalid floating point text")),
        "System.Double" => text
            .parse::<f64>()
            .map(Value::F64)
            .map_err(|_| managed("System.FormatException", "invalid floating point text")),
        "System.Boolean" if text.eq_ignore_ascii_case("true") => Ok(Value::I32(1)),
        "System.Boolean" if text.eq_ignore_ascii_case("false") => Ok(Value::I32(0)),
        "System.Boolean" => Err(managed("System.FormatException", "input is not a Boolean")),
        _ => Err(Error::Unsupported(format!("{name}.Parse"))),
    }
}

impl Runtime {
    /// Tell the heap whether `ty` array elements can hold references, once
    /// per element type, so collections skip reference-free elements.
    pub(crate) fn note_array_elements(&mut self, ty: &TypeHandle) -> Result<()> {
        if !self.heap.element_type_known(ty) {
            let free = self.is_value_type(ty)? && self.is_reference_free(ty)?;
            self.heap.note_element_type(ty.clone(), free);
            if free && let Some(layout) = self.packed_value_layout(ty)? {
                self.heap.note_packed_layout(layout);
            }
        }
        Ok(())
    }
    pub(crate) fn make_array(
        &mut self,
        element_type: TypeHandle,
        elements: Vec<Value>,
    ) -> Result<ObjectRef> {
        self.note_array_elements(&element_type)?;
        self.heap.allocate(ObjectData::Array {
            element_type,
            lengths: vec![elements.len()],
            lower_bounds: vec![0],
            elements: elements.into(),
        })
    }
    pub(crate) fn array_elements(&self, value: &Value) -> Result<Vec<Value>> {
        if matches!(value, Value::Null) {
            return Err(null_argument("array"));
        }
        match self.heap.get(value.as_object()?)? {
            ObjectData::Array { elements, .. } => Ok(elements.to_vec()),
            _ => Err(argument("object is not an array")),
        }
    }
    pub(crate) fn array_shape(
        &self,
        value: &Value,
    ) -> Result<(TypeHandle, Vec<usize>, Vec<isize>, Vec<Value>)> {
        if matches!(value, Value::Null) {
            return Err(null_argument("array"));
        }
        match self.heap.get(value.as_object()?)? {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } => Ok((
                element_type.clone(),
                lengths.clone(),
                lower_bounds.clone(),
                elements.to_vec(),
            )),
            _ => Err(argument("object is not an array")),
        }
    }
    fn array_readonly_interface_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 0
            || !e.method_args.is_empty()
            || e.signature.params.len() + 1 != args.len()
            || !self.assignable(&args[0], &e.owner)?
        {
            return Err(unsupported(e));
        }
        let result = self.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &[],
        )?;
        let owner = self.base_type_name(&e.owner)?;
        match e.name.as_str() {
            "get_Count" if args.len() == 1 && result == TypeHandle::builtin(8) => {
                let ObjectData::Array { elements, .. } = self.heap.get(args[0].as_object()?)?
                else {
                    return Err(invalid("array receiver required").into());
                };
                Ok(Some(Value::I32(count_i32(elements.len())?)))
            }
            "get_Item"
                if args.len() == 2
                    && matches!(
                        owner.as_str(),
                        "System.Collections.Generic.IList`1"
                            | "System.Collections.Generic.IReadOnlyList`1"
                    )
                    && e.owner.generic_args.len() == 1
                    && result == e.owner.generic_args[0]
                    && e.signature.params == [TypeSig::I4] =>
            {
                let ObjectData::Array {
                    elements,
                    lengths,
                    lower_bounds,
                    ..
                } = self.heap.get(args[0].as_object()?)?
                else {
                    return Err(invalid("array receiver required").into());
                };
                if lengths.len() != 1 || lower_bounds != &[0] {
                    return Err(unsupported(e));
                }
                let index = args[1].as_i32()?;
                Ok(Some(
                    elements
                        .get(index as usize)
                        
                        .ok_or_else(|| range("index"))?,
                ))
            }
            _ => Err(unsupported(e)),
        }
    }

    fn array_create_instance(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let runtime_type = self.builtin_type("System.Type");
        let array_type = self.builtin_type("System.Array");
        let integer_array = self.compound_type(TypeHandle::builtin(8), CompoundTypeKind::Vector)?;
        let long_array = self.compound_type(TypeHandle::builtin(10), CompoundTypeKind::Vector)?;
        let parameters = e
            .signature
            .params
            .iter()
            .map(|p| self.resolve_sig(e.assembly, p, &[], &[]))
            .collect::<Result<Vec<_>>>()?;
        let lengths_vector = parameters == [runtime_type.clone(), integer_array.clone()];
        let long_lengths = parameters == [runtime_type.clone(), long_array];
        let explicit_bounds =
            parameters == [runtime_type.clone(), integer_array.clone(), integer_array];
        let scalar = (2..=4).contains(&parameters.len())
            && parameters[0] == runtime_type
            && parameters[1..].iter().all(|p| *p == TypeHandle::builtin(8));
        if !(lengths_vector || long_lengths || explicit_bounds || scalar)
            || e.owner != array_type
            || !e.owner.generic_args.is_empty()
            || !self.async_signature_shape(e, args, false, 0, &parameters, &array_type)
        {
            return Err(unsupported(e));
        }
        // The Int64[] overload converts its input before delegating to the
        // Int32[] overload, including before that overload checks elementType.
        use arrays::ArrayCreationShape;
        let shape = if long_lengths {
            ArrayCreationShape::LongLengths
        } else if scalar {
            ArrayCreationShape::Scalar
        } else if explicit_bounds {
            ArrayCreationShape::ExplicitBounds
        } else {
            ArrayCreationShape::Lengths
        };
        self.array_create_from_dimensions(args, shape)
    }

    pub(crate) fn array_create_from_dimensions(
        &mut self,
        args: &[Value],
        shape: arrays::ArrayCreationShape,
    ) -> VmResult<Option<Value>> {
        use arrays::ArrayCreationShape::*;
        let long_lengths = matches!(shape, LongLengths);
        let scalar = matches!(shape, Scalar);
        let explicit_bounds = matches!(shape, ExplicitBounds) || (matches!(shape, MonoInternal) && !args[2].is_null());
        let mono = self.game_host || self.corlib_il.is_some();
        if long_lengths {
            if matches!(args[1], Value::Null) {
                return Err(
                    self.completion_parameter_error("System.ArgumentNullException", "lengths")
                );
            }
            for length in self.array_elements(&args[1])? {
                if i32::try_from(length.as_i64()?).is_err() {
                    return Err(self
                        .completion_parameter_error("System.ArgumentOutOfRangeException", "len"));
                }
            }
        }
        if matches!(args[0], Value::Null) {
            return Err(
                self.completion_parameter_error("System.ArgumentNullException", "elementType")
            );
        }
        let raw_lengths = if scalar {
            args[1..].to_vec()
        } else {
            if matches!(args[1], Value::Null) {
                return Err(
                    self.completion_parameter_error("System.ArgumentNullException", "lengths")
                );
            }
            self.array_elements(&args[1])?
        };
        let raw_bounds = if explicit_bounds {
            if matches!(args[2], Value::Null) {
                return Err(
                    self.completion_parameter_error("System.ArgumentNullException", "lowerBounds")
                );
            }
            self.array_elements(&args[2])?
        } else {
            vec![Value::I32(0); raw_lengths.len()]
        };
        if raw_lengths.len() != raw_bounds.len() {
            return Err(argument("lengths and lowerBounds ranks differ").into());
        }
        if raw_lengths.is_empty() {
            if mono && !explicit_bounds {
                return Err(self.completion_parameter_error("System.ArgumentException", "lengths"));
            }
            let ty = self.builtin_type("System.ArgumentException");
            let message = self.string("array must have at least one dimension")?;
            let object = self.heap.allocate(ObjectData::Instance {
                ty: ty.clone(),
                fields: crate::value::FieldMap::from_iter([
                    (synthetic(&ty, EXCEPTION_MESSAGE), Value::Object(message)),
                    // A recorded null parameter differs from an older error
                    // whose parameter metadata is unavailable.
                    (synthetic(&ty, 0xff00_0024), Value::Null),
                ]),
            })?;
            return Err(Trap::Exception(object));
        }
        let mut lengths = Vec::with_capacity(raw_lengths.len());
        let mut lower_bounds = Vec::with_capacity(raw_bounds.len());
        for (dimension, (length, lower)) in raw_lengths.iter().zip(raw_bounds).enumerate() {
            let length = if long_lengths {
                length.as_i64()?
            } else {
                i64::from(length.as_i32()?)
            };
            if length < 0 {
                if mono {
                    return Err(if matches!(shape, ExplicitBounds) {
                        self.completion_parameter_error("System.ArgumentOutOfRangeException", "lengths")
                    } else {
                        managed("System.ArgumentOutOfRangeException", "negative array length").into()
                    });
                }
                let parameter = if scalar {
                    match dimension {
                        0 => "length1".to_string(),
                        1 => "length2".to_string(),
                        _ => "length3".to_string(),
                    }
                } else {
                    format!("lengths[{dimension}]")
                };
                let parameter = if scalar && raw_lengths.len() == 1 {
                    "length".to_string()
                } else {
                    parameter
                };
                return Err(self
                    .completion_parameter_error("System.ArgumentOutOfRangeException", &parameter));
            }
            let lower = lower.as_i32()?;
            lengths.push(length as usize);
            lower_bounds.push(lower as isize);
        }
        let element = self.reflected_type(&args[0])?;
        let stack_only = if element.is_builtin() {
            matches!(
                self.base_type_name(&element)?.as_str(),
                "System.Span`1"
                    | "System.ReadOnlySpan`1"
                    | "System.TypedReference"
                    | "System.ArgIterator"
                    | "System.Runtime.CompilerServices.DefaultInterpolatedStringHandler"
            )
        } else {
            self.assembly(element.assembly)?.has_custom_attribute(
                element.token,
                "System.Runtime.CompilerServices.IsByRefLikeAttribute",
            )?
        };
        if element == TypeHandle::builtin(1)
            || stack_only
            || self.reflection_contains_generic_parameters(&element)?
            || matches!(
                self.compound_elements.get(&element),
                Some((_, CompoundTypeKind::ByRef))
            )
        {
            return Err(managed(
                "System.NotSupportedException",
                "array element type cannot be instantiated",
            )
            .into());
        }
        if raw_lengths.len() > 32 {
            return Err(managed("System.TypeLoadException", "array rank exceeds 32").into());
        }
        for (&length, &lower) in lengths.iter().zip(&lower_bounds) {
            let past_end = lower as i64 + length as i64;
            if past_end - 1 > i64::from(i32::MAX) ||
                (mono && matches!(shape, ExplicitBounds) && past_end > i64::from(i32::MAX)) {
                return Err(self
                    .completion_parameter_error("System.ArgumentOutOfRangeException", "lengths"));
            }
        }
        let count = lengths
            .iter()
            .try_fold(1usize, |n, length| n.checked_mul(*length))
            .filter(|n| *n <= i32::MAX as usize)
            .ok_or_else(|| {
                managed(
                    "System.OutOfMemoryException",
                    "array dimensions exceed the supported storage size",
                )
            })?;
        let initial = self.default_value(&element)?;
        self.heap
            .check_array_allocation_for_type(&element, count, lengths.len(), &initial)?;
        let mut elements = Vec::new();
        elements
            .try_reserve_exact(count)
            .map_err(|_| managed("System.OutOfMemoryException", "array allocation failed"))?;
        elements.resize(count, initial);
        Ok(Some(Value::Object(self.heap.allocate(
            ObjectData::Array {
                element_type: element,
                lengths,
                lower_bounds,
                elements: elements.into(),
            },
        )?)))
    }

    pub(crate) fn array_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        array_intrinsics::call(self, e, args)
    }
    pub(crate) fn initialize_array(&mut self, array: &Value, token: &Value) -> Result<()> {
        let field = match token {
            Value::Token(RuntimeToken::Field(f)) => f,
            _ => return Err(argument("expected runtime field handle")),
        };
        let (element, _, _, values) = self.array_shape(array)?;
        let storage = self
            .enum_storage_type(&element)?
            .unwrap_or_else(|| element.clone());
        if !storage.is_builtin() {
            return Err(argument(
                "InitializeArray requires primitive or enum elements",
            ));
        }
        let width = match storage.token {
            2 | 4 | 5 => 1,
            3 | 6 | 7 => 2,
            8 | 9 | 12 => 4,
            10 | 11 | 13 => 8,
            _ => {
                return Err(argument(
                    "InitializeArray requires primitive numeric elements",
                ))
            }
        };
        let size = values
            .len()
            .checked_mul(width)
            .ok_or_else(|| range("array byte length"))?;
        let assembly = self.assembly(field.assembly)?;
        let definition = assembly.field(field.token)?;
        let rva = definition
            .rva
            .ok_or_else(|| argument("field has no RVA initializer"))?;
        if let TypeSig::ValueType(token) = definition.ty {
            if let Some(layout) = assembly
                .class_layouts
                .iter()
                .find(|layout| layout.parent == token)
            {
                if size > layout.class_size as usize {
                    return Err(argument("field initializer is smaller than the array"));
                }
            }
        }
        let bytes = assembly.rva_bytes(rva, size)?.to_vec();
        // Packed storage of the same width takes the little-endian image as is.
        if cfg!(target_endian = "little") {
            if let ObjectData::Array { elements, .. } = self.heap.get_mut(array.as_object()?)? {
                if let Some(p) = elements.packed_mut().filter(|p| p.stride() == width && p.bytes().len() == bytes.len()) {
                    p.bytes_mut().copy_from_slice(&bytes);
                    return Ok(());
                }
            }
        }
        let mut decoded = Vec::with_capacity(values.len());
        for data in bytes.chunks_exact(width) {
            decoded.push(match storage.token {
                2 | 5 => Value::I32(data[0] as i32),
                4 => Value::I32(data[0] as i8 as i32),
                3 | 7 => Value::I32(u16::from_le_bytes(data.try_into().unwrap()) as i32),
                6 => Value::I32(i16::from_le_bytes(data.try_into().unwrap()) as i32),
                8 | 9 => Value::I32(i32::from_le_bytes(data.try_into().unwrap())),
                10 | 11 => Value::I64(i64::from_le_bytes(data.try_into().unwrap())),
                12 => Value::F32(f32::from_le_bytes(data.try_into().unwrap())),
                13 => Value::F64(f64::from_le_bytes(data.try_into().unwrap())),
                _ => unreachable!(),
            });
        }
        if let ObjectData::Array { elements, .. } = self.heap.get_mut(array.as_object()?)? {
            elements.replace(decoded)?;
        }
        Ok(())
    }
    pub(crate) fn value_fits(&mut self, value: &Value, ty: &TypeHandle) -> Result<bool> {
        if ty.is_builtin() {
            match ty.token {
                2..=9 => return Ok(matches!(value, Value::I32(_))),
                10 | 11 => return Ok(matches!(value, Value::I64(_))),
                12 => return Ok(matches!(value, Value::F32(_))),
                13 => return Ok(matches!(value, Value::F64(_))),
                24 | 25 => return Ok(matches!(value, Value::NativeInt(_))),
                _ => {}
            }
        }
        // Enum values on the evaluation stack use their integral storage
        // representation. Boxed identity and isinst still use assignability.
        if matches!(value, Value::I32(_) | Value::I64(_)) {
            if let Some(storage) = self.enum_storage_type(ty)? {
                return self.value_fits(value, &storage);
            }
        }
        self.assignable(value, ty)
    }
    pub(crate) fn unbox_for_type(&mut self, value: Value, ty: &TypeHandle) -> Result<Value> {
        if let Some(inner) = self.nullable_inner(ty)? {
            if matches!(value, Value::Null) {
                return self.nullable_value(ty, None);
            }
            if let Value::Struct(record) = &value {
                if &record.ty == ty {
                    return Ok(value);
                }
            }
            let inner_value = if let Value::Object(object) = &value {
                match self.heap.get(*object)? {
                    ObjectData::Boxed { ty: actual, value } if actual == &inner => value.clone(),
                    _ => {
                        return Err(managed(
                            "System.InvalidCastException",
                            "boxed type does not match nullable element",
                        ))
                    }
                }
            } else if self.value_fits(&value, &inner)? {
                value
            } else {
                return Err(managed(
                    "System.InvalidCastException",
                    "value does not match nullable element",
                ));
            };
            return self.nullable_value(ty, Some(inner_value));
        }
        if !self.is_value_type(ty)? {
            return if self.assignable(&value, ty)? {
                Ok(value)
            } else {
                Err(argument("reference value does not match parameter type"))
            };
        }
        if let Value::Object(object) = value {
            let boxed = match self.heap.get(object)? {
                ObjectData::Boxed { ty: actual, value } => Some((actual.clone(), value.clone())),
                _ => None,
            };
            if let Some((actual, value)) = boxed {
                if self.boxed_types_compatible(&actual, ty)? {
                    return Ok(value);
                }
            }
            return Err(managed(
                "System.InvalidCastException",
                "boxed type does not match expected value type",
            ));
        }
        if matches!(value, Value::Null) {
            return self.default_value(ty);
        }
        if self.value_fits(&value, ty)? {
            Ok(value)
        } else {
            Err(argument("value does not match parameter type"))
        }
    }
    pub(crate) fn box_for_type(&mut self, value: Value, ty: &TypeHandle) -> Result<Value> {
        if let Some(inner) = self.nullable_inner(ty)? {
            let (has_value, value) = self.nullable_parts(&value)?;
            return if has_value {
                self.box_for_type(value, &inner)
            } else {
                Ok(Value::Null)
            };
        }
        if self.is_value_type(ty)? {
            Ok(Value::Object(self.heap.allocate(ObjectData::Boxed {
                ty: ty.clone(),
                value,
            })?))
        } else {
            Ok(value)
        }
    }
    fn array_convert(
        &mut self,
        value: Value,
        source: &TypeHandle,
        target: &TypeHandle,
    ) -> VmResult<Value> {
        if source == target {
            return Ok(value);
        }
        if self.is_value_type(source)? && !self.is_value_type(target)? {
            let value = self.box_for_type(value, source)?;
            if self.assignable(&value, target)? {
                return Ok(value);
            }
        } else if !self.is_value_type(source)? && self.is_value_type(target)? {
            return Ok(self.unbox_for_type(value, target)?);
        } else if !self.is_value_type(source)? && self.assignable(&value, target)? {
            return Ok(value);
        }
        Err(Error::Unsupported("Array.Copy conversion between these element types".into()).into())
    }
    pub(crate) fn delegate_type(&mut self, ty: &TypeHandle) -> Result<bool> {
        let mut current = ty.clone();
        let mut visited = HashSet::default();
        loop {
            if !visited.insert(current.clone()) || visited.len() > 128 {
                return Err(Error::TypeLoad(
                    "cyclic or excessively deep delegate inheritance".into(),
                ));
            }
            let name = self.base_type_name(&current)?;
            if current.is_builtin()
                && (name == "System.Delegate"
                    || name == "System.MulticastDelegate"
                    || name == "System.Action"
                    || name == "System.AsyncCallback"
                    || name == "System.AssemblyLoadEventHandler"
                    || name == "System.Runtime.InteropServices.DllImportResolver"
                    || name == "System.Threading.ThreadStart"
                    || name == "System.Threading.ParameterizedThreadStart"
                    || name == "System.Threading.WaitCallback"
                    || name == "System.Threading.TimerCallback"
                    || name == "System.Threading.ContextCallback"
                    || name == "System.Threading.SendOrPostCallback"
                    || name == "System.Text.RegularExpressions.MatchEvaluator"
                    || name == "System.Collections.Specialized.NotifyCollectionChangedEventHandler"
                    || name == "System.ComponentModel.PropertyChangedEventHandler"
                    || name == "System.EventHandler"
                    || (name == "System.EventHandler`1" && current.generic_args.len() == 1)
                || (name == "System.Runtime.CompilerServices.ConditionalWeakTable`2+CreateValueCallback" && ty.generic_args.len() == 2)
                    || name.starts_with("System.Action`")
                    || name.starts_with("System.Func`")
                    || name.starts_with("System.Predicate`")
                    || name.starts_with("System.Comparison`"))
                    || (current.is_builtin() && name.starts_with("System.Converter`"))
            {
                return Ok(true);
            }
            if current.is_builtin() {
                return self.corlib_delegate(&current, &name);
            }
            match self
                .assembly(current.assembly)?
                .type_def(current.token)?
                .extends
            {
                Some(base) => {
                    current =
                        self.resolve_type(current.assembly, base, &current.generic_args, &[])?
                }
                None => return Ok(false),
            }
        }
    }
    /// An intrinsic type whose definition in the installed core library
    /// derives from System.MulticastDelegate (EventHandler, UnhandledExceptionEventHandler, …).
    fn corlib_delegate(&mut self, ty: &TypeHandle, name: &str) -> Result<bool> {
        if let Some(&known) = self.builtin_delegates.get(&ty.token) {
            return Ok(known);
        }
        let Some(corlib) = self.corlib_il else { return Ok(false) };
        let assembly = self.assembly_arc(corlib)?;
        let mut known = false;
        if let Some(def) = assembly.type_def_by_name(&name).and_then(|t| assembly.type_def(t).ok())
            && let Some(base) = def.extends
        {
            known = assembly.type_name(base).is_ok_and(|b| b == "System.MulticastDelegate");
        }
        self.builtin_delegates.insert(ty.token, known);
        Ok(known)
    }
    fn delegate_parts(&self, value: &Value) -> Result<Option<(TypeHandle, Vec<DelegateTarget>)>> {
        if matches!(value, Value::Null) {
            return Ok(None);
        }
        match self.heap.get(value.as_object()?)? {
            ObjectData::Delegate { ty, invocations } => Ok(Some((ty.clone(), invocations.clone()))),
            _ => Err(argument("object is not a delegate")),
        }
    }
    pub(super) fn invoke_delegate_list(
        &mut self, delegate: &Value, arguments: &[Value],
    ) -> VmResult<Option<Value>> {
        let (_, invocations) = self
            .delegate_parts(delegate)?
            .ok_or_else(|| managed("System.NullReferenceException", "null delegate"))?;
        let mut result = None;
        for invocation in invocations {
            let (target, call_args) =
                self.reflection_delegate_target(&invocation, arguments)?;
            result = self.invoke_target(target, call_args)?;
        }
        Ok(result)
    }

    pub(crate) fn delegate_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        match e.name.as_str() {
            ".ctor" if e.signature.has_this && args.len() == 3 => {
                let method = match &args[2] {
                    Value::MethodPtr(method) => method.clone(),
                    _ => {
                        return Err(Error::Unsupported(
                            "delegate constructor requires a managed method pointer".into(),
                        )
                        .into())
                    }
                };
                *self.heap.get_mut(args[0].as_object()?)? = ObjectData::Delegate {
                    ty: e.owner.clone(),
                    invocations: vec![DelegateTarget {
                        method: std::sync::Arc::unwrap_or_clone(method),
                        target: args[1].clone(),
                    }],
                };
                Ok(None)
            }
            "Invoke" if e.signature.has_this => {
                self.invoke_delegate_list(&args[0], &args[1..])
            }
            "Combine" | "Remove" if !e.signature.has_this && args.len() == 2 => {
                let left = self.delegate_parts(&args[0])?;
                let right = self.delegate_parts(&args[1])?;
                let (ty, mut a) = match left {
                    Some(value) => value,
                    None => {
                        return Ok(Some(if e.name == "Combine" {
                            args[1].clone()
                        } else {
                            Value::Null
                        }))
                    }
                };
                let (right_ty, b) = match right {
                    Some(value) => value,
                    None => return Ok(Some(args[0].clone())),
                };
                if ty != right_ty {
                    return Err(argument("delegates must have the same type").into());
                }
                if e.name == "Combine" {
                    a.extend(b);
                } else if b.len() <= a.len() {
                    if let Some(at) = a.windows(b.len()).rposition(|part| part == b.as_slice()) {
                        a.drain(at..at + b.len());
                    } else {
                        return Ok(Some(args[0].clone()));
                    }
                } else {
                    return Ok(Some(args[0].clone()));
                }
                if a.is_empty() {
                    Ok(Some(Value::Null))
                } else {
                    Ok(Some(Value::Object(
                        self.heap
                            .allocate(ObjectData::Delegate { ty, invocations: a })?,
                    )))
                }
            }
            "op_Equality" | "op_Inequality" | "Equals" if args.len() == 2 => {
                let a = self.delegate_parts(&args[0])?;
                let b = self.delegate_parts(&args[1])?;
                let equal = a == b;
                Ok(boolean(if e.name == "op_Inequality" {
                    !equal
                } else {
                    equal
                }))
            }
            "get_Target" | "get_Method" if e.signature.has_this && args.len() == 1 => {
                let (_, entries) = self
                    .delegate_parts(&args[0])?
                    .ok_or_else(|| invalid("null delegate"))?;
                let last = entries
                    .last()
                    .ok_or_else(|| invalid("empty delegate invocation list"))?;
                if let Some(value) = self.reflection_generated_delegate_property(last, &e.name) {
                    return value.map(Some).map_err(Into::into);
                }
                if e.name == "get_Target" {
                    Ok(Some(last.target.clone()))
                } else {
                    Ok(Some(Value::Object(self.reflection_object(
                        RuntimeToken::Method(last.method.clone().into()),
                    )?)))
                }
            }
            "GetInvocationList" if e.signature.has_this && args.len() == 1 => {
                let (ty, entries) = self
                    .delegate_parts(&args[0])?
                    .ok_or_else(|| invalid("null delegate"))?;
                let mut values = Vec::new();
                for entry in entries {
                    values.push(Value::Object(self.heap.allocate(ObjectData::Delegate {
                        ty: ty.clone(),
                        invocations: vec![entry],
                    })?));
                }
                let element = self.builtin_type("System.Delegate");
                Ok(Some(Value::Object(self.make_array(element, values)?)))
            }
            _ => Err(unsupported(e)),
        }
    }

    fn native_field(&self, object: ObjectRef, token: u32) -> Result<Value> {
        match self.heap.get(object)? {
            ObjectData::Instance { ty, fields } => fields
                .get(&synthetic(ty, token))
                .cloned()
                .ok_or_else(|| invalid("native object has not been initialized")),
            _ => Err(invalid("expected native instance")),
        }
    }
    fn set_native_field(&mut self, object: ObjectRef, token: u32, value: Value) -> Result<()> {
        match self.heap.get_mut(object)? {
            ObjectData::Instance { ty, fields } => {
                fields.insert(synthetic(ty, token), value);
                Ok(())
            }
            _ => Err(invalid("expected native instance")),
        }
    }
    fn bump_version(&mut self, object: ObjectRef) -> Result<()> {
        let version = self
            .native_field(object, VERSION)?
            .as_i32()?
            .wrapping_add(1);
        self.set_native_field(object, VERSION, Value::I32(version))
    }
    pub(crate) fn ordered_dictionary_source_entries(
        &self,
        object: ObjectRef,
    ) -> Result<Option<Vec<Value>>> {
        if let Some(entries) = self.dictionary_entries(object)? {
            return Ok(Some(entries));
        }
        let ty = self.object_type_data(self.heap.get(object)?);
        if ty.is_builtin()
            && self.base_type_name(&ty)? == "System.Collections.Generic.Dictionary`2"
            && ty.generic_args.len() == 2
        {
            return Ok(Some(self.container_data(object)?.1));
        }
        Ok(None)
    }

    fn container_data(&self, object: ObjectRef) -> Result<(ObjectRef, Vec<Value>)> {
        let data = self.native_field(object, DATA)?;
        Ok((data.as_object()?, self.array_elements(&data)?))
    }
    /// Access the managed elements without exposing the intrinsic storage layout
    /// to the host state serializer.
    pub(crate) fn serialization_list_elements(&self, object: ObjectRef) -> Result<Vec<Value>> {
        let ty = self.object_type_data(self.heap.get(object)?);
        if self.base_type_name(&ty)? != "System.Collections.Generic.List`1"
            || ty.generic_args.len() != 1
        {
            return Err(argument("expected a constructed List<T>"));
        }
        let (array, count) = self.list_storage(object)?;
        match self.heap.get(array)? {
            ObjectData::Array { elements, .. } => elements.range_to_vec(0, count),
            _ => Err(invalid("List<T> backing store is not an array")),
        }
    }
    /// Capture the live array and the initial logical length. Callers must root
    /// the array while invoking managed code; taking a snapshot changes LINQ's
    /// observable behavior when a selector updates the list in place.
    pub(crate) fn linq_list_span(&self, object: ObjectRef) -> Result<Option<(ObjectRef, usize)>> {
        let ty = self.object_type_data(self.heap.get(object)?);
        if !ty.is_builtin()
            || self.base_type_name(&ty)? != "System.Collections.Generic.List`1"
            || ty.generic_args.len() != 1
        {
            return Ok(None);
        }
        self.list_storage(object).map(Some)
    }
    pub(crate) fn serialization_list_len(&self, object: ObjectRef) -> Result<usize> {
        self.list_storage(object).map(|(_, count)| count)
    }
    pub(crate) fn serialization_new_list(
        &mut self,
        ty: &TypeHandle,
        elements: Vec<Value>,
    ) -> Result<ObjectRef> {
        if self.base_type_name(ty)? != "System.Collections.Generic.List`1"
            || ty.generic_args.len() != 1
        {
            return Err(argument("expected a constructed List<T>"));
        }
        let capacity = elements.len();
        self.list_new_values(ty, elements, capacity)
    }
    fn replace_container_data(
        &mut self,
        container: ObjectRef,
        data: ObjectRef,
        values: Vec<Value>,
    ) -> Result<()> {
        match self.heap.get_mut(data)? {
            ObjectData::Array {
                elements, lengths, ..
            } => {
                lengths[0] = values.len();
                elements.replace(values)?;

            }
            _ => return Err(invalid("container backing store is not an array")),
        }
        self.bump_version(container)
    }
    fn list_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this || ty.generic_args.len() != 1 {
            return Err(unsupported(e));
        }
        let object = args[0].as_object()?;
        let element = ty.generic_args[0].clone();
        if e.name == ".ctor" {
            let capacity = match &e.signature.params[..] {
                [] => 0,
                [TypeSig::I4] => index(&args[1])?,
                _ => return Err(unsupported(e)),
            };
            let mut values = Vec::new();
            values.try_reserve_exact(capacity).map_err(|_| {
                managed(
                    "System.OutOfMemoryException",
                    "list capacity allocation failed",
                )
            })?;
            let data = self.make_array(element, values)?;
            self.set_native_field(object, DATA, Value::Object(data))?;
            self.set_native_field(object, VERSION, Value::I32(0))?;
            self.set_native_field(object, CAPACITY, Value::I32(count_i32(capacity)?))?;
            return Ok(None);
        }
        let (data, mut values) = self.container_data(object)?;
        let mark = self.transient_roots.len();
        self.transient_roots.extend(values.iter().cloned());
        let result = (|| match e.name.as_str() {
            "get_Count" if args.len() == 1 => Ok(Some(Value::I32(count_i32(values.len())?))),
            "get_IsReadOnly"
                if args.len() == 1
                    && e.signature.params.is_empty()
                    && e.signature.return_type == TypeSig::Bool
                    && e.signature.generic_arity == 0
                    && e.signature.calling_convention == 0
                    && !e.signature.explicit_this
                    && e.signature.sentinel.is_none() =>
            {
                Ok(boolean(false))
            }
            "get_Capacity" if args.len() == 1 => Ok(Some(self.native_field(object, CAPACITY)?)),
            "set_Capacity" if args.len() == 2 => {
                let capacity = index(&args[1])?;
                if capacity < values.len() {
                    return Err(range("capacity is below Count").into());
                }
                self.set_native_field(object, CAPACITY, Value::I32(count_i32(capacity)?))?;
                Ok(None)
            }
            "Add" if args.len() == 2 => {
                if !self.value_fits(&args[1], &element)? {
                    return Err(argument("list element type mismatch").into());
                }
                values.push(args[1].clone());
                let count = count_i32(values.len())?;
                let capacity = self.native_field(object, CAPACITY)?.as_i32()?;
                if count > capacity {
                    self.set_native_field(
                        object,
                        CAPACITY,
                        Value::I32(count.max(capacity.saturating_mul(2)).max(4)),
                    )?;
                }
                self.replace_container_data(object, data, values)?;
                Ok(None)
            }
            "get_Item" if args.len() == 2 => Ok(Some(
                values
                    .get(index(&args[1])?)
                    .cloned()
                    .ok_or_else(|| range("index"))?,
            )),
            "set_Item" if args.len() == 3 => {
                if !self.value_fits(&args[2], &element)? {
                    return Err(argument("list element type mismatch").into());
                }
                let at = index(&args[1])?;
                *values.get_mut(at).ok_or_else(|| range("index"))? = args[2].clone();
                self.replace_container_data(object, data, values)?;
                Ok(None)
            }
            "Clear" if args.len() == 1 => {
                self.replace_container_data(object, data, vec![])?;
                Ok(None)
            }
            "ToArray" if args.len() == 1 => {
                Ok(Some(Value::Object(self.make_array(element, values)?)))
            }
            "GetEnumerator" if args.len() == 1 => self.new_enumerator(e, object, true),
            "Contains" | "IndexOf" | "Remove" if args.len() == 2 => {
                let mut found = None;
                for (i, value) in values.iter().enumerate() {
                    if self.intrinsic_equal(value, &args[1])? {
                        found = Some(i);
                        break;
                    }
                }
                match e.name.as_str() {
                    "IndexOf" => Ok(Some(Value::I32(found.map(|i| i as i32).unwrap_or(-1)))),
                    "Contains" => Ok(boolean(found.is_some())),
                    _ => {
                        if let Some(at) = found {
                            values.remove(at);
                            self.replace_container_data(object, data, values)?;
                        }
                        Ok(boolean(found.is_some()))
                    }
                }
            }
            "RemoveAt" if args.len() == 2 => {
                let at = index(&args[1])?;
                if at >= values.len() {
                    return Err(range("index").into());
                }
                values.remove(at);
                self.replace_container_data(object, data, values)?;
                Ok(None)
            }
            "Insert" if args.len() == 3 => {
                let at = index(&args[1])?;
                if at > values.len() {
                    return Err(range("index").into());
                }
                if !self.value_fits(&args[2], &element)? {
                    return Err(argument("list element type mismatch").into());
                }
                values.insert(at, args[2].clone());
                let count = count_i32(values.len())?;
                let capacity = self.native_field(object, CAPACITY)?.as_i32()?;
                if count > capacity {
                    self.set_native_field(
                        object,
                        CAPACITY,
                        Value::I32(count.max(capacity.saturating_mul(2)).max(4)),
                    )?;
                }
                self.replace_container_data(object, data, values)?;
                Ok(None)
            }
            _ => Err(unsupported(e)),
        })();
        self.transient_roots.truncate(mark);
        result
    }
    fn dictionary_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        ty: &TypeHandle,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this || ty.generic_args.len() != 2 {
            return Err(unsupported(e));
        }
        let object = args[0].as_object()?;
        if e.name == ".ctor" {
            match &e.signature.params[..] {
                [] => {}
                [TypeSig::I4] => {
                    index(&args[1])?;
                }
                _ => return Err(unsupported(e)),
            }
            // Alternating keys and values keep every managed reference visible
            // to the collector. Lookup is linear in this baseline profile.
            let data = self.make_array(TypeHandle::builtin(28), vec![])?;
            self.set_native_field(object, DATA, Value::Object(data))?;
            self.set_native_field(object, VERSION, Value::I32(0))?;
            return Ok(None);
        }
        let (data, mut values) = self.container_data(object)?;
        if e.name == "get_Count" && args.len() == 1 {
            return Ok(Some(Value::I32(count_i32(values.len() / 2)?)));
        }
        if e.name == "Clear" && args.len() == 1 {
            self.replace_container_data(object, data, vec![])?;
            return Ok(None);
        }
        if !matches!(
            e.name.as_str(),
            "get_Item" | "set_Item" | "Add" | "ContainsKey" | "TryGetValue" | "Remove"
        ) || args.len() < 2
        {
            return Err(unsupported(e));
        }
        if matches!(args[1], Value::Null) {
            return Err(null_argument("key").into());
        }
        if !self.value_fits(&args[1], &ty.generic_args[0])? {
            return Err(argument("dictionary key type mismatch").into());
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend(values.iter().cloned());
        let result = (|| {
            let mut found = None;
            for at in (0..values.len()).step_by(2) {
                if self.intrinsic_equal(&values[at], &args[1])? {
                    found = Some(at);
                    break;
                }
            }
            match e.name.as_str() {
                "get_Item" if args.len() == 2 => Ok(Some(
                    values[found.ok_or_else(|| {
                        managed(
                            "System.Collections.Generic.KeyNotFoundException",
                            "key was not present in the dictionary",
                        )
                    })? + 1]
                        .clone(),
                )),
                "ContainsKey" if args.len() == 2 => Ok(boolean(found.is_some())),
                "TryGetValue" if args.len() == 3 => {
                    let reference = match &args[2] {
                        Value::ByRef(r) => r,
                        _ => return Err(invalid("TryGetValue output requires a byref").into()),
                    };
                    let value = if let Some(at) = found {
                        values[at + 1].clone()
                    } else {
                        self.default_value(&ty.generic_args[1])?
                    };
                    self.write_byref(reference, value)?;
                    Ok(boolean(found.is_some()))
                }
                "Remove" if args.len() == 2 => {
                    if let Some(at) = found {
                        values.drain(at..at + 2);
                        self.replace_container_data(object, data, values)?;
                    }
                    Ok(boolean(found.is_some()))
                }
                "set_Item" | "Add" if args.len() == 3 => {
                    if !self.value_fits(&args[2], &ty.generic_args[1])? {
                        return Err(argument("dictionary value type mismatch").into());
                    }
                    if let Some(at) = found {
                        if e.name == "Add" {
                            return Err(argument("an item with the same key already exists").into());
                        }
                        values[at + 1] = args[2].clone();
                    } else {
                        values.push(args[1].clone());
                        values.push(args[2].clone());
                    }
                    self.replace_container_data(object, data, values)?;
                    Ok(None)
                }
                _ => Err(unsupported(e)),
            }
        })();
        self.transient_roots.truncate(mark);
        result
    }
}

fn native_signed(value: &Value) -> Result<isize> {
    match value {
        Value::I32(v) => Ok(*v as isize),
        Value::I64(v) => isize::try_from(*v).map_err(|_| range("index")),
        Value::NativeInt(v) => Ok(*v),
        _ => Err(invalid("expected integer index")),
    }
}
fn native_count(value: &Value) -> Result<usize> {
    usize::try_from(native_signed(value)?).map_err(|_| range("count"))
}
fn flat_index(lengths: &[usize], lower_bounds: &[isize], indices: &[Value]) -> Result<usize> {
    if lengths.len() != indices.len() {
        return Err(argument("number of indices must equal array rank"));
    }
    let mut at = 0usize;
    for ((length, lower), index) in lengths.iter().zip(lower_bounds).zip(indices) {
        let i = native_signed(index)?
            .checked_sub(*lower)
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| *i < *length)
            .ok_or_else(|| {
                managed(
                    "System.IndexOutOfRangeException",
                    "array index is outside its bounds",
                )
            })?;
        at = at
            .checked_mul(*length)
            .and_then(|at| at.checked_add(i))
            .ok_or_else(|| invalid("array index overflow"))?;
    }
    Ok(at)
}

impl Runtime {
    fn enum_record(&self, value: &Value) -> Result<Option<StructValue>> {
        let value = self.deref(value)?;
        let record = match value {
            Value::Struct(record) => Some(*record),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => Some((**record).clone()),
                ObjectData::Instance { ty, fields } => Some(StructValue {
                    ty: ty.clone(),
                    fields: fields.clone(),
                }),
                _ => None,
            },
            _ => None,
        };
        Ok(record.filter(|record| {
            record
                .fields
                .contains_key(&synthetic(&record.ty, ENUM_OWNER))
        }))
    }
    fn is_native_enumerator(&self, value: &Value) -> Result<bool> {
        Ok(self.enum_record(value)?.is_some())
    }
    fn new_enumerator(
        &mut self,
        e: &ExternalMethod,
        collection: ObjectRef,
        list: bool,
    ) -> VmResult<Option<Value>> {
        let by_value = matches!(
            &e.signature.return_type,
            TypeSig::ValueType(_)
                | TypeSig::GenericInst {
                    is_value_type: true,
                    ..
                }
        );
        let ty = if by_value {
            self.resolve_sig(
                e.assembly,
                &e.signature.return_type,
                &e.owner.generic_args,
                &e.method_args,
            )?
        } else {
            self.builtin_type(if list {
                "UnityClr.ListEnumerator"
            } else {
                "UnityClr.ArrayEnumerator"
            })
        };
        let version = if list {
            self.native_field(collection, VERSION)?
        } else {
            Value::I32(0)
        };
        let fields = HashMap::from_iter([
            (synthetic(&ty, ENUM_OWNER), Value::Object(collection)),
            (synthetic(&ty, ENUM_INDEX), Value::I32(-1)),
            (synthetic(&ty, ENUM_VERSION), version),
        ]);
        if by_value {
            Ok(Some(Value::Struct(Box::new(StructValue { ty, fields: fields.into() }))))
        } else {
            Ok(Some(Value::Object(
                self.heap.allocate(ObjectData::Instance { ty, fields: fields.into() })?,
            )))
        }
    }
    fn write_enum_record(&mut self, receiver: &Value, record: StructValue) -> Result<()> {
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, Value::Struct(Box::new(record))),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value, .. } => {
                    *value = Value::Struct(Box::new(record));
                    Ok(())
                }
                ObjectData::Instance { fields, .. } => {
                    *fields = record.fields;
                    Ok(())
                }
                _ => Err(invalid("invalid enumerator receiver")),
            },
            _ => Err(invalid(
                "value-type enumerator requires an addressable receiver",
            )),
        }
    }
    fn enumerator_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if !e.signature.has_this || args.len() != 1 {
            return Err(unsupported(e));
        }
        let mut record = self
            .enum_record(&args[0])?
            .ok_or_else(|| invalid("invalid enumerator"))?;
        let collection = record.fields[&synthetic(&record.ty, ENUM_OWNER)].as_object()?;
        let previous = record.fields[&synthetic(&record.ty, ENUM_INDEX)].as_i32()?;
        let is_array = matches!(self.heap.get(collection)?, ObjectData::Array { .. });
        let (element, values) = if is_array {
            let (element, _, _, values) = self.array_shape(&Value::Object(collection))?;
            (element, values)
        } else {
            let current_version = self.native_field(collection, VERSION)?.as_i32()?;
            if current_version != record.fields[&synthetic(&record.ty, ENUM_VERSION)].as_i32()? {
                return Err(managed(
                    "System.InvalidOperationException",
                    "collection was modified during enumeration",
                )
                .into());
            }
            let ty = self.object_type_data(self.heap.get(collection)?);
            let (_, values) = self.container_data(collection)?;
            (
                ty.generic_args
                    .first()
                    .cloned()
                    .ok_or_else(|| invalid("enumerator element type missing"))?,
                values,
            )
        };
        match e.name.as_str() {
            "MoveNext" => {
                let next = previous.saturating_add(1);
                let valid = next >= 0 && (next as usize) < values.len();
                record.fields.insert(
                    synthetic(&record.ty, ENUM_INDEX),
                    Value::I32(if valid {
                        next
                    } else {
                        count_i32(values.len())?
                    }),
                );
                self.write_enum_record(&args[0], record)?;
                Ok(boolean(valid))
            }
            "get_Current" => {
                let nongeneric = self.base_type_name(&e.owner)? == "System.Collections.IEnumerator";
                if previous < 0 || previous as usize >= values.len() {
                    if is_array || nongeneric {
                        return Err(managed(
                            "System.InvalidOperationException",
                            "enumeration has not started or has finished",
                        )
                        .into());
                    }
                    return Ok(Some(self.default_value(&element)?));
                }
                let value = values[previous as usize].clone();
                Ok(Some(if nongeneric {
                    self.box_for_type(value, &element)?
                } else {
                    value
                }))
            }
            "Reset" => {
                record
                    .fields
                    .insert(synthetic(&record.ty, ENUM_INDEX), Value::I32(-1));
                self.write_enum_record(&args[0], record)?;
                Ok(None)
            }
            "Dispose" => Ok(None),
            _ => Err(unsupported(e)),
        }
    }

    pub(crate) fn intrinsic_equal(&mut self, left: &Value, right: &Value) -> VmResult<bool> {
        let left = self.deref(left)?;
        let right = self.deref(right)?;
        let mark = self.transient_roots.len();
        self.transient_roots.extend([left.clone(), right.clone()]);
        let result = self.intrinsic_equal_inner(&left, &right);
        self.transient_roots.truncate(mark);
        result
    }
    fn intrinsic_equal_inner(&mut self, left: &Value, right: &Value) -> VmResult<bool> {
        if let Some(equal) = reference_tuple::equal(self, left, right)? {
            return Ok(equal);
        }
        if let Some(equal) = net_primitives::equal(self, left, right)? {
            return Ok(equal);
        }
        if let Some(equal) = uri::intrinsic_equal(self, left, right)? {
            return Ok(equal);
        }
        if let Some(equal) = self.value_task_equal(left, right)? {
            return Ok(equal);
        }
        if let Some(equal) = self.core_identity_equal(left, right)? {
            return Ok(equal);
        }
        if let Some(pair) = standard_format::parts(self,left)? {
            return Ok(standard_format::parts(self,right)? == Some(pair));
        }
        if let Some(equal) = self.numeric_types_equal(left, right)? {
            return Ok(equal);
        }
        if let Some(equal) = self.big_integer_equal(left, right)? {
            return Ok(equal);
        }
        if let Some(equal) = self.decimal_equal(left, right)? {
            return Ok(equal);
        }
        if let Some(equal) = guid::equal(self, left, right)? {
            return Ok(equal);
        }
        if let Some(equal) = self.time_equal(left, right)? {
            return Ok(equal);
        }
        if matches!((left, right), (Value::F32(a), Value::F32(b)) if a.is_nan() && b.is_nan())
            || matches!((left, right), (Value::F64(a), Value::F64(b)) if a.is_nan() && b.is_nan())
        {
            return Ok(true);
        }
        if left == right {
            return Ok(true);
        }
        match (left, right) {
            (Value::Struct(a), Value::Struct(b))
                if a.ty == b.ty && a.fields.keys().filter(|field|!crate::heap::is_native_padding_field(field)).count()
                    == b.fields.keys().filter(|field|!crate::heap::is_native_padding_field(field)).count() =>
            {
                for (field, value) in &a.fields {
                    if crate::heap::is_native_padding_field(field) {continue;}
                    let Some(other) = b.fields.get(field) else {
                        return Ok(false);
                    };
                    if !self.intrinsic_equal(value, other)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (Value::Object(a), Value::Object(b)) => {
                let a = self.heap.get(*a)?.clone();
                let b = self.heap.get(*b)?.clone();
                match (a, b) {
                    (ObjectData::String(a), ObjectData::String(b)) => Ok(a == b),
                    (
                        ObjectData::Boxed { ty: a, value: av },
                        ObjectData::Boxed { ty: b, value: bv },
                    ) => {
                        if a != b {
                            Ok(false)
                        } else {
                            self.intrinsic_equal(&av, &bv)
                        }
                    }
                    (
                        ObjectData::Delegate {
                            ty: a,
                            invocations: av,
                        },
                        ObjectData::Delegate {
                            ty: b,
                            invocations: bv,
                        },
                    ) => Ok(a == b && av == bv),
                    (
                        ObjectData::Reflection { target: a, .. },
                        ObjectData::Reflection { target: b, .. },
                    ) => Ok(a == b),
                    (data, _) => {
                        let actual = self.object_type_data(&data);
                        if actual.is_builtin() {
                            return Ok(false);
                        }
                        // Prefer IEquatable<T>.Equals(T) when the managed type
                        // provides it; otherwise honor its object override.
                        let methods = self
                            .assembly(actual.assembly)?
                            .type_def(actual.token)?
                            .methods
                            .clone();
                        for token in methods {
                            let definition = self.assembly(actual.assembly)?.method(token)?.clone();
                            if (definition.name == "Equals" || definition.name.ends_with(".Equals"))
                                && definition.signature.has_this
                                && definition.signature.params.len() == 1
                                && definition.signature.return_type == TypeSig::Bool
                            {
                                let parameter = self.resolve_sig(
                                    actual.assembly,
                                    &definition.signature.params[0],
                                    &actual.generic_args,
                                    &[],
                                )?;
                                if parameter == actual && self.assignable(right, &actual)? {
                                    return Ok(self
                                        .invoke_managed(
                                            MethodHandle {
                                                assembly: actual.assembly,
                                                token,
                                                type_args: (actual.generic_args.clone()).into(),
                                                method_args: (vec![]).into(),
                                            },
                                            vec![left.clone(), right.clone()],
                                        )?
                                        .ok_or_else(|| invalid("Equals returned void"))?
                                        .as_i32()?
                                        != 0);
                                }
                            }
                        }
                        let ext = ExternalMethod {
                            owner: self.builtin_type("System.Object"),
                            name: "Equals".into(),
                            signature: signature(true, vec![TypeSig::Object], TypeSig::Bool),
                            assembly: actual.assembly,
                            method_args: vec![],
                            method_token: None,
                        };
                        if let CallTarget::Managed(method) =
                            self.virtual_target(CallTarget::External(std::sync::Arc::new(ext)), left)?
                        {
                            Ok(self
                                .invoke_managed(method, vec![left.clone(), right.clone()])?
                                .ok_or_else(|| invalid("Equals returned void"))?
                                .as_i32()?
                                != 0)
                        } else {
                            Ok(false)
                        }
                    }
                }
            }
            (_, Value::Object(object)) => {
                if let ObjectData::Boxed { value, .. } = self.heap.get(*object)?.clone() {
                    self.intrinsic_equal(left, &value)
                } else {
                    Ok(false)
                }
            }
            (Value::Object(object), _) => {
                if let ObjectData::Boxed { value, .. } = self.heap.get(*object)?.clone() {
                    self.intrinsic_equal(&value, right)
                } else {
                    Ok(false)
                }
            }
            _ => Ok(false),
        }
    }

    fn exception_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        key: &MethodKey,
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this {
            return Err(unsupported(e));
        }
        if (matches!(e.name.as_str(), "GetType" | "GetHashCode") && key.parameter_types.is_empty())
            || (e.name == "Equals" && key.parameter_types == ["System.Object"])
        {
            return self.object_call(e, args);
        }
        let object = args.first().ok_or_else(|| unsupported(e))?.as_object()?;
        if e.name == ".ctor" {
            if key.type_name == "System.TypeInitializationException" {
                return self.type_initialization_exception_constructor(e, args, object);
            }
            if matches!(key.type_name.as_str(), "System.ArgumentException" | "System.ArgumentNullException" | "System.ArgumentOutOfRangeException") {
                return self.argument_exception_constructor(e, args, key, object);
            }
            let (message, inner) = match &key.parameter_types[..] {
                [] => (default_exception_message(&key.type_name), None),
                [text] if text == "System.String" => (
                    if matches!(args[1], Value::Null) {
                        default_exception_message(&key.type_name)
                    } else {
                        String::from_utf16_lossy(&self.string_value(&args[1])?)
                    },
                    None,
                ),
                [text, exception] if text == "System.String" && exception == "System.Exception" => {
                    (
                        if matches!(args[1], Value::Null) {
                            default_exception_message(&key.type_name)
                        } else {
                            String::from_utf16_lossy(&self.string_value(&args[1])?)
                        },
                        if matches!(args[2], Value::Null) {
                            None
                        } else {
                            Some(args[2].as_object()?)
                        },
                    )
                }
                _ => return Err(unsupported(e)),
            };
            if matches!(self.heap.get(object)?, ObjectData::Exception { .. }) {
                if let ObjectData::Exception {
                    message: target,
                    inner: target_inner,
                    ..
                } = self.heap.get_mut(object)?
                {
                    *target = message;
                    *target_inner = inner;
                }
            } else if matches!(self.heap.get(object)?, ObjectData::Instance { .. }) {
                // Managed subclasses retain all of their normal fields. The
                // native Exception base payload lives in GC-visible fields.
                let message = self.string(&message)?;
                self.set_native_field(object, EXCEPTION_MESSAGE, Value::Object(message))?;
                self.set_native_field(
                    object,
                    EXCEPTION_INNER,
                    inner.map(Value::Object).unwrap_or(Value::Null),
                )?;
                self.set_native_field(object, EXCEPTION_TRACE, Value::Null)?;
            } else {
                return Err(invalid("exception constructor requires an exception instance").into());
            }
            Ok(None)
        } else {
            let (ty, message, inner, stack_trace) = self.exception_details(object)?;
            let (stored_message, named_parameter) = match self.heap.get(object)? {
                ObjectData::Instance { ty, fields } => (
                    fields.get(&synthetic(ty, EXCEPTION_MESSAGE))
                        .filter(|value| matches!(value, Value::Object(_))).cloned(),
                    matches!(fields.get(&synthetic(ty, 0xff00_0024)), Some(Value::Object(_))),
                ),
                _ => (None, false),
            };
            match (e.name.as_str(), args.len()) {
                ("set_HResult", 2)
                    if e.signature.params == [TypeSig::I4]
                        && e.signature.return_type == TypeSig::Void
                        && e.signature.generic_arity == 0
                        && e.method_args.is_empty() =>
                {
                    self.set_exception_hresult(object, args[1].as_i32()?)?;
                    Ok(None)
                }
                ("get_HResult", 1)
                    if e.signature.params.is_empty()
                        && e.signature.return_type == TypeSig::I4
                        && e.signature.generic_arity == 0
                        && e.method_args.is_empty() =>
                {
                    if let Some(code) = self.explicit_exception_hresult(object)? {
                        return Ok(Some(Value::I32(code)));
                    }
                    // Defaults observed for the exceptions used by the fixed
                    // legacy-disabled profile. Explicit native HRESULT payloads
                    // are handled before this fallback by native_hresult_call.
                    let code = match self.base_type_name(&ty)?.as_str() {
                        "System.ArgumentException" => 0x8007_0057_u32,
                        "System.ArgumentNullException" => 0x8000_4003_u32,
                        "System.ArgumentOutOfRangeException" => 0x8013_1502_u32,
                        "System.UriFormatException" => 0x8013_1537_u32,
                        "System.TypeInitializationException" => 0x8013_1534_u32,
                        "System.NotSupportedException" => 0x8013_1515_u32,
                        "System.PlatformNotSupportedException" => 0x8013_1539_u32,
                        _ => return Err(unsupported(e)),
                    };
                    Ok(Some(Value::I32(code as i32)))
                }
                ("get_TypeName", 1) if key.type_name == "System.TypeInitializationException" =>
                {
                    if !e.owner.is_builtin() || !e.owner.generic_args.is_empty()
                        || !self.async_signature_shape(e, args, true, 0, &[], &TypeHandle::builtin(14)) {
                        return Err(unsupported(e));
                    }
                    self.type_initialization_exception_name(object).map(Some).map_err(Into::into)
                }
                ("get_Message", 1) => {
                    if self.native_field(object, 0xff00_0026).ok() == Some(Value::I32(1)) {
                        return self.argument_exception_message(object).map(Some);
                    }
                    match stored_message {
                        Some(value) if !named_parameter => Ok(Some(value)),
                        _ => Ok(Some(Value::Object(self.string(&message)?))),
                    }
                },
                ("get_ParamName", 1)
                    if e.signature.params.is_empty()
                        && e.signature.return_type == TypeSig::String =>
                {
                    if let ObjectData::Instance { ty, fields } = self.heap.get(object)? {
                        if let Some(parameter) = fields.get(&synthetic(ty, 0xff00_0024)) {
                            return Ok(Some(parameter.clone()));
                        }
                    }
                    // ArgumentException constructors without a parameter name
                    // retain null; absence of metadata is a legitimate value.
                    Ok(Some(Value::Null))
                }
                ("get_ActualValue", 1)
                    if e.signature.params.is_empty()
                        && e.signature.return_type == TypeSig::Object
                        && e.signature.generic_arity == 0 && e.method_args.is_empty() =>
                {
                    Ok(Some(self.native_field(object, 0xff00_0025).unwrap_or(Value::Null)))
                }
                ("get_Data", 1) => self.exception_data(object).map(Some).map_err(Into::into),
                ("get_InnerException", 1) => {
                    Ok(Some(inner.map(Value::Object).unwrap_or(Value::Null)))
                }
                ("get_StackTrace", 1) => {
                    if stack_trace.is_empty() {
                        Ok(Some(Value::Null))
                    } else {
                        Ok(Some(Value::Object(self.string(&stack_trace.join("\n"))?)))
                    }
                }
                ("ToString", 1) => {
                    if self.native_field(object, 0xff00_0026).ok() == Some(Value::I32(1)) {
                        let value = self.argument_exception_message(object)?;
                        let message = self.string_value(&value)?;
                        let mut text: Vec<u16> = self.type_name(&ty)?.encode_utf16().collect();
                        if !message.is_empty() {
                            text.extend(": ".encode_utf16());
                            text.extend(message);
                        }
                        return Ok(Some(Value::Object(self.string_utf16(text)?)));
                    }
                    let mut text: Vec<u16> = format!("{}: ", self.type_name(&ty)?)
                        .encode_utf16().collect();
                    if let Some(value) = stored_message {
                        text.extend(self.string_value(&value)?);
                    } else {
                        text.extend(message.encode_utf16());
                    }
                    Ok(Some(Value::Object(self.string_utf16(text)?)))
                }
                ("GetBaseException", 1) => {
                    let mut current = object;
                    let mut seen = HashSet::default();
                    loop {
                        if !seen.insert(current) {
                            return Err(invalid("cyclic exception chain").into());
                        }
                        match self.exception_details(current)?.2 {
                            Some(next) => current = next,
                            None => break,
                        }
                    }
                    Ok(Some(Value::Object(current)))
                }
                _ => Err(unsupported(e)),
            }
        }
    }

    fn argument_exception_constructor(
        &mut self, e: &ExternalMethod, args: &[Value], key: &MethodKey, object: ObjectRef,
    ) -> VmResult<Option<Value>> {
        let family = key.type_name.as_str();
        let types: Vec<_> = key.parameter_types.iter().map(String::as_str).collect();
        let expected: Vec<_> = types.iter().map(|name| self.builtin_type(name)).collect();
        if !e.owner.is_builtin() || !e.owner.generic_args.is_empty()
            || !self.async_signature_shape(e, args, true, 0, &expected, &TypeHandle::builtin(1))
        { return Err(unsupported(e)); }
        let argument = family == "System.ArgumentException";
        let range = family == "System.ArgumentOutOfRangeException";
        let mut parameter = Value::Null;
        let mut actual = Value::Null;
        let mut inner = Value::Null;
        let mut default = false;
        let message = match types.as_slice() {
            [] => { default = true; Value::Null },
            ["System.String"] if argument => args[1].clone(),
            ["System.String"] => { parameter = args[1].clone(); default = true; Value::Null },
            ["System.String", "System.String"] if argument => {
                parameter = args[2].clone(); args[1].clone()
            },
            ["System.String", "System.String"] => {
                parameter = args[1].clone(); args[2].clone()
            },
            ["System.String", "System.Exception"] => {
                inner = args[2].clone(); args[1].clone()
            },
            ["System.String", "System.String", "System.Exception"] if argument => {
                parameter = args[2].clone(); inner = args[3].clone(); args[1].clone()
            },
            ["System.String", "System.Object", "System.String"] if range => {
                parameter = args[1].clone(); actual = args[2].clone(); args[3].clone()
            },
            _ => return Err(unsupported(e)),
        };
        let _root = self.heap.root(object)?;
        let message = if default {
            Value::Object(self.string(match family {
                "System.ArgumentNullException" => "Value cannot be null.",
                "System.ArgumentOutOfRangeException" => "Specified argument was out of the range of valid values.",
                _ => "Value does not fall within the expected range.",
            })?)
        } else { message };
        let (ty, mut fields) = match self.heap.get(object)?.clone() {
            ObjectData::Instance { ty, fields } => (ty, fields),
            ObjectData::Exception { ty, .. } => (ty, crate::value::FieldMap::new()),
            _ => return Err(invalid("argument exception constructor requires an exception instance").into()),
        };
        for (token, value) in [
            (EXCEPTION_MESSAGE, message), (EXCEPTION_INNER, inner), (EXCEPTION_TRACE, Value::Null),
            (0xff00_0024, parameter), (0xff00_0025, actual), (0xff00_0026, Value::I32(1)),
        ] { fields.insert(synthetic(&ty, token), value); }
        *self.heap.get_mut(object)? = ObjectData::Instance { ty, fields };
        Ok(None)
    }

    fn argument_exception_message(&mut self, object: ObjectRef) -> VmResult<Value> {
        let _root = self.heap.root(object)?;
        let message = self.native_field(object, EXCEPTION_MESSAGE)?;
        let parameter = self.native_field(object, 0xff00_0024)?;
        let actual = self.native_field(object, 0xff00_0025)?;
        let parameter = if matches!(parameter, Value::Null) { vec![] } else { self.string_value(&parameter)? };
        if parameter.is_empty() && matches!(actual, Value::Null) && !matches!(message, Value::Null) {
            return Ok(message);
        }
        let mut units = if matches!(message, Value::Null) {
            let ty = self.value_type(&Value::Object(object))?;
            let name = self.type_name(&ty)?;
            if name == "System.ArgumentException" {
                "Value does not fall within the expected range.".encode_utf16().collect()
            } else {
                format!("Exception of type '{name}' was thrown.").encode_utf16().collect()
            }
        } else { self.string_value(&message)? };
        if !parameter.is_empty() {
            units.extend(" (Parameter '".encode_utf16());
            units.extend(parameter);
            units.extend("')".encode_utf16());
        }
        if !matches!(actual, Value::Null) {
            units.extend("\nActual value was ".encode_utf16());
            // Object.ToString is non-generic. Its exact signature must survive
            // forwarding to a builtin numeric override's descriptor checks.
            let text = self.linq_interface(actual, "System.Object", vec![], "ToString",
                vec![], TypeSig::String, &[])?.ok_or_else(|| invalid("ActualValue.ToString returned void"))?;
            if !matches!(text, Value::Null) { units.extend(self.string_value(&text)?); }
            units.push(b'.' as u16);
        }
        Ok(Value::Object(self.string_utf16(units)?))
    }

    pub(crate) fn exception_details(
        &self,
        object: ObjectRef,
    ) -> Result<(TypeHandle, String, Option<ObjectRef>, Vec<String>)> {
        match self.heap.get(object)? {
            ObjectData::Exception {
                ty,
                message,
                inner,
                stack_trace,
            } => Ok((ty.clone(), message.clone(), *inner, stack_trace.clone())),
            ObjectData::Instance { ty, fields } => {
                let message = match fields.get(&synthetic(ty, EXCEPTION_MESSAGE)) {
                    Some(Value::Object(message)) => self.get_string(*message)?,
                    _ => default_exception_message(&self.type_name(ty)?),
                };
                let inner = match fields.get(&synthetic(ty, EXCEPTION_INNER)) {
                    Some(Value::Object(inner)) => Some(*inner),
                    _ => None,
                };
                let stack = match fields.get(&synthetic(ty, EXCEPTION_TRACE)) {
                    Some(Value::Object(array)) => match self.heap.get(*array)? {
                        ObjectData::Array { elements, .. } => elements
                            .iter()
                            .map(|value| self.get_string(value.as_object()?))
                            .collect::<Result<Vec<_>>>()?,
                        _ => return Err(invalid("exception stack storage is not an array")),
                    },
                    _ => vec![],
                };
                Ok((ty.clone(), message, inner, stack))
            }
            _ => Err(invalid("object has no exception payload")),
        }
    }

    pub(crate) fn replace_exception_trace(
        &mut self,
        object: ObjectRef,
        trace: Vec<String>,
    ) -> Result<()> {
        if let ObjectData::Exception { stack_trace, .. } = self.heap.get_mut(object)? {
            *stack_trace = trace;
            return Ok(());
        }
        let lines = trace
            .iter()
            .map(|line| self.string(line).map(Value::Object))
            .collect::<Result<Vec<_>>>()?;
        let array = self.make_array(TypeHandle::builtin(14), lines)?;
        self.set_native_field(object, EXCEPTION_TRACE, Value::Object(array))
    }

    pub(crate) fn append_exception_trace(
        &mut self,
        object: ObjectRef,
        frame: String,
    ) -> Result<()> {
        if let ObjectData::Exception { stack_trace, .. } = self.heap.get_mut(object)? {
            stack_trace.push(frame);
            return Ok(());
        }
        let stored = self
            .native_field(object, EXCEPTION_TRACE)
            .unwrap_or(Value::Null);
        let line = self.string(&frame)?;
        if let Value::Object(array) = stored {
            match self.heap.get_mut(array)? {
                ObjectData::Array {
                    elements, lengths, ..
                } => {
                    elements.push(Value::Object(line))?;
                    lengths[0] = elements.len();
                }
                _ => return Err(invalid("exception stack storage is not an array")),
            }
        } else {
            let array = self.make_array(TypeHandle::builtin(14), vec![Value::Object(line)])?;
            self.set_native_field(object, EXCEPTION_TRACE, Value::Object(array))?;
        }
        Ok(())
    }

    pub(crate) fn reflection_object(&mut self, target: RuntimeToken) -> Result<ObjectRef> {
        // A core-library definition of a natively implemented type (bound by
        // name, e.g. Assembly.GetType) is the same System.Type as the intrinsic.
        let target = match target {
            RuntimeToken::Type(ty) if self.corlib_il.is_some() => RuntimeToken::Type(self.canonical_corlib_type(&ty)?.into()),
            other => other,
        };
        let mut intrinsic_cache = None;
        if let RuntimeToken::Field(field) = &target {
            if self.intrinsic_literal_field(field)?.is_some() {
                let mut cache_owner = self.builtin_type("UnityClr.IntrinsicLiteralFieldInfoCache");
                cache_owner.generic_args = (vec![field.owner.clone()]).into();
                let key = FieldHandle::new(usize::MAX, field.token, cache_owner);
                if let Some(value) = self.statics.get(&key) { return value.as_object(); }
                intrinsic_cache = Some(key);
            }
        }
        if let RuntimeToken::Method(method) = &target {
            if self.intrinsic_member_metadata_token(method).is_some() {
                let definition = self.reflection_method_definition(method)?;
                let owner = self.reflection_method_owner(method, &definition);
                if definition.name == ".ctor" {
                    return self.ca_member_object("System.Reflection.ConstructorInfo", &owner, method.token)?.as_object();
                }
                let mut cache_owner = self.builtin_type("System.Reflection.MethodInfo");
                cache_owner.generic_args = (vec![owner]).into();
                cache_owner.generic_args.extend(method.method_args.iter().cloned());
                let key = FieldHandle::new(usize::MAX, method.token, cache_owner);
                if let Some(value) = self.statics.get(&key) { return value.as_object(); }
                intrinsic_cache = Some(key);
            }
        }
        // Type objects have canonical reference identity, including when older
        // compilers compare typeof(T) and Object.GetType with raw IL bne.un.
        // Keep these wrappers rooted for the lifetime of this runtime, just as
        // their loaded type definitions remain available for that lifetime.
        let reflected_type = if let RuntimeToken::Type(reflected) = &target {
            if let Some(object) = self.reflection_types.get(reflected) {
                return Ok(*object);
            }
            Some(reflected.clone())
        } else {
            None
        };
        let ty = self.builtin_type(match &target {
            RuntimeToken::Type(_) => "System.Type",
            RuntimeToken::Method(_) => "System.Reflection.MethodInfo",
            RuntimeToken::Field(_) => "System.Reflection.FieldInfo",
        });
        let object = self.heap.allocate(ObjectData::Reflection { ty, target })?;
        if let Some(reflected) = reflected_type {
            self.reflection_types.insert(std::sync::Arc::unwrap_or_clone(reflected), object);
        }
        if let Some(key) = intrinsic_cache { self.statics.insert(key, Value::Object(object)); }
        Ok(object)
    }
    pub(crate) fn reflected_token(&self, value: &Value) -> Result<RuntimeToken> {
        match self.heap.get(value.as_object()?)? {
            ObjectData::Reflection { target, .. } => Ok(target.clone()),
            _ => Err(argument("expected reflection object")),
        }
    }
    pub(crate) fn reflected_type(&self, value: &Value) -> Result<TypeHandle> {
        match self.reflected_token(value)? {
            RuntimeToken::Type(ty) => Ok(std::sync::Arc::unwrap_or_clone(ty)),
            _ => Err(argument("expected Type")),
        }
    }
    fn exact_value_type(&mut self, value: &Value) -> Result<TypeHandle> {
        self.value_type(value)
    }

    pub(crate) fn reflection_base_type(&mut self, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
        if let Some(base)=self.bcl_reflection_base(ty){return base;}
        if matches!(
            self.compound_elements.get(ty),
            Some((_, CompoundTypeKind::ByRef | CompoundTypeKind::Pointer))
        ) {
            return Ok(None);
        }
        if !ty.is_builtin() {
            let definition = self.assembly(ty.assembly)?.type_def(ty.token)?.clone();
            let arguments = self.reflection_type_context(ty)?;
            return definition
                .extends
                .map(|token| self.resolve_type(ty.assembly, token, &arguments, &[]))
                .transpose();
        }
        if self.array_types.contains_key(ty) {
            return Ok(Some(self.builtin_type("System.Array")));
        }
        let name = self.base_type_name(ty)?;
        let parent = match name.as_str() {
            "System.Object" => return Ok(None),
            "System.Enum" => "System.ValueType",
            "System.Globalization.Calendar" => "System.Object",
            "System.Globalization.GregorianCalendar"
            | "System.Globalization.ThaiBuddhistCalendar"
            | "System.Globalization.KoreanCalendar"
            | "System.Globalization.TaiwanCalendar"
            | "System.Globalization.JapaneseCalendar" => "System.Globalization.Calendar",
            "System.ValueType" | "System.String" | "System.Array" => "System.Object",
            "System.Boolean" | "System.Char" | "System.SByte" | "System.Byte" | "System.Int16"
            | "System.UInt16" | "System.Int32" | "System.UInt32" | "System.Int64"
            | "System.UInt64" | "System.IntPtr" | "System.UIntPtr" | "System.Single"
            | "System.Double" | "System.Void" => "System.ValueType",
            _ => {
                if let Some(base) = self.intrinsic_declared_base(ty) {
                    return base;
                }
                return Err(Error::Unsupported(format!(
                    "reflection BaseType for intrinsic {name}"
                )));
            }
        };
        Ok(Some(self.builtin_type(parent)))
    }

    pub(crate) fn reflection_generic_arity(&self, ty: &TypeHandle) -> Result<usize> {
        if self.compound_elements.contains_key(ty) || self.is_generic_parameter(ty) {
            return Ok(0);
        }
        if !ty.is_builtin() {
            return Ok(self
                .assembly(ty.assembly)?
                .generic_params
                .iter()
                .filter(|parameter| parameter.owner == ty.token)
                .count());
        }
        if let Some(arity) = self.intrinsic_generic_arity(&self.base_type_name(ty)?) {
            return Ok(arity);
        }
        Ok(self
            .base_type_name(ty)?
            .rsplit_once('`')
            .and_then(|(_, arity)| arity.parse().ok())
            .unwrap_or(0))
    }

    pub(crate) fn reflection_contains_generic_parameters(&self, ty: &TypeHandle) -> Result<bool> {
        let mut pending = vec![(ty, 0usize)];
        let mut contains = false;
        while let Some((ty, depth)) = pending.pop() {
            if depth > 128 {
                return Err(Error::TypeLoad(
                    "reflection type nesting exceeds 128".into(),
                ));
            }
            if self.is_generic_parameter(ty) {
                contains = true;
                continue;
            }
            if let Some((element, _)) = self.compound_elements.get(ty) {
                pending.push((element, depth + 1));
            } else {
                contains |= self.reflection_generic_arity(ty)? > 0 && ty.generic_args.is_empty();
                pending.extend(ty.generic_args.iter().map(|argument| (argument, depth + 1)));
            }
        }
        Ok(contains)
    }

    pub(crate) fn reflection_method_definition(&self, method: &MethodHandle) -> Result<MethodDef> {
        if method.assembly == usize::MAX {
            if let Some(definition) = self.bcl_reflection_definition(method.token) {
                return definition;
            }
            if let Some(definition) = self.initialization_reflection_definition(method.token) {
                return definition;
            }
            if let Some(definition) = self.gc_reflection_definition(method.token) {
                return definition;
            }
            if let Some(definition) = self.intrinsic_collection_definition(method.token) {
                return definition;
            }
            if let Some(definition) = self.intrinsic_delegate_definition(method.token) {
                return definition;
            }
            if let Some(definition) = self.corlib_reflection_definition(method.token) {
                return definition;
            }
            return object_reflection_methods()
                .into_iter()
                .find(|definition| definition.token == method.token)
                .ok_or_else(|| invalid("unknown intrinsic reflection method"));
        }
        Ok(self
            .assembly(method.assembly)?
            .method(method.token)?
            .clone())
    }

    pub(crate) fn reflection_method_owner(
        &self,
        method: &MethodHandle,
        definition: &MethodDef,
    ) -> TypeHandle {
        let mut owner = TypeHandle {
            assembly: method.assembly,
            token: definition.owner,
            generic_args: (method.type_args.clone()).into(),
        };
        if self.intrinsic_member_metadata_token(method).is_some() && !owner.generic_args.is_empty() {
            let open = TypeHandle::builtin(definition.owner);
            if owner.generic_args.iter().enumerate().all(|(position, argument)| {
                self.generic_parameter_info(argument).is_ok_and(|info| info.is_some_and(|info|
                    info.position == position && info.declaring_type == open && info.declaring_method.is_none()))
            }) {
                owner.generic_args.clear();
            }
        }
        owner
    }

    fn reflection_parameter_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        if !e.signature.has_this || args.len() != 1 {
            return Err(unsupported(e));
        }
        let object = args[0].as_object()?;
        match e.name.as_str() {
            "get_Position" => Ok(Some(self.native_field(object, PARAMETER_POSITION)?)),
            "get_Name" => Ok(Some(self.native_field(object, PARAMETER_NAME)?)),
            "get_Attributes" => Ok(Some(self.native_field(object, PARAMETER_ATTRIBUTES)?)),
            "get_IsIn" | "get_IsOut" | "get_IsOptional" => {
                let mask = match e.name.as_str() {
                    "get_IsIn" => 1,
                    "get_IsOut" => 2,
                    _ => 16,
                };
                Ok(boolean(
                    self.native_field(object, PARAMETER_ATTRIBUTES)?.as_i32()? & mask != 0,
                ))
            }
            "get_ParameterType" => match self.native_field(object, PARAMETER_TYPE)? {
                Value::Token(RuntimeToken::Type(ty)) => Ok(Some(Value::Object(
                    self.reflection_object(RuntimeToken::Type(ty))?,
                ))),
                _ => Err(invalid("invalid ParameterInfo type storage").into()),
            },
            // Additional default-value members use reflection_completion.
            // Custom attribute instances use the metadata-backed CA module.
            _ => Err(unsupported(e)),
        }
    }

    fn reflection_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
        key: &MethodKey,
    ) -> VmResult<Option<Value>> {
        reflection_intrinsics::call(self, e, args, key)
    }

    fn reflection_is_defined(
        &self,
        token: &RuntimeToken,
        attribute_type_name: &str,
    ) -> Result<bool> {
        let (assembly, parent) = match token {
            RuntimeToken::Type(ty) if !ty.is_builtin() => (ty.assembly, ty.token),
            RuntimeToken::Type(_) => return Ok(false),
            RuntimeToken::Method(method) => (method.assembly, method.token),
            RuntimeToken::Field(field) => (field.assembly, field.token),
        };
        self.assembly(assembly)?
            .has_custom_attribute(parent, attribute_type_name)
    }

    fn reflection_name(&self, value: &Value) -> Result<String> {
        if matches!(value, Value::Null) {
            return Err(null_argument("name"));
        }
        Ok(String::from_utf16_lossy(&self.string_value(value)?))
    }

    #[cfg(test)]
    fn reflect_find_field(&mut self, ty: &TypeHandle, name: &str) -> VmResult<Option<FieldHandle>> {
        self.reflect_find_field_flags(ty, name, ReflectionFlags::DEFAULT)
    }

    fn reflect_find_field_flags(
        &mut self,
        ty: &TypeHandle,
        name: &str,
        flags: ReflectionFlags,
    ) -> VmResult<Option<FieldHandle>> {
        let fields = self.reflect_fields_flags(ty, flags)?;
        let mut found: Option<(FieldHandle, TypeHandle)> = None;
        for field in fields {
            let (field_name, declaring) = if let Some(row) = self.intrinsic_literal_field(&field)? {
                (row.name.to_string(), self.builtin_type(row.owner))
            } else { (self.assembly(field.assembly)?.field(field.token)?.name.clone(), field.owner.clone()) };
            if !flags.matches_name(&field_name, name)? {
                continue;
            }
            if let Some((_, previous_owner)) = &found {
                if *previous_owner == declaring {
                    return Err(managed(
                        "System.Reflection.AmbiguousMatchException",
                        "multiple fields match",
                    )
                    .into());
                }
                // The enumeration is derived-to-base. A more-derived field is
                // the result of GetField, even though GetFields retains both.
                break;
            }
            found = Some((field, declaring));
        }
        Ok(found.map(|(field, _)| field))
    }

    #[cfg(test)]
    fn reflect_fields(&mut self, ty: &TypeHandle) -> VmResult<Vec<FieldHandle>> {
        self.reflect_fields_flags(ty, ReflectionFlags::DEFAULT)
    }

    fn reflect_fields_flags(
        &mut self,
        ty: &TypeHandle,
        flags: ReflectionFlags,
    ) -> VmResult<Vec<FieldHandle>> {
        if flags.0 & (4 | 8) == 0 || flags.0 & (16 | 32) == 0 {
            return Ok(vec![]);
        }
        let mut current = Some(ty.clone());
        let mut visited = HashSet::default();
        let mut result = Vec::new();
        while let Some(owner) = current {
            if !visited.insert(owner.clone()) || visited.len() > 128 {
                return Err(Error::TypeLoad(
                    "cyclic or excessively deep reflection field inheritance".into(),
                )
                .into());
            }
            if owner.is_builtin() {
                if let Some(rows) = self.intrinsic_literal_fields(&owner)? {
                    if flags.0 & 32 != 0 {
                        return Err(Error::Unsupported("Nonpublic Calendar field reflection requires additional metadata and storage contracts.".into()).into());
                    }
                    for row in rows {
                        if flags.includes(row.flags, &owner != ty) {
                            result.push(FieldHandle::new(usize::MAX, row.token, ty.clone()));
                        }
                    }
                    if flags.declared_only() { break; }
                    current = self.reflection_base_type(&owner)?;
                    continue;
                }
                let name = self.base_type_name(&owner)?;
                if !matches!(name.as_str(), "System.Object" | "System.ValueType" | "System.Enum" | "System.Attribute") {
                    // The player's own core library declares the fields. Only
                    // those with a mapped store can be read.
                    if let Some(corlib) = self.corlib_il
                        && let Ok(mut declared) = self.find_type(corlib, &name)
                    {
                        declared.generic_args = owner.generic_args.clone();
                        for token in self.assembly(corlib)?.type_def(declared.token)?.fields.clone() {
                            if flags.includes(self.assembly(corlib)?.field(token)?.flags, &owner != ty) {
                                result.push(FieldHandle::new(corlib, token, declared.clone()));
                            }
                        }
                        if flags.declared_only() { break; }
                        current = self.reflection_base_type(&owner)?;
                        continue;
                    }
                    return Err(Error::Unsupported(format!(
                        "field reflection for intrinsic {}",
                        self.type_name(&owner)?
                    ))
                    .into());
                }
                break;
            }
            let definition = self
                .assembly(owner.assembly)?
                .type_def(owner.token)?
                .clone();
            for token in definition.fields {
                let field = self.assembly(owner.assembly)?.field(token)?;
                if flags.includes(field.flags, &owner != ty) {
                    result.push(FieldHandle::new(owner.assembly, token, owner.clone()));
                }
            }
            if flags.declared_only() {
                break;
            }
            current = self.reflection_base_type(&owner)?;
        }
        Ok(result)
    }

    fn reflection_get_field_value(
        &mut self,
        field: &FieldHandle,
        target: &Value,
    ) -> VmResult<Value> {
        let definition = self.assembly(field.assembly)?.field(field.token)?.clone();
        if definition.flags & 0x10 != 0 {
            if definition.flags & 0x40 != 0 {
                if let Some(value) = definition.constant { return self.constant_value(value).map_err(Into::into); }
            }
            return self.read_static_field(field).map_err(|error| self.wrap_type_initialization_for_reflection(error));
        }
        let object = match target {
            Value::Object(object) => *object,
            Value::Null => {
                return Err(managed(
                    "System.Reflection.TargetException",
                    "instance field requires a target",
                )
                .into())
            }
            _ => return Err(argument("instance field target must be an object").into()),
        };
        let mapped = self.overlaid_list_field(target, field)?;
        // Collections create their `SyncRoot` on demand.
        if mapped.is_none() && self.corlib_il == Some(field.assembly) && definition.name == "_syncRoot" {
            return Ok(Value::Null);
        }
        let field = mapped.as_ref().unwrap_or(field);
        match self.heap.get(object)? {
            ObjectData::Instance { fields, .. } => fields.get(field).cloned().ok_or_else(|| {
                Trap::from(managed(
                    "System.ArgumentException",
                    "field is not defined on target",
                ))
            }),
            ObjectData::Boxed {
                value: Value::Struct(value),
                ..
            } => value.fields.get(field).cloned().ok_or_else(|| {
                Trap::from(managed(
                    "System.ArgumentException",
                    "field is not defined on target",
                ))
            }),
            _ => Err(managed("System.Reflection.TargetException", "invalid field target").into()),
        }
    }

    pub(crate) fn reflection_set_field_value(
        &mut self,
        field: &FieldHandle,
        target: &Value,
        value: Value,
    ) -> VmResult<()> {
        let definition = self.assembly(field.assembly)?.field(field.token)?.clone();
        if definition.flags & 0x40 != 0 {
            return Err(managed(
                "System.FieldAccessException",
                "literal fields cannot be assigned",
            )
            .into());
        }
        if definition.flags & 0x10 != 0 {
            return self.write_static_field(field, value)
                .map_err(|error| self.wrap_type_initialization_for_reflection(error));
        }
        let object = match target {
            Value::Object(object) => *object,
            Value::Null => {
                return Err(managed(
                    "System.Reflection.TargetException",
                    "instance field requires a target",
                )
                .into())
            }
            _ => return Err(argument("instance field target must be an object").into()),
        };
        match self.heap.get_mut(object)? {
            ObjectData::Instance { fields, .. } => {
                let slot = fields.get_mut(field).ok_or_else(|| {
                    managed("System.ArgumentException", "field is not defined on target")
                })?;
                *slot = value;
                Ok(())
            }
            ObjectData::Boxed { value: boxed, .. } => match boxed {
                Value::Struct(structure) => {
                    let slot = structure.fields.get_mut(field).ok_or_else(|| {
                        managed("System.ArgumentException", "field is not defined on target")
                    })?;
                    *slot = value;
                    Ok(())
                }
                _ => Err(managed(
                    "System.Reflection.TargetException",
                    "invalid boxed field target",
                )
                .into()),
            },
            _ => Err(managed("System.Reflection.TargetException", "invalid field target").into()),
        }
    }

    pub(crate) fn reflection_call_target(
        &self,
        method: &MethodHandle,
        definition: &MethodDef,
    ) -> CallTarget {
        if method.assembly == usize::MAX {
            CallTarget::External(std::sync::Arc::new(ExternalMethod {
                owner: self.reflection_method_owner(method, definition),
                name: definition.name.clone(),
                signature: definition.signature.clone(),
                assembly: usize::MAX,
                method_args: vec![],
                method_token: None,
            }))
        } else {
            CallTarget::Managed(method.clone())
        }
    }

    pub(crate) fn reflect_methods(
        &mut self,
        ty: &TypeHandle,
        flags: ReflectionFlags,
        name: Option<&str>,
    ) -> VmResult<Vec<MethodHandle>> {
        if flags.0 & (4 | 8) == 0 || flags.0 & (16 | 32) == 0 {
            return Ok(vec![]);
        }
        if name.is_some_and(|name| flags.matches_name("Invoke", name).unwrap_or(false)) {
            if let Some(method) = self.intrinsic_delegate_invoke(ty) {
                let method = method?;
                let definition = self.reflection_method_definition(&method)?;
                return Ok(if flags.includes(definition.flags, false) { vec![method] } else { Vec::new() });
            }
        }
        let mut current = Some(ty.clone());
        let mut visited = HashSet::default();
        let mut slots: Vec<CallTarget> = Vec::new();
        let mut result = Vec::new();
        while let Some(owner) = current {
            if !visited.insert(owner.clone()) || visited.len() > 128 {
                return Err(Error::TypeLoad(
                    "cyclic or excessively deep reflection method inheritance".into(),
                )
                .into());
            }
            let mut recorded_collection_add = false;
            let methods = if owner.is_builtin() {
                if self.bcl_reflection_known(&owner) && flags.0 & 32 != 0 {
                    return Err(Error::Unsupported("nonpublic BCL method discovery is outside the recorded public descriptor profile".into()).into());
                }
                let builtin = self.base_type_name(&owner)?;
                // These built-in bases cannot contribute a custom-named
                // method. Their complete intrinsic reflection surfaces remain
                // explicit unsupported cases rather than invented metadata.
                if matches!(builtin.as_str(), "System.ValueType" | "System.Enum") {
                    if let Some(name) = name {
                        let mut matches_intrinsic = false;
                        for method in object_reflection_methods() {
                            if flags.matches_name(&method.name, name)? {
                                matches_intrinsic = true;
                                break;
                            }
                        }
                        if !matches_intrinsic {
                            break;
                        }
                    }
                }
                let initialization_methods = if self.initialization_reflection_has_name(&owner, flags, name)? {
                    self.initialization_reflection_members(&owner)
                } else { None };
                let collection_methods = if name.is_some_and(|requested| flags.matches_name("Add", requested).unwrap_or(false)) {
                    self.intrinsic_collection_members(&owner)
                } else { None };
                let gc_methods = self.gc_reflection_members(&owner);
                let bcl_methods = self.bcl_reflection_members(&owner);
                if let Some(methods) = bcl_methods {
                    methods?.iter().map(|method| self.reflection_method_definition(method))
                        .collect::<Result<Vec<_>>>()?
                } else if let Some(methods) = initialization_methods.or(collection_methods).or(gc_methods) {
                    recorded_collection_add = true;
                    methods?
                        .iter().map(|method| self.reflection_method_definition(method))
                        .collect::<Result<Vec<_>>>()?
                } else if builtin != "System.Object" {
                    match self.corlib_reflection_members(&owner) {
                        Some(methods) => methods?
                            .iter()
                            .map(|method| self.reflection_method_definition(method))
                            .collect::<Result<Vec<_>>>()?,
                        None => {
                            return Err(Error::Unsupported(format!(
                                "method reflection for intrinsic {}",
                                self.type_name(&owner)?
                            ))
                            .into())
                        }
                    }
                } else {
                    object_reflection_methods()
                }
            } else {
                let assembly = self.assembly(owner.assembly)?;
                assembly
                    .type_def(owner.token)?
                    .methods
                    .iter()
                    .map(|token| assembly.method(*token).cloned())
                    .collect::<Result<Vec<_>>>()?
            };
            for definition in methods {
                if definition.name == ".ctor" || definition.name == ".cctor" {
                    continue;
                }
                if let Some(name) = name {
                    if !flags.matches_name(&definition.name, name)? {
                        continue;
                    }
                }
                let method = MethodHandle {
                    assembly: owner.assembly,
                    token: definition.token,
                    type_args: if owner.is_builtin() { (self.reflection_type_context(&owner)?).into() } else { (owner.generic_args.clone()).into() },
                    method_args: (vec![]).into(),
                };
                if definition.flags & 0x40 != 0 {
                    let target = self.reflection_call_target(&method, &definition);
                    // Object's virtual methods use their real external root
                    // slot, so an override and its intrinsic base deduplicate.
                    let external_slot = object_reflection_methods()
                        .into_iter()
                        .find(|root| {
                            root.name == definition.name && root.signature == definition.signature
                        })
                        .map(|root| {
                            self.reflection_call_target(
                                &MethodHandle::new(usize::MAX, root.token),
                                &root,
                            )
                        });
                    let slot = self
                        .class_virtual_slot(&target, external_slot.as_ref().unwrap_or(&target))?;
                    let mut overridden = false;
                    for previous in &slots {
                        if self.same_slot(previous, &slot)? {
                            overridden = true;
                            break;
                        }
                    }
                    if overridden {
                        continue;
                    }
                    slots.push(slot);
                }
                if flags.includes(definition.flags, &owner != ty) {
                    result.push(method);
                }
            }
            // Independently recorded intrinsic declarations are selected only
            // for their known names; their base types contribute none of those
            // declarations. Full intrinsic method enumeration remains explicit.
            if flags.declared_only() || recorded_collection_add {
                break;
            }
            current = self.reflection_base_type(&owner)?;
            // The selected value families already record their own overrides;
            // their next inherited declarations are System.Object's methods.
            if self.bcl_reflection_known(ty)
                && current.as_ref().is_some_and(|base| self.base_type_name(base).ok().as_deref()==Some("System.ValueType")) {
                current = Some(TypeHandle::builtin(28));
            }
        }
        Ok(result)
    }

    fn reflect_find_method_flags(
        &mut self,
        ty: &TypeHandle,
        name: &str,
        parameters: Option<&[TypeHandle]>,
        flags: ReflectionFlags,
    ) -> VmResult<Option<MethodHandle>> {
        let candidates = self.reflect_methods(ty, flags, Some(name))?;
        let mut found = Vec::new();
        let mut signatures: HashMap<(Vec<TypeHandle>, bool, u32), TypeHandle> = HashMap::default();
        for method in candidates {
            let definition = self.reflection_method_definition(&method)?;
            let (type_args, method_args) = self.reflection_method_context(&method)?;
            let params = definition
                .signature
                .params
                .iter()
                .map(|s| self.resolve_sig(method.assembly, s, &type_args, &method_args))
                .collect::<Result<Vec<_>>>()?;
            if parameters.is_some_and(|p| p != params.as_slice()) {
                continue;
            }
            let owner = self.reflection_method_owner(&method, &definition);
            let key = (
                params,
                definition.signature.has_this,
                definition.signature.generic_arity,
            );
            if let Some(previous_owner) = signatures.get(&key) {
                if previous_owner != &owner {
                    continue;
                }
            } else {
                signatures.insert(key, owner);
            }
            found.push(method);
        }
        match found.len() {
            0 => Ok(None),
            1 => Ok(found.pop()),
            _ => Err(managed(
                "System.Reflection.AmbiguousMatchException",
                "multiple methods match",
            )
            .into()),
        }
    }
    pub(crate) fn reflection_invoke(
        &mut self,
        method: &MethodHandle,
        target: &Value,
        parameters: &[Value],
        parameter_array: Option<ObjectRef>,
    ) -> VmResult<Value> {
        let mark = self.transient_roots.len();
        self.transient_roots.push(target.clone());
        self.transient_roots.extend_from_slice(parameters);
        if let Some(array) = parameter_array {
            self.transient_roots.push(Value::Object(array));
        }
        let result = self.reflection_invoke_rooted(method, target, parameters, parameter_array);
        self.transient_roots.truncate(mark);
        result
    }

    fn reflection_invoke_rooted(
        &mut self,
        method: &MethodHandle,
        target: &Value,
        parameters: &[Value],
        parameter_array: Option<ObjectRef>,
    ) -> VmResult<Value> {
        self.reflection_invoke_with_options(
            method,
            target,
            parameters,
            parameter_array,
            0,
            &Value::Null,
            &Value::Null,
        )
    }

    fn interlocked_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        let sig = &e.signature;
        if e.name == "MemoryBarrier" && args.is_empty()
            && !sig.has_this && !sig.explicit_this && sig.calling_convention == 0
            && sig.sentinel.is_none() && sig.params.is_empty() && sig.return_type == TypeSig::Void
            && sig.generic_arity == 0 && e.method_args.is_empty() {
            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
            return Ok(None);
        }
        let Some((TypeSig::ByRef(element), operands)) = sig.params.split_first() else {
            return Err(unsupported(e));
        };
        if sig.has_this || sig.explicit_this || sig.calling_convention != 0 || sig.sentinel.is_some()
            || args.len() != sig.params.len() || sig.return_type != **element
            || !operands.iter().all(|op| op == element.as_ref()) {
            return Err(unsupported(e));
        }
        let generic = match (sig.generic_arity, e.method_args.as_slice(), element.as_ref()) {
            (0, [], TypeSig::MVar(_)) => return Err(unsupported(e)),
            (0, [], _) => false,
            (1, [ty], TypeSig::MVar(0)) if !self.is_value_type(ty)? => true,
            _ => return Err(unsupported(e)),
        };
        let integer = matches!(element.as_ref(), TypeSig::I4 | TypeSig::I8 | TypeSig::U4 | TypeSig::U8);
        let exchangeable = integer || generic || matches!(element.as_ref(),
            TypeSig::I | TypeSig::U | TypeSig::R4 | TypeSig::R8 | TypeSig::Object);
        let valid = match (e.name.as_str(), operands.len()) {
            ("CompareExchange", 2) | ("Exchange", 1) => exchangeable,
            ("Add", 1) | ("Increment" | "Decrement", 0) => integer,
            ("Read", 0) => matches!(element.as_ref(), TypeSig::I8 | TypeSig::U8),
            _ => false,
        };
        if !valid { return Err(unsupported(e)); }
        if generic {
            for operand in &args[1..] {
                if !self.assignable(operand, &e.method_args[0])? { return Err(unsupported(e)); }
            }
        }
        let pointer;
        let reference = match &args[0] {
            Value::ByRef(reference) => reference,
            // `ref *pointer`: the location is unmanaged memory.
            Value::NativeInt(address) if *address != 0 && !generic && !matches!(element.as_ref(), TypeSig::Object) => {
                let ty = self.resolve_sig(0, element, &[], &[])?;
                self.memory_view_layout(&ty)?;
                pointer = ManagedByRef::Native { address: *address as usize, element: ty.into(), read_only: false };
                &pointer
            }
            Value::NativeInt(0) | Value::Null => return Err(managed("System.NullReferenceException", "Interlocked location is null").into()),
            _ => return Err(invalid("Interlocked location must be a managed byref").into()),
        };
        // Runtime mutation is exclusive. This is an atomic operation within the
        // single managed-thread execution profile, not an OS threading stub.
        let old = self.read_byref(reference)?;
        match e.name.as_str() {
            "Read" => Ok(Some(old)),
            "CompareExchange" if args.len() == 3 => {
                if atomic_equal(&old, &args[2])? {
                    self.write_byref(reference, args[1].clone())?;
                }
                Ok(Some(old))
            }
            "Exchange" if args.len() == 2 => {
                self.write_byref(reference, args[1].clone())?;
                Ok(Some(old))
            }
            "Increment" | "Decrement" | "Add"
                if args.len() == if e.name == "Add" { 2 } else { 1 } =>
            {
                let delta = if e.name == "Add" {
                    args[1].clone()
                } else {
                    match old {
                        Value::I64(_) => Value::I64(if e.name == "Increment" { 1 } else { -1 }),
                        _ => Value::I32(if e.name == "Increment" { 1 } else { -1 }),
                    }
                };
                let value = match (old, delta) {
                    (Value::I32(a), Value::I32(b)) => Value::I32(a.wrapping_add(b)),
                    (Value::I64(a), Value::I64(b)) => Value::I64(a.wrapping_add(b)),
                    _ => return Err(unsupported(e)),
                };
                self.write_byref(reference, value.clone())?;
                Ok(Some(value))
            }
            _ => Err(unsupported(e)),
        }
    }
}

fn atomic_equal(a: &Value, b: &Value) -> Result<bool> {
    match (a, b) {
        (Value::F32(a), Value::F32(b)) => Ok(a.to_bits() == b.to_bits()),
        (Value::F64(a), Value::F64(b)) => Ok(a.to_bits() == b.to_bits()),
        (Value::I32(_), Value::I32(_))
        | (Value::I64(_), Value::I64(_))
        | (Value::NativeInt(_), Value::NativeInt(_))
        | (Value::Object(_), Value::Object(_))
        | (Value::Null, Value::Null)
        | (Value::Object(_), Value::Null)
        | (Value::Null, Value::Object(_)) => Ok(a == b),
        _ => Err(Error::Unsupported(
            "atomic operation for this value representation".into(),
        )),
    }
}
fn default_exception_message(name: &str) -> String {
    match name {
        "System.ArgumentException" => "Value does not fall within the expected range.".into(),
        "System.InvalidOperationException" => {
            "Operation is not valid due to the current state of the object.".into()
        }
        "System.NotSupportedException" => "Specified method is not supported.".into(),
        "System.NotImplementedException" => "The method or operation is not implemented.".into(),
        "System.NullReferenceException" => {
            "Object reference not set to an instance of an object.".into()
        }
        _ => format!("Exception of type '{name}' was thrown."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn external(
        vm: &mut Runtime,
        owner: &str,
        name: &str,
        has_this: bool,
        params: Vec<TypeSig>,
        result: TypeSig,
    ) -> ExternalMethod {
        ExternalMethod {
            owner: vm.builtin_type(owner),
            name: name.into(),
            signature: signature(has_this, params, result),
            assembly: 0,
            method_args: vec![],
            method_token: None,
        }
    }
    fn invoke(vm: &mut Runtime, e: ExternalMethod, args: Vec<Value>) -> VmResult<Option<Value>> {
        vm.invoke_target(CallTarget::External(e), args)
    }

    #[test]
    fn type_reference_identity_matches_runtime_handles_and_survives_collection() {
        let mut vm = Runtime::new();
        let get_type = external(
            &mut vm,
            "System.Object",
            "GetType",
            true,
            vec![],
            TypeSig::Object,
        );
        let runtime_handle_type = vm.builtin_type("System.RuntimeTypeHandle");
        let reflected_type = vm.builtin_type("System.Type");
        let mut from_handle = external(
            &mut vm,
            "System.Type",
            "GetTypeFromHandle",
            false,
            vec![TypeSig::ValueType(runtime_handle_type.token)],
            TypeSig::Class(reflected_type.token),
        );
        // These are registered intrinsic tokens, not rows in guest assembly 0.
        // The real API is RuntimeTypeHandle -> Type; Object -> Object was an
        // invalid test-only descriptor rejected by dev34's strict guard.
        from_handle.assembly = usize::MAX;
        let boxed = vm
            .heap
            .allocate(ObjectData::Boxed {
                ty: TypeHandle::builtin(8),
                value: Value::I32(42),
            })
            .unwrap();
        let observed = invoke(&mut vm, get_type, vec![Value::Object(boxed)])
            .unwrap()
            .unwrap();
        // The cache must retain the wrapper even between managed calls with no
        // stack or host root keeping this returned reference alive.
        vm.collect_garbage().unwrap();
        let expected = invoke(
            &mut vm,
            from_handle.clone(),
            vec![Value::Token(RuntimeToken::Type(TypeHandle::builtin(8)))],
        )
        .unwrap()
        .unwrap();
        assert_eq!(observed, expected);
        vm.heap.get(observed.as_object().unwrap()).unwrap();

        // Equal metadata names in different assembly versions are distinct
        // runtime types, and therefore need different canonical wrappers.
        let mut versions = Vec::new();
        for image in [
            include_bytes!("../../tests/fixtures/binding/v1/SharedDep.dll").as_slice(),
            include_bytes!("../../tests/fixtures/binding/v2/SharedDep.dll").as_slice(),
        ] {
            let assembly = vm.load_assembly(image).unwrap();
            let ty = vm.find_type(assembly, "Shared.Marker").unwrap();
            versions.push(
                invoke(
                    &mut vm,
                    from_handle.clone(),
                    vec![Value::Token(RuntimeToken::Type(ty))],
                )
                .unwrap()
                .unwrap(),
            );
        }
        assert_ne!(versions[0], versions[1]);
    }

    #[test]
    fn string_operations_preserve_utf16_code_units() {
        let mut vm = Runtime::new();
        let s = Value::Object(vm.string_utf16(vec![65, 0xD800, 66, 0xDC00]).unwrap());
        let e = external(
            &mut vm,
            "System.String",
            "Substring",
            true,
            vec![TypeSig::I4, TypeSig::I4],
            TypeSig::String,
        );
        let result = invoke(&mut vm, e, vec![s.clone(), Value::I32(1), Value::I32(2)])
            .unwrap()
            .unwrap();
        assert_eq!(vm.string_value(&result).unwrap(), [0xD800, 66]);
        let e = external(
            &mut vm,
            "System.String",
            "ToCharArray",
            true,
            vec![],
            TypeSig::SzArray(Box::new(TypeSig::Char)),
        );
        let result = invoke(&mut vm, e, vec![s]).unwrap().unwrap();
        assert_eq!(
            vm.array_elements(&result).unwrap(),
            [
                Value::I32(65),
                Value::I32(0xD800),
                Value::I32(66),
                Value::I32(0xDC00)
            ]
        );
    }

    #[test]
    fn culture_compare_is_supported_and_unknown_methods_remain_explicit() {
        let mut vm = Runtime::new();
        let a = Value::Object(vm.string("a").unwrap());
        let b = Value::Object(vm.string("b").unwrap());
        let e = external(
            &mut vm,
            "System.String",
            "Compare",
            false,
            vec![TypeSig::String, TypeSig::String],
            TypeSig::I4,
        );
        assert_eq!(
            invoke(&mut vm, e, vec![a, b]).unwrap(),
            Some(Value::I32(-1))
        );
        let e = external(
            &mut vm,
            "System.Math",
            "ImaginaryOperation",
            false,
            vec![],
            TypeSig::I4,
        );
        assert!(matches!(
            invoke(&mut vm, e, vec![]),
            Err(Trap::Error(Error::Unsupported(_)))
        ));
    }

    #[test]
    fn registered_host_method_overrides_native_implementation() {
        let mut vm = Runtime::new();
        vm.bind(
            MethodKey::new("System.Math", "Abs", &["System.Int32"], true),
            |_, _| Ok(Some(Value::I32(123))),
        );
        let e = external(
            &mut vm,
            "System.Math",
            "Abs",
            false,
            vec![TypeSig::I4],
            TypeSig::I4,
        );
        assert_eq!(
            invoke(&mut vm, e, vec![Value::I32(-7)]).unwrap(),
            Some(Value::I32(123))
        );
    }

    #[test]
    fn array_copy_handles_overlapping_ranges() {
        let mut vm = Runtime::new();
        let assembly = vm
            .load_assembly(include_bytes!(
                "../../tests/fixtures/ArrayCompletionFixture.dll"
            ))
            .unwrap();
        let array = Value::Object(
            vm.make_array(
                TypeHandle::builtin(8),
                vec![Value::I32(1), Value::I32(2), Value::I32(3), Value::I32(4)],
            )
            .unwrap(),
        );
        // Use the independently compiled framework signature. The previous
        // synthetic Object parameters were not Array.Copy's actual contract.
        let token = vm
            .assembly(assembly)
            .unwrap()
            .member_refs
            .iter()
            .find(|member| {
                member.name == "Copy"
                    && matches!(&member.signature,
                MemberRefSig::Method(signature) if !signature.has_this
                    && signature.params.len() == 5
                    && signature.params[1] == TypeSig::I4
                    && signature.params[3] == TypeSig::I4
                    && signature.params[4] == TypeSig::I4)
            })
            .unwrap()
            .token;
        let CallTarget::External(e) = vm.resolve_method(assembly, token, &[], &[]).unwrap() else {
            panic!("Array.Copy must be an external framework member");
        };
        invoke(
            &mut vm,
            e,
            vec![
                array.clone(),
                Value::I32(0),
                array.clone(),
                Value::I32(1),
                Value::I32(3),
            ],
        )
        .unwrap();
        assert_eq!(
            vm.array_elements(&array).unwrap(),
            [Value::I32(1), Value::I32(1), Value::I32(2), Value::I32(3)]
        );
    }

    #[test]
    fn list_enumerator_detects_mutation_and_remains_gc_visible() {
        let mut vm = Runtime::new();
        let mut ty = vm.builtin_type("System.Collections.Generic.List`1");
        ty.generic_args.push(TypeHandle::builtin(14));
        let list = Value::Object(vm.new_object(&ty).unwrap());
        let ctor = ExternalMethod {
            owner: ty.clone(),
            name: ".ctor".into(),
            signature: signature(true, vec![], TypeSig::Void),
            assembly: 0,
            method_args: vec![],
            method_token: None,
        };
        invoke(&mut vm, ctor, vec![list.clone()]).unwrap();
        let item = Value::Object(vm.string("retained").unwrap());
        let add = ExternalMethod {
            owner: ty.clone(),
            name: "Add".into(),
            signature: signature(true, vec![TypeSig::Var(0)], TypeSig::Void),
            assembly: 0,
            method_args: vec![],
            method_token: None,
        };
        invoke(&mut vm, add.clone(), vec![list.clone(), item.clone()]).unwrap();
        let e = ExternalMethod {
            owner: ty,
            name: "GetEnumerator".into(),
            signature: signature(true, vec![], TypeSig::Object),
            assembly: 0,
            method_args: vec![],
            method_token: None,
        };
        let enumerator = invoke(&mut vm, e, vec![list.clone()]).unwrap().unwrap();
        let root = vm.root(enumerator.as_object().unwrap()).unwrap();
        vm.collect_garbage().unwrap();
        assert_eq!(
            vm.string_value(&item).unwrap(),
            "retained".encode_utf16().collect::<Vec<_>>()
        );
        let step = external(
            &mut vm,
            "System.Collections.IEnumerator",
            "MoveNext",
            true,
            vec![],
            TypeSig::Bool,
        );
        assert_eq!(
            invoke(&mut vm, step.clone(), vec![enumerator.clone()]).unwrap(),
            Some(Value::I32(1))
        );
        invoke(&mut vm, add, vec![list, Value::Null]).unwrap();
        assert!(
            matches!(invoke(&mut vm, step, vec![enumerator]), Err(Trap::Error(Error::Managed { type_name, .. })) if type_name == "System.InvalidOperationException")
        );
        drop(root);
        assert_eq!(vm.collect_garbage().unwrap().live_objects, 0);
    }

    #[test]
    fn monitor_is_reentrant_and_roots_only_while_owned() {
        let mut vm = Runtime::new();
        let object = Value::Object(vm.new_object(&TypeHandle::builtin(28)).unwrap());
        let enter = external(
            &mut vm,
            "System.Threading.Monitor",
            "Enter",
            false,
            vec![TypeSig::Object],
            TypeSig::Void,
        );
        let exit = external(
            &mut vm,
            "System.Threading.Monitor",
            "Exit",
            false,
            vec![TypeSig::Object],
            TypeSig::Void,
        );
        invoke(&mut vm, enter.clone(), vec![object.clone()]).unwrap();
        invoke(&mut vm, enter, vec![object.clone()]).unwrap();
        vm.collect_garbage().unwrap();
        assert!(vm.heap.is_live(object.as_object().unwrap()));
        invoke(&mut vm, exit.clone(), vec![object.clone()]).unwrap();
        vm.collect_garbage().unwrap();
        assert!(vm.heap.is_live(object.as_object().unwrap()));
        invoke(&mut vm, exit.clone(), vec![object.clone()]).unwrap();
        assert!(
            matches!(invoke(&mut vm, exit, vec![object]), Err(Trap::Error(Error::Managed { type_name, .. })) if type_name == "System.Threading.SynchronizationLockException")
        );
        assert_eq!(vm.collect_garbage().unwrap().live_objects, 0);
    }

    #[test]
    fn derived_exception_payload_preserves_instance_fields_and_is_traced() {
        let mut vm = Runtime::new();
        let ty = vm.builtin_type("Fixtures.DerivedException");
        let ordinary = FieldHandle::new(0, 0x0400_0001, ty.clone());
        let object = vm
            .heap
            .allocate(ObjectData::Instance {
                ty: ty.clone(),
                fields: crate::value::FieldMap::from_iter([(ordinary.clone(), Value::I32(17))]),
            })
            .unwrap();
        let message = Value::Object(vm.string("marker").unwrap());
        let ctor = external(
            &mut vm,
            "System.Exception",
            ".ctor",
            true,
            vec![TypeSig::String],
            TypeSig::Void,
        );
        invoke(&mut vm, ctor, vec![Value::Object(object), message]).unwrap();
        vm.append_exception_trace(object, "Fixtures.Thrower::Throw".into())
            .unwrap();
        let root = vm.root(object).unwrap();
        vm.collect_garbage().unwrap();
        let (actual, message, inner, trace) = vm.exception_details(object).unwrap();
        assert_eq!(actual, ty);
        assert_eq!(message, "marker");
        assert_eq!(inner, None);
        assert_eq!(trace, ["Fixtures.Thrower::Throw"]);
        assert!(
            matches!(vm.heap.get(object).unwrap(), ObjectData::Instance { fields, .. } if fields.get(&ordinary) == Some(&Value::I32(17)))
        );
        drop(root);
        assert_eq!(vm.collect_garbage().unwrap().live_objects, 0);
    }

    #[test]
    fn reflection_is_defined_uses_real_custom_attribute_metadata() {
        let mut vm = Runtime::new();
        let assembly = vm
            .load_assembly(include_bytes!("../../tests/fixtures/EdgeCases.dll"))
            .unwrap();
        let source = vm.assembly(assembly).unwrap();
        let attribute = source
            .custom_attributes
            .iter()
            .find(|attribute| matches!(attribute.parent >> 24, 2 | 4 | 6))
            .expect("fixture should contain a type/method/field custom attribute")
            .clone();
        let attribute_name = source.custom_attribute_type_name(&attribute).unwrap();
        let token = match attribute.parent >> 24 {
            2 => RuntimeToken::Type(TypeHandle {
                assembly,
                token: attribute.parent,
                generic_args: vec![],
            }),
            6 => RuntimeToken::Method(MethodHandle {
                assembly,
                token: attribute.parent,
                type_args: vec![],
                method_args: vec![],
            }),
            4 => {
                let definition = source.field(attribute.parent).unwrap();
                RuntimeToken::Field(FieldHandle::new(
                    assembly,
                    attribute.parent,
                    TypeHandle {
                        assembly,
                        token: definition.owner,
                        generic_args: vec![],
                    },
                ))
            }
            _ => unreachable!(),
        };
        assert!(vm.reflection_is_defined(&token, &attribute_name).unwrap());
        assert!(!vm
            .reflection_is_defined(&token, "UnityClr.Tests.DefinitelyMissingAttribute")
            .unwrap());
    }

    #[test]
    fn reflection_field_get_set_supports_public_instance_fields() {
        let mut vm = Runtime::new();
        let assembly = vm
            .load_assembly(include_bytes!("../../tests/fixtures/Fixture.dll"))
            .unwrap();
        let ty = vm.find_type(assembly, "Fixtures.Base").unwrap();
        let field = vm
            .reflect_find_field(&ty, "X")
            .unwrap()
            .expect("public field X");
        let object = vm.new_object(&ty).unwrap();
        vm.reflection_set_field_value(&field, &Value::Object(object), Value::I32(11))
            .unwrap();
        assert_eq!(
            vm.reflection_get_field_value(&field, &Value::Object(object))
                .unwrap(),
            Value::I32(11)
        );
        assert_eq!(vm.reflect_find_field(&ty, "Missing").unwrap(), None);
        assert!(vm
            .reflect_fields(&ty)
            .unwrap()
            .iter()
            .any(|candidate| candidate == &field));
    }

    #[test]
    fn reflection_invoke_writes_ref_parameter_back_to_object_array() {
        let mut vm = Runtime::new();
        let assembly = vm
            .load_assembly(include_bytes!("../../tests/fixtures/Fixture.dll"))
            .unwrap();
        let method = vm
            .find_method(assembly, "Fixtures.Cases", "Increment", 1)
            .unwrap();
        let int_type = TypeHandle::builtin(8);
        let boxed = vm.box_for_type(Value::I32(10), &int_type).unwrap();
        let parameters = vm
            .heap
            .allocate(ObjectData::Array {
                element_type: TypeHandle::builtin(28),
                lengths: vec![1],
                lower_bounds: vec![0],
                elements: vec![boxed.clone()],
            })
            .unwrap();
        let result = vm
            .reflection_invoke(&method, &Value::Null, &[boxed], Some(parameters))
            .unwrap();
        assert_eq!(result, Value::Null);
        let updated = match vm.heap.get(parameters).unwrap() {
            ObjectData::Array { elements, .. } => elements.at(0),
            _ => panic!("expected parameter array"),
        };
        assert_eq!(
            vm.unbox_for_type(updated, &int_type).unwrap(),
            Value::I32(15)
        );
    }
}
