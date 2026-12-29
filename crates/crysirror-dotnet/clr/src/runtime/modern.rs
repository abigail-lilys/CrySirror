//! Runtime library contracts used by modern compiler-generated IL.
//!
//! These implementations retain typed, GC-visible values. They do not parse
//! C# source or make a language-version claim beyond the checked-in corpus.
use super::*;
mod nullable;
mod interpolation;
mod hash_code;
mod ascii;
mod search_values;
mod spans;
mod tuple_comparison;
mod string_builder;

const NULLABLE_HAS: u32 = 0xfb00_0001;
const NULLABLE_VALUE: u32 = 0xfb00_0002;
const INDEX_VALUE: u32 = 0xfb00_0011;
const RANGE_START: u32 = 0xfb00_0021;
const RANGE_END: u32 = 0xfb00_0022;
const TUPLE_FIRST: u32 = 0xfb00_0100;
const BUILDER_TEXT: u32 = 0xfb00_0301;
const BUILDER_CAPACITY: u32 = 0xfb00_0302;
const BUILDER_MAX_CAPACITY: u32 = 0xfb00_0303;
const BUILDER_CHUNKS: u32 = 0xfb00_0304;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "modern class-library method {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn range_error(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn tuple_arity(name: &str) -> Option<usize> {
    if name == "System.ValueTuple" {
        Some(0)
    } else {
        name.strip_prefix("System.ValueTuple`")
            .and_then(|n| n.parse().ok())
            .filter(|n| (1..=8).contains(n))
    }
}

impl Runtime {
    pub(crate) fn modern_virtual_target(
        &self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(external) = target else {
            return Ok(None);
        };
        if !external.owner.is_builtin() || !actual.is_builtin() || !external.signature.has_this {
            return Ok(None);
        }
        let declared = self.base_type_name(&external.owner)?;
        if declared == "System.Runtime.Serialization.ISerializable"
            && external.owner.generic_args.is_empty()
            && actual.generic_args.is_empty()
            && external.name == "GetObjectData"
            && self.base_type_name(actual)? == "System.Text.StringBuilder"
        {
            let mut forwarded = external.clone(); std::sync::Arc::make_mut(&mut forwarded).owner = actual.clone();
            return Ok(Some(CallTarget::External(forwarded)));
        }
        // Keep the original closed interface descriptor until its exact tuple
        // signature has been checked; rewriting Var(0) onto a tuple owner would
        // incorrectly substitute Item1's type for the complete tuple type.
        if tuple_arity(&self.base_type_name(actual)?).is_some()
            && matches!(declared.as_str(), "System.IEquatable`1" | "System.IComparable"
                | "System.IComparable`1" | "System.Collections.IStructuralComparable"
                | "System.Collections.IStructuralEquatable" | "System.IValueTupleInternal"
                | "System.Runtime.CompilerServices.ITuple")
        {
            return Ok(Some(target.clone()));
        }
        if !matches!(
            declared.as_str(),
            "System.Object" | "System.ValueType" | "System.IEquatable`1"
        ) {
            return Ok(None);
        }
        if !matches!(
            external.name.as_str(),
            "ToString" | "GetHashCode" | "Equals"
        ) {
            return Ok(None);
        }
        let name = self.base_type_name(actual)?;
        let applies = matches!(
            name.as_str(),
            "System.Nullable`1"
                | "System.HashCode"
                | "System.Index"
                | "System.Range"
                | "System.Span`1"
                | "System.ReadOnlySpan`1"
        ) || tuple_arity(&name).is_some()
            || external.name == "ToString"
                && matches!(
                    name.as_str(),
                    "System.Text.StringBuilder"
                        | "System.Runtime.CompilerServices.DefaultInterpolatedStringHandler"
                );
        if !applies {
            return Ok(None);
        }
        let mut forwarded = external.clone();
        std::sync::Arc::make_mut(&mut forwarded).owner = actual.clone();
        Ok(Some(CallTarget::External(forwarded)))
    }

