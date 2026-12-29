//! Managed System.Text.Json storage and deterministic, platform-neutral parsing.
//! Documents own traced values; elements contain a document reference and index.
//! No native pointers or host JSON library participate in the guest contract.
use super::*;
mod dom;
mod metadata;
mod options;
mod parser;
mod reader;
mod references;
mod serializer;
#[cfg(test)]
mod tests;
mod writer;

const DOCUMENT: &str = "System.Text.Json.JsonDocument";
const ELEMENT: &str = "System.Text.Json.JsonElement";
const PROPERTY: &str = "System.Text.Json.JsonProperty";
const ARRAY_ENUM: &str = "System.Text.Json.JsonElement+ArrayEnumerator";
const OBJECT_ENUM: &str = "System.Text.Json.JsonElement+ObjectEnumerator";
const DOCUMENT_OPTIONS: &str = "System.Text.Json.JsonDocumentOptions";
const OPTIONS: &str = "System.Text.Json.JsonSerializerOptions";
const SERIALIZER: &str = "System.Text.Json.JsonSerializer";
const NODE: &str = "UnityClr.JsonNode";
const OWNER: u32 = 0xfba0_0001;
const INDEX: u32 = 0xfba0_0002;
const DATA: u32 = 0xfba0_0003;
const SOURCE: u32 = 0xfba0_0004;
const DISPOSED: u32 = 0xfba0_0005;
const KIND: u32 = 0xfba0_0006;
const START: u32 = 0xfba0_0007;
const END: u32 = 0xfba0_0008;
const TEXT: u32 = 0xfba0_0009;
const CHILDREN: u32 = 0xfba0_000a;
const NAME: u32 = 0xfba0_000b;
const NAME_START: u32 = 0xfba0_000c;
const POSITION: u32 = 0xfba0_000d;
const MAX_DEPTH: u32 = 0xfba0_0010;
const TRAILING: u32 = 0xfba0_0011;
const COMMENTS: u32 = 0xfba0_0012;
const READONLY: u32 = 0xfba0_0013;
const INDENT: u32 = 0xfba0_0014;
const CASE_INSENSITIVE: u32 = 0xfba0_0015;
const INCLUDE_FIELDS: u32 = 0xfba0_0016;
const IGNORE_CONDITION: u32 = 0xfba0_0017;
const NAMING: u32 = 0xfba0_0018;
const NUMBER_HANDLING: u32 = 0xfba0_0019;
const DICTIONARY_NAMING: u32 = 0xfba0_001a;
const REFERENCE_HANDLER: u32 = 0xfba0_001b;

pub(crate) fn parent(name: &str) -> Option<&'static str> {
    references::parent(name)
}

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}

pub(crate) fn is_value_type(name: &str) -> bool {
    matches!(
        name,
        ELEMENT
            | PROPERTY
            | ARRAY_ENUM
            | OBJECT_ENUM
            | DOCUMENT_OPTIONS
            | "System.Text.Json.JsonValueKind"
            | "System.Text.Json.JsonCommentHandling"
            | "System.Text.Json.JsonSerializerDefaults"
            | "System.Text.Json.Serialization.JsonIgnoreCondition"
            | "System.Text.Json.Serialization.JsonNumberHandling"
            | NODE
    )
}

pub(crate) fn enum_storage(name: &str) -> Option<u32> {
    match name {
        "System.Text.Json.JsonValueKind" | "System.Text.Json.JsonCommentHandling" => Some(5),
        "System.Text.Json.JsonSerializerDefaults"
        | "System.Text.Json.Serialization.JsonIgnoreCondition"
        | "System.Text.Json.Serialization.JsonNumberHandling" => Some(8),
        _ => None,
    }
}

