//! Unicode 15 character properties and managed Rune / rune enumeration contracts.
//! UTF-16 code units are retained exactly, including isolated surrogates. Rune
//! values are validated scalar values; no host String conversion repairs input.
use super::*;
mod characters;
mod encoding;
mod runes;
mod transcoding;
mod searching;
mod splitting;
mod strings;
#[cfg(test)]
mod tests;
mod unicode_data;

pub(crate) fn unicode_category(point: u32) -> u8 {
    unicode_data::category(point)
}

pub(crate) fn is_upper_code_unit(unit: u16) -> bool {
    unicode_data::category(u32::from(unit)) == 0
}

const RUNE: &str = "System.Text.Rune";
const ENUMERATOR: &str = "System.Text.StringRuneEnumerator";
const CATEGORY: &str = "System.Globalization.UnicodeCategory";
const STATUS: &str = "System.Buffers.OperationStatus";
const SCALAR: u32 = 0xf8a0_0001;
const TEXT: u32 = 0xf8a0_0002;
const CURRENT: u32 = 0xf8a0_0003;
const NEXT: u32 = 0xf8a0_0004;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!("text primitive {} {:?}", e.name, e.signature)).into()
}
fn valid(point: u32) -> bool {
    point <= 0x10ffff && !(0xd800..=0xdfff).contains(&point)
}
fn high(unit: u16) -> bool {
    (0xd800..=0xdbff).contains(&unit)
}
fn low(unit: u16) -> bool {
    (0xdc00..=0xdfff).contains(&unit)
}
fn pair(a: u16, b: u16) -> Option<u32> {
    (high(a) && low(b)).then(|| 0x10000 + ((u32::from(a) - 0xd800) << 10) + u32::from(b) - 0xdc00)
}
fn at(text: &[u16], index: usize) -> u32 {
    let first = text[index];
    text.get(index + 1)
        .and_then(|&second| pair(first, second))
        .unwrap_or(u32::from(first))
}
fn whitespace(point: u32) -> bool {
    matches!(point, 9..=13 | 0x85) || matches!(unicode_data::category(point), 11..=13)
}
fn classify(method: &str, point: u32) -> Option<bool> {
    let category = unicode_data::category(point);
    Some(match method {
        "IsControl" => category == 14,
        "IsDigit" => category == 8,
        "IsLetter" => category <= 4,
        "IsLetterOrDigit" => category <= 4 || category == 8,
        "IsLower" => category == 1,
        "IsNumber" => matches!(category, 8..=10),
        "IsPunctuation" => matches!(category, 18..=24),
        "IsSeparator" => matches!(category, 11..=13),
        "IsSymbol" => matches!(category, 25..=28),
        "IsUpper" => category == 0,
        "IsWhiteSpace" => whitespace(point),
        "IsSurrogate" => (0xd800..=0xdfff).contains(&point),
        "IsHighSurrogate" => (0xd800..=0xdbff).contains(&point),
        "IsLowSurrogate" => (0xdc00..=0xdfff).contains(&point),
        "IsAscii" => point <= 0x7f,
        "IsAsciiDigit" => (0x30..=0x39).contains(&point),
        "IsAsciiLetter" => (0x41..=0x5a).contains(&point) || (0x61..=0x7a).contains(&point),
        "IsAsciiLetterLower" => (0x61..=0x7a).contains(&point),
        "IsAsciiLetterUpper" => (0x41..=0x5a).contains(&point),
        "IsAsciiLetterOrDigit" => {
            (0x30..=0x39).contains(&point)
                || (0x41..=0x5a).contains(&point)
                || (0x61..=0x7a).contains(&point)
        }
        "IsAsciiHexDigit" => {
            (0x30..=0x39).contains(&point)
                || (0x41..=0x46).contains(&point)
                || (0x61..=0x66).contains(&point)
        }
        "IsAsciiHexDigitUpper" => (0x30..=0x39).contains(&point) || (0x41..=0x46).contains(&point),
        "IsAsciiHexDigitLower" => (0x30..=0x39).contains(&point) || (0x61..=0x66).contains(&point),
        _ => return None,
    })
}