    pub(crate) fn modern_virtual_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if let Some(result) = self.tuple_comparison_call(e, args) {
            return Some(result);
        }
        if !e.signature.has_this || args.is_empty() || !e.owner.is_builtin() {
            return None;
        }
        let declared = match self.base_type_name(&e.owner) {
            Ok(name) => name,
            Err(error) => return Some(Err(error.into())),
        };
        if declared == "System.Runtime.Serialization.ISerializable"
            && e.owner.generic_args.is_empty()
            && e.name == "GetObjectData"
        {
            let actual = match self.value_type(&args[0]) { Ok(actual) => actual, Err(error) => return Some(Err(error.into())) };
            if actual.generic_args.is_empty()
                && self.base_type_name(&actual).ok().as_deref() == Some("System.Text.StringBuilder")
            {
                let mut forwarded = e.clone(); forwarded.owner = actual;
                return Some(self.modern_call(&forwarded, args));
            }
        }
        if let Some(result) = self.comparers_call(e, args) {
            return Some(result);
        }
        if !matches!(
            declared.as_str(),
            "System.Object" | "System.ValueType" | "System.IEquatable`1"
        ) {
            return None;
        }
        if !matches!(e.name.as_str(), "ToString" | "GetHashCode" | "Equals") {
            return None;
        }
        let value = match self.deref(&args[0]) {
            Ok(value) => value,
            Err(error) => return Some(Err(error.into())),
        };
        if matches!(value, Value::Null) {
            return None;
        }
        let actual = match self.value_type(&value) {
            Ok(actual) => actual,
            Err(error) => return Some(Err(error.into())),
        };
        if !actual.is_builtin() {
            return None;
        }
        let name = match self.base_type_name(&actual) {
            Ok(name) => name,
            Err(error) => return Some(Err(error.into())),
        };
        let applies = matches!(
            name.as_str(),
            "System.Nullable`1"
                | "System.HashCode"
                | "System.Index"
                | "System.Range"
                | "System.Span`1"
                | "System.ReadOnlySpan`1"
        ) || tuple_arity(&name).is_some()
            || e.name == "ToString"
                && matches!(
                    name.as_str(),
                    "System.Text.StringBuilder"
                        | "System.Runtime.CompilerServices.DefaultInterpolatedStringHandler"
                );
        if !applies {
            return None;
        }
        let mut forwarded = e.clone();
        forwarded.owner = actual;
        Some(self.modern_call(&forwarded, args))
    }

    pub(crate) fn modern_handles(name: &str, method: &str) -> bool {
        name == "System.Text.Ascii" || search_values::handles(name, method)
            || string_builder::handles(name)
            || name == "System.Nullable`1"
            || tuple_arity(name).is_some()
            || matches!(
                name,
                "System.Span`1"
                    | "System.ReadOnlySpan`1"
                    | "System.Runtime.CompilerServices.DefaultInterpolatedStringHandler"
            )
            || name == "System.MemoryExtensions" && matches!(method, "AsSpan" | "CopyTo")
            || matches!(
                name,
                "System.HashCode"
                    | "System.Index"
                    | "System.Range"
                    | "System.Collections.Generic.EqualityComparer`1"
                    | "System.Text.StringBuilder"
            )
            || name == "System.Runtime.CompilerServices.RuntimeHelpers"
                && matches!(
                    method,
                    "GetSubArray" | "CreateSpan" | "EnsureSufficientExecutionStack"
                )
            || name == "System.String" && method == "Format"
    }

    pub(crate) fn modern_value_type(&self, ty: &TypeHandle) -> Result<bool> {
        if !ty.is_builtin() {
            return Ok(false);
        }
        let name = self.base_type_name(ty)?;
        Ok(string_builder::value_type(&name) || matches!(
            name.as_str(),
            "System.Nullable`1" | "System.Span`1" | "System.ReadOnlySpan`1"
        ) && ty.generic_args.len() == 1
            || tuple_arity(&name).is_some_and(|n| n == ty.generic_args.len())
            || matches!(
                name.as_str(),
                "System.HashCode"
                    | "System.Index"
                    | "System.Range"
                    | "System.Runtime.CompilerServices.DefaultInterpolatedStringHandler"
            ) && ty.generic_args.is_empty())
    }

    pub(crate) fn nullable_inner(&self, ty: &TypeHandle) -> Result<Option<TypeHandle>> {
        if ty.is_builtin() && self.base_type_name(ty)? == "System.Nullable`1" {
            return ty
                .generic_args
                .first()
                .cloned()
                .filter(|_| ty.generic_args.len() == 1)
                .map(Some)
                .ok_or_else(|| Error::TypeLoad("Nullable requires one type argument".into()));
        }
        Ok(None)
    }

    pub(crate) fn nullable_parts(&self, value: &Value) -> Result<(bool, Value)> {
        let record = self.modern_record(value)?;
        if self.nullable_inner(&record.ty)?.is_none() {
            return Err(invalid("value is not a Nullable<T>"));
        }
        let has = record
            .fields
            .get(&field(&record.ty, NULLABLE_HAS))
            .ok_or_else(|| invalid("Nullable has no HasValue storage"))?
            .as_i32()?
            != 0;
        let value = record
            .fields
            .get(&field(&record.ty, NULLABLE_VALUE))
            .ok_or_else(|| invalid("Nullable has no value storage"))?
            .clone();
        Ok((has, value))
    }

    pub(crate) fn nullable_value(
        &mut self,
        ty: &TypeHandle,
        value: Option<Value>,
    ) -> Result<Value> {
        let inner = self
            .nullable_inner(ty)?
            .ok_or_else(|| invalid("expected Nullable<T>"))?;
        if !self.is_value_type(&inner)? || self.nullable_inner(&inner)?.is_some() {
            return Err(Error::TypeLoad(
                "Nullable argument must be a non-nullable value type".into(),
            ));
        }
        let has = value.is_some();
        let value = match value {
            Some(value) => value,
            None => self.default_value(&inner)?,
        };
        Ok(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(ty, NULLABLE_HAS), Value::I32(i32::from(has))),
                (field(ty, NULLABLE_VALUE), value),
            ]),
        })))
    }

    pub(crate) fn modern_default_value(&mut self, ty: &TypeHandle) -> Result<Option<Value>> {
        if !ty.is_builtin() {
            return Ok(None);
        }
        let name = self.base_type_name(ty)?;
        if matches!(name.as_str(), "System.Span`1" | "System.ReadOnlySpan`1") {
            return Ok(Some(self.span_default_value(ty)));
        }
        if name == "System.Runtime.CompilerServices.DefaultInterpolatedStringHandler" {
            return Ok(Some(self.interpolation_default_value(ty)));
        }
        if string_builder::value_type(&name) { return Ok(Some(string_builder::default_value(ty))); }
        if name == "System.Nullable`1" {
            return self.nullable_value(ty, None).map(Some);
        }
        let fields = if let Some(arity) = tuple_arity(&name) {
            if arity != ty.generic_args.len() {
                return Err(Error::TypeLoad("ValueTuple arity mismatch".into()));
            }
            let mut fields = HashMap::default();
            for (n, arg) in ty.generic_args.iter().enumerate() {
                fields.insert(field(ty, TUPLE_FIRST + n as u32), self.default_value(arg)?);
            }
            fields
        } else if name == "System.HashCode" {
            HashMap::default()
        } else if name == "System.Index" {
            HashMap::from_iter([(field(ty, INDEX_VALUE), Value::I32(0))])
        } else if name == "System.Range" {
            let index = self.builtin_type("System.Index");
            let zero = self.index_value(&index, 0, false);
            HashMap::from_iter([
                (field(ty, RANGE_START), zero.clone()),
                (field(ty, RANGE_END), zero),
            ])
        } else {
            return Ok(None);
        };
        Ok(Some(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: fields.into(),
        }))))
    }

    pub(crate) fn modern_field(
        &mut self,
        owner: &TypeHandle,
        name: &str,
    ) -> Result<Option<(FieldHandle, TypeHandle)>> {
        if !owner.is_builtin() {
            return Ok(None);
        }
        let Some(arity) = tuple_arity(&self.base_type_name(owner)?) else {
            return Ok(None);
        };
        if arity != owner.generic_args.len() {
            return Err(Error::TypeLoad("ValueTuple arity mismatch".into()));
        }
        let index = if name == "Rest" && arity == 8 {
            Some(7)
        } else {
            name.strip_prefix("Item")
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| *n >= 1 && *n <= arity.min(7))
                .map(|n| n - 1)
        };
        Ok(index.map(|index| {
            (
                field(owner, TUPLE_FIRST + index as u32),
                owner.generic_args[index].clone(),
            )
        }))
    }

    fn modern_record(&self, value: &Value) -> Result<StructValue> {
        match self.deref(value)? {
            Value::Struct(record) => Ok(*record),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => Ok((**record).clone()),
                _ => Err(invalid("expected boxed value type")),
            },
            _ => Err(invalid("expected value-type receiver")),
        }
    }

    fn write_modern_value(&mut self, receiver: &Value, value: Value) -> Result<()> {
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value: target, .. } => {
                    *target = value;
                    Ok(())
                }
                _ => Err(invalid("expected boxed value-type constructor receiver")),
            },
            _ => Err(invalid(
                "value-type constructor requires an addressable receiver",
            )),
        }
    }

    pub(crate) fn modern_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        let name = self.base_type_name(&e.owner)?;
        if string_builder::handles(&name) && name != "System.Text.StringBuilder" {
            return string_builder::call(self, e, args);
        }
        if search_values::handles(&name, &e.name) {
            return search_values::call(self, e, args);
        }
        match name.as_str() {
            "System.Nullable`1" => self.nullable_call(e, args),
            "System.Text.Ascii" => ascii::call(self, e, args),
            "System.HashCode" => hash_code::call(self, e, args),
            "System.Index" => self.index_call(e, args),
            "System.Range" => self.range_call(e, args),
            "System.Collections.Generic.EqualityComparer`1" => self.equality_comparer_call(e, args),
            "System.Text.StringBuilder" => self.string_builder_call(e, args),
            "System.Span`1" | "System.ReadOnlySpan`1" | "System.MemoryExtensions" => {
                self.span_call(e, args)
            }
            "System.Runtime.CompilerServices.DefaultInterpolatedStringHandler" => {
                self.interpolation_call(e, args)
            }
            "System.String" if e.name == "Format" => self.composite_format_call(e, args),
            "System.Runtime.CompilerServices.RuntimeHelpers" if e.name == "GetSubArray" => {
                self.subarray_call(e, args)
            }
            "System.Runtime.CompilerServices.RuntimeHelpers" if e.name == "CreateSpan" => {
                self.span_call(e, args)
            }
            "System.Runtime.CompilerServices.RuntimeHelpers"
                if e.name == "EnsureSufficientExecutionStack" && args.is_empty() =>
            {
                if self.frames.len() >= self.config.max_frames {
                    return Err(managed(
                        "System.InsufficientExecutionStackException",
                        "managed frame limit reached",
                    )
                    .into());
                }
                Ok(None)
            }
            _ if tuple_arity(&name).is_some() => self.tuple_call(e, args),
            _ => Err(unsupported(e)),
        }
    }

    fn nullable_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if !e.signature.has_this || args.is_empty() {
            return Err(unsupported(e));
        }
        if e.name == ".ctor" && args.len() == 2 {
            let value = self.nullable_value(&e.owner, Some(args[1].clone()))?;
            self.write_modern_value(&args[0], value)?;
            return Ok(None);
        }
        let (has, value) = self.nullable_parts(&args[0])?;
        match (e.name.as_str(), args.len()) {
            ("get_HasValue", 1) => Ok(Some(Value::I32(i32::from(has)))),
            ("get_Value", 1) => {
                if has {
                    Ok(Some(value))
                } else {
                    Err(managed(
                        "System.InvalidOperationException",
                        "Nullable object must have a value.",
                    )
                    .into())
                }
            }
            ("GetValueOrDefault", 1) => Ok(Some(value)),
            ("GetValueOrDefault", 2) => Ok(Some(if has { value } else { args[1].clone() })),
            ("ToString", 1) => {
                let inner = self.nullable_inner(&e.owner)?.unwrap();
                let text = if has {
                    self.modern_text(&value, &inner)?
                } else {
                    vec![]
                };
                Ok(Some(Value::Object(self.string_utf16(text)?)))
            }
            ("GetHashCode", 1) => {
                let inner = self.nullable_inner(&e.owner)?.unwrap();
                Ok(Some(Value::I32(if has {
                    self.modern_hash(&value, &inner)?
                } else {
                    0
                })))
            }
            ("Equals", 2) => {
                let other = self.deref(&args[1])?;
                let inner = self.nullable_inner(&e.owner)?.unwrap();
                let equal = if !has {
                    matches!(other, Value::Null)
                } else if let Value::Object(object) = other {
                    match self.heap.get(object)?.clone() {
                        ObjectData::Boxed { ty, value: other } if ty == inner => {
                            self.modern_equal(&inner, &value, &other)?
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                Ok(Some(Value::I32(i32::from(equal))))
            }
            _ => Err(unsupported(e)),
        }
    }

    fn tuple_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if let Some(result) = self.tuple_comparison_call(e, args) {
            return result;
        }
        let name = self.base_type_name(&e.owner)?;
        let arity = tuple_arity(&name).ok_or_else(|| invalid("invalid tuple type"))?;
        if name == "System.ValueTuple" && e.name == "Create" {
            if args.len() > 8 || args.len() != e.method_args.len()
                || !e.owner.generic_args.is_empty() || e.signature.has_this
                || e.signature.explicit_this || e.signature.calling_convention != 0
                || e.signature.sentinel.is_some() || e.signature.params.len() != args.len()
                || e.signature.generic_arity as usize != args.len()
            {
                return Err(unsupported(e));
            }
            let mut ty = if args.is_empty() {
                e.owner.clone()
            } else {
                self.builtin_type(&format!("System.ValueTuple`{}", args.len()))
            };
            ty.generic_args = (e.method_args.clone()).into();
            let mut values = args.to_vec();
            if args.len() == 8 {
                let mut rest = self.builtin_type("System.ValueTuple`1");
                rest.generic_args = (vec![e.method_args[7].clone()]).into();
                ty.generic_args[7] = rest.clone();
                values[7] = self.tuple_value(&rest, &args[7..])?;
            }
            if !e.signature.params.iter().zip(&e.method_args)
                .chain(std::iter::once((&e.signature.return_type, &ty)))
                .all(|(sig, expected)| self.linq_signature_type_kind(e, sig, 0)
                    && self.resolve_sig(e.assembly, sig, &[], &e.method_args).ok().as_ref() == Some(expected))
            { return Err(unsupported(e)); }
            return Ok(Some(self.tuple_value(&ty, &values)?));
        }
        if arity != e.owner.generic_args.len() {
            return Err(invalid("tuple type arity mismatch").into());
        }
        match (e.name.as_str(), args.len()) {
            (".ctor", n) if n == arity + 1 => {
                if !self.comparer_signature(e, args, true, &e.owner.generic_args, &TypeHandle::builtin(1)) {
                    return Err(unsupported(e));
                }
                if arity == 8 {
                    let valid_rest = self
                        .modern_record(&args[8])
                        .ok()
                        .filter(|rest| rest.ty.is_builtin())
                        .is_some_and(|rest| {
                            self.base_type_name(&rest.ty)
                                .ok()
                                .and_then(|name| tuple_arity(&name))
                                .is_some()
                        });
                    if !valid_rest {
                        return Err(managed(
                            "System.ArgumentException",
                            "The last element of an eight element ValueTuple must be a ValueTuple.",
                        )
                        .into());
                    }
                }
                let value = self.tuple_value(&e.owner, &args[1..])?;
                self.write_modern_value(&args[0], value)?;
                Ok(None)
            }
            ("Equals", 2) => {
                let left = self.modern_record(&args[0])?;
                let right = match self.deref(&args[1])? {
                    Value::Object(object) => match self.heap.get(object)? {
                        ObjectData::Boxed { ty, value } if ty == &e.owner => value.clone(),
                        _ => return Ok(Some(Value::I32(0))),
                    },
                    value => value,
                };
                let Value::Struct(right) = right else {
                    return Ok(Some(Value::I32(0)));
                };
                if right.ty != left.ty {
                    return Ok(Some(Value::I32(0)));
                }
                for n in 0..arity {
                    let key = field(&e.owner, TUPLE_FIRST + n as u32);
                    let left = left
                        .fields
                        .get(&key)
                        .ok_or_else(|| invalid("missing tuple field"))?;
                    let right = right
                        .fields
                        .get(&key)
                        .ok_or_else(|| invalid("missing tuple field"))?;
                    if !self.modern_equal(&e.owner.generic_args[n], left, right)? {
                        return Ok(Some(Value::I32(0)));
                    }
                }
                Ok(Some(Value::I32(1)))
            }
            ("ToString", 1) => {
                if !self.comparer_signature(e, args, true, &[], &TypeHandle::builtin(14)) {
                    return Err(unsupported(e));
                }
                let mut text = vec![b'(' as u16];
                self.tuple_text(&args[0], &mut text)?;
                text.push(b')' as u16);
                Ok(Some(Value::Object(self.string_utf16(text)?)))
            }
            ("GetHashCode", 1) => Ok(Some(Value::I32(self.modern_hash(&args[0], &e.owner)?))),
            _ => Err(unsupported(e)),
        }
    }

    pub(crate) fn tuple_value(&self, ty: &TypeHandle, values: &[Value]) -> Result<Value> {
        if ty.generic_args.len() != values.len() {
            return Err(invalid("tuple value arity mismatch"));
        }
        Ok(Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: values
                .iter()
                .enumerate()
                .map(|(n, v)| (field(ty, TUPLE_FIRST + n as u32), v.clone()))
                .collect(),
        })))
    }

    pub(crate) fn tuple_values(&self, value: &Value) -> Result<Vec<Value>> {
        let record = self.modern_record(&self.deref(value)?)?;
        let arity = tuple_arity(&self.base_type_name(&record.ty)?)
            .ok_or_else(|| invalid("expected tuple"))?;
        if arity != record.ty.generic_args.len() {
            return Err(invalid("tuple generic arity mismatch"));
        }
        (0..arity)
            .map(|index| {
                record
                    .fields
                    .get(&field(&record.ty, TUPLE_FIRST + index as u32))
                    .cloned()
                    .ok_or_else(|| invalid("tuple field is missing"))
            })
            .collect()
    }

    fn tuple_text(&mut self, value: &Value, text: &mut Vec<u16>) -> VmResult<()> {
        let record = self.modern_record(value)?;
        let arity = tuple_arity(&self.base_type_name(&record.ty)?)
            .ok_or_else(|| invalid("expected tuple"))?;
        for n in 0..arity {
            if n != 0 {
                text.extend(", ".encode_utf16());
            }
            let value = record
                .fields
                .get(&field(&record.ty, TUPLE_FIRST + n as u32))
                .ok_or_else(|| invalid("missing tuple field"))?;
            if n == 7 {
                self.tuple_text(value, text)?;
            } else {
                text.extend(self.modern_text(value, &record.ty.generic_args[n])?);
            }
        }
        Ok(())
    }

    fn index_value(&self, ty: &TypeHandle, value: i32, from_end: bool) -> Value {
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(
                field(ty, INDEX_VALUE),
                Value::I32(if from_end { !value } else { value }),
            )]),
        }))
    }

    pub(crate) fn index_encoded(&self, value: &Value) -> Result<i32> {
        let record = self.modern_record(value)?;
        if self.base_type_name(&record.ty)? != "System.Index" || !record.ty.is_builtin() {
            return Err(invalid("expected System.Index"));
        }
        record
            .fields
            .get(&field(&record.ty, INDEX_VALUE))
            .ok_or_else(|| invalid("missing Index value"))?
            .as_i32()
    }

    fn index_offset(&self, index: &Value, length: i32) -> Result<i32> {
        let encoded = self.index_encoded(index)?;
        Ok(if encoded < 0 {
            length.wrapping_add(encoded).wrapping_add(1)
        } else {
            encoded
        })
    }

    fn index_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        match (e.name.as_str(), args.len()) {
            (".ctor", 2 | 3) => {
                let n = args[1].as_i32()?;
                if n < 0 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "value"));
                }
                let value = self.index_value(
                    &e.owner,
                    n,
                    args.get(2).map(Value::as_i32).transpose()?.unwrap_or(0) != 0,
                );
                self.write_modern_value(&args[0], value)?;
                Ok(None)
            }
            ("op_Implicit" | "FromStart" | "FromEnd", 1) => {
                let n = args[0].as_i32()?;
                if n < 0 {
                    return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "value"));
                }
                Ok(Some(self.index_value(&e.owner, n, e.name == "FromEnd")))
            }
            ("get_Start", 0) => Ok(Some(self.index_value(&e.owner, 0, false))),
            ("get_End", 0) => Ok(Some(self.index_value(&e.owner, 0, true))),
            ("get_Value", 1) => {
                let n = self.index_encoded(&args[0])?;
                Ok(Some(Value::I32(if n < 0 { !n } else { n })))
            }
            ("get_IsFromEnd", 1) => Ok(Some(Value::I32(i32::from(
                self.index_encoded(&args[0])? < 0,
            )))),
            ("GetOffset", 2) => Ok(Some(Value::I32(
                self.index_offset(&args[0], args[1].as_i32()?)?,
            ))),
            ("Equals", 2) => {
                let equal =
                    self.index_encoded(&args[1]).ok() == Some(self.index_encoded(&args[0])?);
                Ok(Some(Value::I32(i32::from(equal))))
            }
            ("GetHashCode", 1) => Ok(Some(Value::I32(self.index_encoded(&args[0])?))),
            ("ToString", 1) => {
                let n = self.index_encoded(&args[0])?;
                Ok(Some(Value::Object(self.string(&if n < 0 {
                    format!("^{}", !n)
                } else {
                    n.to_string()
                })?)))
            }
            _ => Err(unsupported(e)),
        }
    }

    fn range_value(&self, ty: &TypeHandle, start: Value, end: Value) -> Value {
        Value::Struct(Box::new(StructValue {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([(field(ty, RANGE_START), start), (field(ty, RANGE_END), end)]),
        }))
    }

    pub(crate) fn range_encoded(&self, range: &Value) -> Result<(i32, i32)> {
        let record = self.modern_record(range)?;
        if !record.ty.is_builtin() || self.base_type_name(&record.ty)? != "System.Range" {
            return Err(invalid("expected System.Range"));
        }
        let start = record
            .fields
            .get(&field(&record.ty, RANGE_START))
            .ok_or_else(|| invalid("missing range start"))?;
        let end = record
            .fields
            .get(&field(&record.ty, RANGE_END))
            .ok_or_else(|| invalid("missing range end"))?;
        Ok((self.index_encoded(start)?, self.index_encoded(end)?))
    }

    fn range_offsets(&mut self, range: &Value, length: i32) -> VmResult<(i32, i32)> {
        let record = self.modern_record(range)?;
        let start = record
            .fields
            .get(&field(&record.ty, RANGE_START))
            .ok_or_else(|| invalid("missing range start"))?;
        let end = record
            .fields
            .get(&field(&record.ty, RANGE_END))
            .ok_or_else(|| invalid("missing range end"))?;
        let start = self.index_offset(start, length)?;
        let end = self.index_offset(end, length)?;
        if end as u32 > length as u32 || start as u32 > end as u32 {
            return Err(self.completion_parameter_error("System.ArgumentOutOfRangeException", "length"));
        }
        Ok((start, end.wrapping_sub(start)))
    }

    fn range_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        let index = self.builtin_type("System.Index");
        match (e.name.as_str(), args.len()) {
            (".ctor", 3) => {
                let value = self.range_value(&e.owner, args[1].clone(), args[2].clone());
                self.write_modern_value(&args[0], value)?;
                Ok(None)
            }
            ("StartAt", 1) => Ok(Some(self.range_value(
                &e.owner,
                args[0].clone(),
                self.index_value(&index, 0, true),
            ))),
            ("EndAt", 1) => Ok(Some(self.range_value(
                &e.owner,
                self.index_value(&index, 0, false),
                args[0].clone(),
            ))),
            ("get_All", 0) => Ok(Some(self.range_value(
                &e.owner,
                self.index_value(&index, 0, false),
                self.index_value(&index, 0, true),
            ))),
            ("get_Start" | "get_End", 1) => {
                let record = self.modern_record(&args[0])?;
                Ok(Some(
                    record
                        .fields
                        .get(&field(
                            &record.ty,
                            if e.name == "get_Start" {
                                RANGE_START
                            } else {
                                RANGE_END
                            },
                        ))
                        .ok_or_else(|| invalid("missing Range field"))?
                        .clone(),
                ))
            }
            ("GetOffsetAndLength", 2) => {
                let (offset, length) = self.range_offsets(&args[0], args[1].as_i32()?)?;
                let mut pair = self.builtin_type("System.ValueTuple`2");
                pair.generic_args = (vec![TypeHandle::builtin(8), TypeHandle::builtin(8)]).into();
                Ok(Some(self.tuple_value(
                    &pair,
                    &[Value::I32(offset), Value::I32(length)],
                )?))
            }
            ("Equals", 2) => Ok(Some(Value::I32(i32::from(
                self.intrinsic_equal(&args[0], &args[1])?,
            )))),
            ("GetHashCode", 1) => Ok(Some(Value::I32(self.modern_hash(&args[0], &e.owner)?))),
            ("ToString", 1) => {
                let record = self.modern_record(&args[0])?;
                let mut text = vec![];
                for (n, token) in [RANGE_START, RANGE_END].into_iter().enumerate() {
                    if n != 0 {
                        text.extend("..".encode_utf16());
                    }
                    let index = record
                        .fields
                        .get(&field(&record.ty, token))
                        .ok_or_else(|| invalid("missing range field"))?;
                    let encoded = self.index_encoded(index)?;
                    text.extend(
                        if encoded < 0 {
                            format!("^{}", !encoded)
                        } else {
                            encoded.to_string()
                        }
                        .encode_utf16(),
                    );
                }
                Ok(Some(Value::Object(self.string_utf16(text)?)))
            }
            _ => Err(unsupported(e)),
        }
    }

    fn subarray_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        if args.len() != 2 || e.method_args.len() != 1 {
            return Err(unsupported(e));
        }
        if matches!(args[0], Value::Null) {
            return Err(managed("System.ArgumentNullException", "array").into());
        }
        let (element_type, elements) = match self.heap.get(args[0].as_object()?)?.clone() {
            ObjectData::Array {
                element_type,
                lengths,
                lower_bounds,
                elements,
            } if lengths.len() == 1 && lower_bounds == [0] => (element_type, elements),
            _ => {
                return Err(
                    managed("System.ArgumentException", "GetSubArray requires a vector").into(),
                )
            }
        };
        let length =
            i32::try_from(elements.len()).map_err(|_| range_error("array exceeds Int32 length"))?;
        let (offset, count) = self.range_offsets(&args[1], length)?;
        let elements = elements.slice_vec(offset as usize..(offset + count) as usize)?;
        Ok(Some(Value::Object(self.heap.allocate(
            ObjectData::Array {
                element_type,
                lengths: vec![count as usize],
                lower_bounds: vec![0],
                elements: elements.into(),
            },
        )?)))
    }

    fn equality_comparer_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        self.comparers_call(e, args).ok_or_else(|| unsupported(e))?
    }

    fn modern_equal(&mut self, ty: &TypeHandle, left: &Value, right: &Value) -> VmResult<bool> {
        self.linq_equal(ty, left, right, &Value::Null)
    }

    pub(crate) fn modern_hash(&mut self, value: &Value, ty: &TypeHandle) -> VmResult<i32> {
        let value = self.deref(value)?;
        if let Some(hash) = reference_tuple::hash(self, &value)? { return Ok(hash); }
        if let Some(hash) = uri::intrinsic_hash(self, &value)? { return Ok(hash); }
        if ty.is_builtin() && tuple_arity(&self.base_type_name(ty)?).is_some() {
            return self.tuple_hash_guarded(&value, ty, &Value::Null, false);
        }
        if let Some(hash) = self.value_task_hash(&value)? {
            return Ok(hash);
        }
        if let Some(hash) = self.core_identity_hash(&value)? {
            return Ok(hash);
        }
        if let Some((s,n)) = standard_format::parts(self,&value)? {
            return Ok(i32::from(s^n));
        }
        if let Some(hash) = self.numeric_types_hash(&value)? {
            return Ok(hash);
        }
        if let Some(hash) = self.big_integer_hash(&value)? {
            return Ok(hash);
        }
        if let Some(hash) = self.decimal_hash(&value)? {
            return Ok(hash);
        }
        if let Some(hash) = guid::hash(self, &value)? {
            return Ok(hash);
        }
        if let Some(hash) = self.time_hash(&value)? {
            return Ok(hash);
        }
        if matches!(value, Value::Null) {
            return Ok(0);
        }
        if let Some(inner) = self.nullable_inner(ty)? {
            let (has, value) = self.nullable_parts(&value)?;
            return if has {
                self.modern_hash(&value, &inner)
            } else {
                Ok(0)
            };
        }
        if let Some(hash) = self.comparer_virtual_hash(&value, ty)? {
            return Ok(hash);
        }
        if let Some(storage) = self.enum_storage_type(ty)? {
            return Ok(numeric::scalar_hash(storage.token, &value)?);
        }
        Ok(match value {
            Value::I32(n) => {
                if ty.is_builtin() && matches!(ty.token, 2..=9) {
                    numeric::scalar_hash(ty.token, &Value::I32(n))?
                } else {
                    n
                }
            }
            Value::I64(n) => numeric::scalar_hash(10, &Value::I64(n))?,
            Value::NativeInt(n) => numeric::scalar_hash(24, &Value::NativeInt(n))?,
            Value::F32(n) => {
                if n == 0.0 {
                    0
                } else if n.is_nan() {
                    0x7f80_0000
                } else {
                    n.to_bits() as i32
                }
            }
            Value::F64(n) => {
                let bits = if n == 0.0 {
                    0
                } else if n.is_nan() {
                    0x7ff0_0000_0000_0000
                } else {
                    n.to_bits()
                };
                bits as i32 ^ (bits >> 32) as i32
            }
            Value::Struct(record) => {
                if record.ty.is_builtin() && self.base_type_name(&record.ty)? == "System.Range" {
                    let (start, end) = self.range_encoded(&Value::Struct(record))?;
                    return Ok(hash_code::combine(&[start, end]));
                }
                let mut fields: Vec<_> = record
                    .fields
                    .into_iter()
                    .filter(|(field, _)| !crate::heap::is_native_padding_field(field))
                    .collect();
                fields.sort_by_key(|(field, _)| field.token);
                let mut hash = 0i32;
                for (_, value) in fields {
                    let value_ty = self.value_type(&value).unwrap_or(TypeHandle::builtin(28));
                    hash = hash
                        .wrapping_mul(31)
                        .wrapping_add(self.modern_hash(&value, &value_ty)?);
                }
                hash
            }
            Value::Object(object) => match self.heap.get(object)?.clone() {
                ObjectData::String(text) => {
                    if self.game_host && let Some(hash) = builtins::installed_string_hash(self, &text)? {
                        return Ok(hash);
                    }
                    text.into_iter().fold(5381i32, |hash, unit| hash.wrapping_mul(33) ^ (unit as i32))
                }
                ObjectData::Boxed { ty, value } => self.modern_hash(&value, &ty)?,
                ObjectData::Reflection {
                    target: RuntimeToken::Type(reflected),
                    ..
                } => {
                    let text = self.type_name(&reflected)?;
                    text.bytes()
                        .fold(5381i32, |h, b| h.wrapping_mul(33) ^ (b as i32))
                }
                data => {
                    let actual = self.object_type_data(&data);
                    if !actual.is_builtin() && &actual != ty {
                        return self.modern_hash(&Value::Object(object), &actual);
                    }
                    (object.slot.wrapping_mul(0x9e37_79b9) ^ object.generation) as i32
                }
            },
            Value::Token(token) => {
                use std::hash::{DefaultHasher, Hash, Hasher};
                let mut hasher = DefaultHasher::new();
                match token {
                    // As `RuntimeTypeHandle.GetHashCode`.
                    RuntimeToken::Type(ty) => Some(ty.as_ref()).hash(&mut hasher),
                    token => token.hash(&mut hasher),
                }
                hasher.finish() as i32
            }
            _ => return Err(invalid("value has no supported hash implementation").into()),
        })
    }

    fn modern_text(&mut self, value: &Value, ty: &TypeHandle) -> VmResult<Vec<u16>> {
        let value = self.deref(value)?;
        if ty.is_builtin() {
            match ty.token {
                2 => {
                    return Ok(if value.as_i32()? == 0 {
                        "False"
                    } else {
                        "True"
                    }
                    .encode_utf16()
                    .collect())
                }
                3 => return Ok(vec![value.as_i32()? as u16]),
                9 => {
                    return Ok((value.as_i32()? as u32)
                        .to_string()
                        .encode_utf16()
                        .collect())
                }
                11 => {
                    return Ok((value.as_i64()? as u64)
                        .to_string()
                        .encode_utf16()
                        .collect())
                }
                25 => {
                    return Ok((value.as_native_int()? as usize)
                        .to_string()
                        .encode_utf16()
                        .collect())
                }
                _ => {}
            }
        } else if self.is_value_type(ty)? {
            if let Ok(method) = self.find_method_by_signature(ty, "ToString", &[]) {
                let receiver = Value::ByRef(ManagedByRef::Boxed(self.heap.allocate(
                    ObjectData::Boxed {
                        ty: ty.clone(),
                        value,
                    },
                )?));
                let result = self
                    .invoke_managed(method, vec![receiver])?
                    .ok_or_else(|| invalid("ToString returned void"))?;
                return if matches!(result, Value::Null) {
                    Ok(vec![])
                } else {
                    Ok(self.string_value(&result)?)
                };
            }
        }
        self.intrinsic_text(&value, true)
    }

    pub(in crate::runtime) fn string_builder_text(&self, object: ObjectRef) -> Result<Vec<u16>> {
        string_builder::text(self, object)
    }
    // Native marshaling can inspect length/encoding cost before reserving and
    // copying text. Keep this borrow local; it must not cross managed execution.
    pub(in crate::runtime) fn string_builder_text_units(&self, object: ObjectRef) -> Result<&[u16]> {
        let ObjectData::Instance { ty, fields } = self.heap.get(object)? else {
            return Err(invalid("invalid StringBuilder receiver"));
        };
        let value = fields.get(&field(ty, BUILDER_TEXT))
            .ok_or_else(|| invalid("uninitialized StringBuilder"))?;
        let ObjectData::String(text) = self.heap.get(value.as_object()?)? else {
            return Err(invalid("invalid StringBuilder text"));
        };
        Ok(text)
    }
    pub(in crate::runtime) fn string_builder_capacity(&self, object: ObjectRef) -> Result<usize> {
        let ObjectData::Instance { ty, fields } = self.heap.get(object)? else {
            return Err(invalid("invalid StringBuilder receiver"));
        };
        let capacity = fields
            .get(&field(ty, BUILDER_CAPACITY))
            .map(|v| v.as_i32())
            .transpose()?
            .unwrap_or(16);
        usize::try_from(capacity).map_err(|_| invalid("negative StringBuilder capacity"))
    }
    pub(in crate::runtime) fn set_string_builder_text(
        &mut self,
        object: ObjectRef,
        text: Vec<u16>,
    ) -> Result<()> {
        self.store_string_builder_text(object, text, false)
    }
    pub(in crate::runtime) fn pinvoke_replace_builder_text(
        &mut self,
        object: ObjectRef,
        text: Vec<u16>,
    ) -> Result<()> {
        self.store_string_builder_text(object, text, true)
    }
    fn store_string_builder_text(&mut self, object: ObjectRef, text: Vec<u16>, native: bool) -> Result<()> {
        string_builder::replace_text(self, object, text, native)
    }
    fn string_builder_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        string_builder::call(self, e, args)
    }

    fn composite_format_call(&mut self, e: &ExternalMethod, args: &[Value]) -> VmResult<Option<Value>> {
        string_builder::format_call(self, e, args)
    }
}