pub(crate) fn text(vm: &mut Runtime, value: &Value) -> VmResult<Option<Vec<u16>>> {
    let (ty, raw) = match vm.deref(value)? {
        Value::Struct(value) => (value.ty.clone(), Value::Struct(value)),
        Value::Object(object) => match vm.heap.get(object)?.clone() {
            ObjectData::Boxed { ty, value } => (ty, value),
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    let name = vm.base_type_name(&ty)?;
    if !ty.is_builtin() {
        return Ok(None);
    }
    if name == ELEMENT {
        return dom::display(vm, &raw).map(Some).map_err(Trap::from);
    }
    let labels: &[&str] = match name.as_str() {
        "System.Text.Json.JsonValueKind" => &[
            "Undefined",
            "Object",
            "Array",
            "String",
            "Number",
            "True",
            "False",
            "Null",
        ],
        "System.Text.Json.JsonCommentHandling" => &["Disallow", "Skip", "Allow"],
        "System.Text.Json.JsonSerializerDefaults" => &["General", "Web"],
        "System.Text.Json.Serialization.JsonIgnoreCondition" => {
            &["Never", "Always", "WhenWritingDefault", "WhenWritingNull"]
        }
        "System.Text.Json.Serialization.JsonNumberHandling" => {
            &["Strict", "AllowReadingFromString", "WriteAsString"]
        }
        _ => return Ok(None),
    };
    let number = raw.as_i32()?;
    let value = if name.ends_with("JsonNumberHandling") && number > 0 && number & !7 == 0 {
        [
            (1, "AllowReadingFromString"),
            (2, "WriteAsString"),
            (4, "AllowNamedFloatingPointLiterals"),
        ]
        .into_iter()
        .filter(|(bit, _)| number & bit != 0)
        .map(|(_, name)| name)
        .collect::<Vec<_>>()
        .join(", ")
    } else {
        usize::try_from(number)
            .ok()
            .and_then(|n| labels.get(n))
            .map_or_else(|| number.to_string(), |s| (*s).to_owned())
    };
    Ok(Some(value.encode_utf16().collect()))
}

pub(crate) fn default_value(vm: &Runtime, ty: &TypeHandle) -> Result<Option<Value>> {
    let name = vm.base_type_name(ty)?;
    if !ty.is_builtin() || !ty.generic_args.is_empty() || !is_value_type(&name) {
        return Ok(None);
    }
    Ok(Some(
        if matches!(
            name.as_str(),
            ELEMENT | PROPERTY | ARRAY_ENUM | OBJECT_ENUM | DOCUMENT_OPTIONS | NODE
        ) {
            record(ty, &[])
        } else {
            Value::I32(0)
        },
    ))
}

fn record(ty: &TypeHandle, values: &[(u32, Value)]) -> Value {
    Value::Struct(Box::new(StructValue {
        ty: ty.clone(),
        fields: values
            .iter()
            .map(|(key, value)| (field(ty, *key), value.clone()))
            .collect(),
    }))
}

fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "JSON API {}::{} {:?}",
        e.owner.token, e.name, e.signature
    ))
    .into()
}

fn range_error(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}

fn charge(vm: &mut Runtime, count: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(count as u64)
        .ok_or_else(|| Error::ResourceLimit("JSON execution budget overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit(
            "JSON execution budget exhausted".into(),
        ));
    }
    Ok(())
}

fn reserve<T>(values: &mut Vec<T>, count: usize) -> Result<()> {
    values
        .try_reserve(count)
        .map_err(|_| managed("System.OutOfMemoryException", "JSON temporary storage"))
}

fn get(vm: &Runtime, value: &Value, token: u32) -> Result<Value> {
    match vm.deref(value)? {
        Value::Struct(record) => Ok(record
            .fields
            .get(&field(&record.ty, token))
            .cloned()
            .unwrap_or(Value::Null)),
        Value::Object(object) => match vm.heap.get(object)? {
            ObjectData::Instance { ty, fields } => Ok(fields
                .get(&field(ty, token))
                .cloned()
                .unwrap_or(Value::Null)),
            ObjectData::Boxed { value, .. } => get(vm, value, token),
            _ => Err(invalid("JSON object has no managed field storage")),
        },
        _ => Err(invalid("JSON operation requires managed storage")),
    }
}

fn int(vm: &Runtime, value: &Value, token: u32) -> Result<i32> {
    let value = get(vm, value, token)?;
    if matches!(value, Value::Null) {
        Ok(0)
    } else {
        value.as_i32()
    }
}

fn set(vm: &mut Runtime, receiver: &Value, token: u32, value: Value) -> Result<()> {
    match receiver {
        Value::ByRef(address) => {
            let mut stored = vm.read_byref(address)?;
            let Value::Struct(record) = &mut stored else {
                return Err(invalid("JSON value receiver is not a struct"));
            };
            record.fields.insert(field(&record.ty, token), value);
            vm.write_byref(address, stored)
        }
        Value::Object(object) => {
            let mut stored = vm.heap.get(*object)?.clone();
            match &mut stored {
                ObjectData::Instance { ty, fields } => {
                    fields.insert(field(ty, token), value);
                }
                ObjectData::Boxed {
                    value: Value::Struct(record),
                    ..
                } => {
                    record.fields.insert(field(&record.ty, token), value);
                }
                _ => return Err(invalid("JSON receiver cannot be updated")),
            }
            vm.heap.replace_data(*object, stored)
        }
        _ => Err(invalid("JSON value requires an addressable receiver")),
    }
}