fn signature_clean(sig: &TypeSig, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match sig {
        TypeSig::Modified { .. } | TypeSig::Pinned(_) | TypeSig::FnPtr(_) | TypeSig::Ptr(_) => {
            false
        }
        TypeSig::ByRef(inner) | TypeSig::SzArray(inner) | TypeSig::Array(inner, _) => {
            signature_clean(inner, depth + 1)
        }
        TypeSig::GenericInst { args, .. } => args.iter().all(|arg| signature_clean(arg, depth + 1)),
        _ => true,
    }
}

pub(crate) fn is_text_primitive_value_type(name: &str) -> bool {
    matches!(name, RUNE | ENUMERATOR | CATEGORY | STATUS)
}

impl Runtime {
    fn text_shape(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> VmResult<(Vec<String>, String)> {
        if !e.owner.is_builtin()
            || e.signature.explicit_this
            || e.signature.calling_convention != 0
            || e.signature.sentinel.is_some()
            || e.signature.generic_arity != 0
            || !e.method_args.is_empty()
            || e.signature.params.len() + usize::from(e.signature.has_this) != args.len()
            || !self.linq_signature_type_kind(e, &e.signature.return_type, 0)
            || !e
                .signature
                .params
                .iter()
                .all(|s| self.linq_signature_type_kind(e, s, 0))
            || !e
                .signature
                .params
                .iter()
                .chain(std::iter::once(&e.signature.return_type))
                .all(|s| signature_clean(s, 0))
        {
            return Err(unsupported(e));
        }
        let mut params = Vec::new();
        for sig in &e.signature.params {
            let ty = self.resolve_sig(e.assembly, sig, &e.owner.generic_args, &[])?;
            params.push(self.type_name(&ty)?);
        }
        let result = self.resolve_sig(
            e.assembly,
            &e.signature.return_type,
            &e.owner.generic_args,
            &[],
        )?;
        Ok((params, self.type_name(&result)?))
    }
    pub(crate) fn text_primitives_default_value(
        &mut self,
        ty: &TypeHandle,
    ) -> Result<Option<Value>> {
        if !ty.is_builtin() || !ty.generic_args.is_empty() {
            return Ok(None);
        }
        Ok(match self.base_type_name(ty)?.as_str() {
            RUNE => Some(self.rune_value(0)),
            ENUMERATOR => Some(self.text_enumerator(Value::Null)),
            CATEGORY | STATUS => Some(Value::I32(0)),
            _ => None,
        })
    }
    fn text_record(&self, value: &Value) -> Result<StructValue> {
        match self.deref(value)? {
            Value::Struct(record) => Ok(*record),
            Value::Object(object) => match self.heap.get(object)? {
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => Ok((**record).clone()),
                _ => Err(invalid("text primitive requires a boxed struct")),
            },
            _ => Err(invalid("text primitive requires a struct")),
        }
    }
    fn text_write(&mut self, receiver: &Value, value: Value) -> Result<()> {
        match receiver {
            Value::ByRef(reference) => self.write_byref(reference, value),
            Value::Object(object) => match self.heap.get_mut(*object)? {
                ObjectData::Boxed { value: target, .. } => {
                    *target = value;
                    Ok(())
                }
                _ => Err(invalid("text primitive receiver is not a boxed value")),
            },
            _ => Err(invalid("text primitive requires an addressable receiver")),
        }
    }
    fn text_out(&mut self, target: &Value, value: Value) -> Result<()> {
        if let Value::ByRef(reference) = target {
            self.write_byref(reference, value)
        } else {
            Err(invalid(
                "text primitive out argument is not a managed reference",
            ))
        }
    }
    fn text_index(
        &mut self,
        value: &Value,
        index: i32,
        name: &str,
    ) -> VmResult<(ObjectRef, usize)> {
        if matches!(value, Value::Null) {
            return Err(self.completion_parameter_error("System.ArgumentNullException", name));
        }
        let object = value.as_object()?;
        let length = self.text_units(object)?.len();
        if index < 0 || index as usize >= length {
            return Err(
                self.completion_parameter_error("System.ArgumentOutOfRangeException", "index")
            );
        }
        Ok((object, index as usize))
    }
    pub(in crate::runtime) fn text_units(&self, object: ObjectRef) -> Result<&[u16]> {
        match self.heap.get(object)? {
            ObjectData::String(text) => Ok(text),
            _ => Err(invalid("text primitive requires a string")),
        }
    }
    fn text_empty_string(&mut self) -> Result<ObjectRef> {
        if let Some(&object) = self.interned.get(&Vec::new()) {
            return Ok(object);
        }
        let object = self.string_utf16(Vec::new())?;
        self.interned.insert(Vec::new(), object);
        Ok(object)
    }
    pub(crate) fn text_primitives_virtual_target(
        &self,
        target: &CallTarget,
        actual: &TypeHandle,
    ) -> Result<Option<CallTarget>> {
        let CallTarget::External(e) = target else {
            return Ok(None);
        };
        if actual.is_builtin()
            && self.base_type_name(actual)? == RUNE
            && e.signature.has_this
            && matches!(
                self.base_type_name(&e.owner)?.as_str(),
                "System.Object" | "System.ValueType"
            )
            && matches!(
                e.name.as_str(),
                "ToString" | "GetHashCode" | "Equals" | "CompareTo"
            )
        {
            let mut result = e.clone();
            std::sync::Arc::make_mut(&mut result).owner = actual.clone();
            return Ok(Some(CallTarget::External(result)));
        }
        Ok(None)
    }
    pub(crate) fn text_primitives_call(
        &mut self,
        e: &ExternalMethod,
        args: &[Value],
    ) -> Option<VmResult<Option<Value>>> {
        if !e.owner.is_builtin() {
            return None;
        }
        let owner = self.base_type_name(&e.owner).ok()?;
        let string = owner == "System.String"
            && matches!(
                e.name.as_str(),
                "EnumerateRunes"
                    | "IsNullOrWhiteSpace"
                    | "Trim"
                    | "TrimStart"
                    | "TrimEnd"
                    | "PadLeft"
                    | "PadRight"
                    | "Insert"
                    | "Remove"
                    | "CopyTo"
                    | "StartsWith"
                    | "EndsWith"
                    | "Split"
                    | "Contains"
                    | "IndexOf"
                    | "LastIndexOf"
                    | "IndexOfAny"
                    | "LastIndexOfAny"
            );
        let direct = matches!(
            owner.as_str(),
            "System.Char" | "System.Globalization.CharUnicodeInfo" | "System.Text.Unicode.Utf8" | RUNE | ENUMERATOR
        );
        let forwarded = matches!(
            owner.as_str(),
            "System.IFormattable" | "System.ISpanFormattable" | "System.IUtf8SpanFormattable" |
            "System.IComparable"
                | "System.IComparable`1"
                | "System.IEquatable`1"
                | "System.Collections.IEnumerator"
                | "System.Collections.IEnumerable"
                | "System.Collections.Generic.IEnumerable`1"
                | "System.Collections.Generic.IEnumerator`1"
                | "System.IDisposable"
        );
        let actual = if e.signature.has_this && !direct && !string && forwarded {
            args.first()
                .and_then(|v| self.deref(v).ok())
                .and_then(|v| self.value_type(&v).ok())
                .and_then(|t| self.base_type_name(&t).ok())
        } else {
            None
        };
        if !direct && !string && !matches!(actual.as_deref(), Some(RUNE | ENUMERATOR)) {
            return None;
        }
        // Existing scalar formatting and conversions retain their own admission.
        if owner == "System.Char" && !characters::handles(&e.name) {
            return None;
        }
        let mark = self.transient_roots.len();
        self.transient_roots.extend_from_slice(args);
        let result = (|| {
            let (params, result) = self.text_shape(e, args)?;
            let params = params.iter().map(String::as_str).collect::<Vec<_>>();
            if direct && !e.owner.generic_args.is_empty() {
                return Err(unsupported(e));
            }
            if string {
                return self.text_string_call(e, args, &params, &result);
            }
            match if direct {
                owner.as_str()
            } else {
                actual.as_deref().unwrap_or("")
            } {
                "System.Char" => self.text_char_call(e, args, &params, &result, false),
                "System.Globalization.CharUnicodeInfo" => {
                    self.text_char_call(e, args, &params, &result, true)
                }
                "System.Text.Unicode.Utf8" => self.transcode_utf8(e, args, &params, &result),
                RUNE => self.text_rune_call(e, args, &params, &result),
                ENUMERATOR => self.text_enumerator_call(e, args, &params, &result, &owner),
                _ => Err(unsupported(e)),
            }
        })();
        self.transient_roots.truncate(mark);
        Some(result)
    }
}