fn string(vm: &mut Runtime, value: &[u16]) -> Result<Value> {
    vm.heap.check_string_allocation(value.len())?;
    let mut text = Vec::new();
    reserve(&mut text, value.len())?;
    text.extend_from_slice(value);
    Ok(Value::Object(vm.heap.allocate(ObjectData::String(text))?))
}

fn ascii(vm: &mut Runtime, value: &str) -> Result<Value> {
    let mut text = Vec::new();
    reserve(&mut text, value.len())?;
    text.extend(value.encode_utf16());
    string(vm, &text)
}

fn parse_options(vm: &Runtime, value: &Value) -> Result<parser::ParseOptions> {
    if matches!(value, Value::Null) {
        return Ok(parser::ParseOptions::default());
    }
    Ok(parser::ParseOptions {
        max_depth: usize::try_from(int(vm, value, MAX_DEPTH)?)
            .map_err(|_| range_error("JSON MaxDepth"))?,
        trailing: int(vm, value, TRAILING)? != 0,
        comments: int(vm, value, COMMENTS)? == 1,
    })
}

fn valid_utf16(text: &[u16]) -> Result<()> {
    if char::decode_utf16(text.iter().copied()).any(|unit| unit.is_err()) {
        Err(managed(
            "System.InvalidOperationException",
            "JSON text contains an incomplete UTF-16 surrogate",
        ))
    } else {
        Ok(())
    }
}

fn out_ref(vm: &Runtime, value: &Value, expected: &str) -> Result<ManagedByRef> {
    let Value::ByRef(address) = value else {
        return Err(invalid("JSON output must be a managed reference"));
    };
    vm.validate_memory_view_output(address, None)?;
    let mut root = address;
    while let ManagedByRef::StructField { parent, .. } = root {
        root = parent;
    }
    if matches!(root, ManagedByRef::StringElement { .. })
        || matches!(root, ManagedByRef::Static(field) if field.owner.is_builtin())
    {
        return Err(invalid("JSON output reference is readonly"));
    }
    if let ManagedByRef::MemoryView(view) = address {
        let MemoryView { target_element, .. } = &**view;
        if !target_element.is_builtin() || vm.type_name(target_element)? != expected {
            return Err(invalid("JSON output byte-view element type"));
        }
    }
    let current = vm.read_byref(address)?;
    let valid = match expected {
        "System.Byte" | "System.SByte" | "System.Int16" | "System.UInt16" | "System.Int32"
        | "System.UInt32" => matches!(current, Value::I32(_)),
        "System.Int64" | "System.UInt64" => matches!(current, Value::I64(_)),
        "System.Single" => matches!(current, Value::F32(_)),
        "System.Double" => matches!(current, Value::F64(_)),
        "System.Decimal" | "System.DateTime" | "System.DateTimeOffset" | ELEMENT => {
            matches!(&current, Value::Struct(record) if record.ty.is_builtin() && record.ty.generic_args.is_empty() && vm.base_type_name(&record.ty)? == expected)
        }
        "System.Byte[]" => match current {
            Value::Null => true,
            Value::Object(object) => {
                matches!(vm.heap.get(object)?, ObjectData::Array { element_type, lengths, lower_bounds, .. }
                if *element_type == TypeHandle::builtin(5) && lengths.len() == 1 && lower_bounds == &[0])
            }
            _ => false,
        },
        _ => false,
    };
    if !valid {
        return Err(invalid("JSON output reference has an incorrect value type"));
    }
    Ok(address.clone())
}

fn validate_value_policy(vm: &mut Runtime, ty: &TypeHandle) -> VmResult<()> {
    let mut pending = Vec::new();
    reserve(&mut pending, 1)?;
    pending.push(ty.clone());
    while let Some(ty) = pending.pop() {
        charge(vm, 1)?;
        metadata::validate_type_policy(vm, &ty)?;
        if let Some((element, _)) = vm.array_types.get(&ty).cloned() {
            reserve(&mut pending, 1)?;
            pending.push(element);
        } else if ty.is_builtin()
            && matches!(
                vm.base_type_name(&ty)?.as_str(),
                "System.Nullable`1"
                    | "System.Collections.Generic.List`1"
                    | "System.Collections.Generic.IList`1"
                    | "System.Collections.Generic.ICollection`1"
                    | "System.Collections.Generic.IEnumerable`1"
                    | "System.Collections.Generic.IReadOnlyList`1"
                    | "System.Collections.Generic.IReadOnlyCollection`1"
                    | "System.Collections.Generic.Dictionary`2"
                    | "System.Collections.Generic.IDictionary`2"
                    | "System.Collections.Generic.IReadOnlyDictionary`2"
            )
        {
            reserve(&mut pending, ty.generic_args.len())?;
            pending.extend(ty.generic_args);
        }
    }
    Ok(())
}

fn signature(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> VmResult<(Vec<String>, String)> {
    if e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.generic_arity as usize != e.method_args.len()
        || e.signature.params.len() + usize::from(e.signature.has_this) != args.len()
        || !e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
            .all(|sig| vm.linq_signature_type_kind(e, sig, 0))
    {
        return Err(unsupported(e));
    }
    let key = vm.external_key(e)?;
    let result = vm.resolve_sig(
        e.assembly,
        &e.signature.return_type,
        &e.owner.generic_args,
        &e.method_args,
    )?;
    Ok((key.parameter_types.clone(), vm.type_name(&result)?))
}

pub(crate) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let name = vm.base_type_name(&e.owner).ok()?;
    if !e.owner.is_builtin() {
        return None;
    }
    // Enum and exception base contracts belong to their existing intrinsic
    // families; JSON only supplies their type identity and enum display text.
    if enum_storage(&name).is_some()
        || matches!(
            name.as_str(),
            "System.Text.Json.JsonException" | "System.Text.Json.JsonReaderException"
        )
    {
        return None;
    }
    let actual = args
        .first()
        .filter(|_| e.signature.has_this)
        .and_then(|v| vm.deref(v).ok())
        .and_then(|v| vm.value_type(&v).ok())
        .and_then(|ty| vm.base_type_name(&ty).ok());
    let enumeration = actual
        .as_deref()
        .is_some_and(|name| matches!(name, ARRAY_ENUM | OBJECT_ENUM));
    let forwarded = match name.as_str() {
        "System.Object" | "System.ValueType" => {
            e.name == "ToString"
                && actual
                    .as_deref()
                    .is_some_and(|name| matches!(name, ELEMENT | PROPERTY))
        }
        "System.IDisposable" => {
            e.name == "Dispose" && (enumeration || actual.as_deref() == Some(DOCUMENT))
        }
        "System.Collections.IEnumerator" => {
            enumeration && matches!(e.name.as_str(), "MoveNext" | "Reset" | "get_Current")
        }
        "System.Collections.IEnumerable" => enumeration && e.name == "GetEnumerator",
        "System.Collections.Generic.IEnumerator`1" | "System.Collections.Generic.IEnumerable`1" => {
            let expected = if actual.as_deref() == Some(ARRAY_ENUM) {
                ELEMENT
            } else {
                PROPERTY
            };
            enumeration
                && e.owner.generic_args.len() == 1
                && e.owner.generic_args[0].is_builtin()
                && vm.base_type_name(&e.owner.generic_args[0]).ok().as_deref() == Some(expected)
                && e.name
                    == if name.contains("IEnumerable") {
                        "GetEnumerator"
                    } else {
                        "get_Current"
                    }
        }
        _ => false,
    };
    if !name.starts_with("System.Text.Json.") && !forwarded {
        return None;
    }
    if name.starts_with("System.Text.Json.")
        && !e.owner.generic_args.is_empty()
        && !(name == references::GENERIC_HANDLER && e.owner.generic_args.len() == 1)
    {
        return Some(Err(unsupported(e)));
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = (|| {
        let (params, result) = signature(vm, e, args)?;
        let params: Vec<_> = params.iter().map(String::as_str).collect();
        let owner = if forwarded {
            actual.as_deref().unwrap()
        } else {
            name.as_str()
        };
        if owner == SERIALIZER {
            serializer::call(vm, e, args, &params, &result)
        } else if owner == references::HANDLER
            || owner == references::GENERIC_HANDLER
            || owner == references::RESOLVER
            || references::parent(owner).is_some()
        {
            references::call(vm, e, args, owner, &params, &result)
        } else if matches!(
            owner,
            OPTIONS
                | "System.Text.Json.JsonNamingPolicy"
                | "System.Text.Json.JsonCamelCaseNamingPolicy"
        ) {
            options::call(vm, e, args, owner, &params, &result)
        } else {
            dom::call(vm, e, args, owner, &params, &result)
        }
    })();
    vm.transient_roots.truncate(mark);
    Some(result)
}
