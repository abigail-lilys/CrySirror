//! The protected ChannelClosedException serialization constructor delegates to
//! Exception's real metadata contract. Optional members use a missing-aware
//! lookup; formatter failures are propagated rather than treated as absence.
use super::*;

const HRESULT: u32 = 0xfe10_0060;
const HELP: u32 = 0xfe10_0061;
const SOURCE_NAME: u32 = 0xfe10_0062;
const DATA: u32 = 0xfe10_0063;
const LOCAL_TRACE: u32 = 0xfe10_0064;
const REMOTE_TRACE: u32 = 0xfe10_0065;
const WATSON: u32 = 0xfe10_0066;
const DEFAULT_HRESULT: i32 = -2146233079;

fn read(vm: &Runtime, object: ObjectRef, key: u32) -> Result<Value> {
    if matches!(vm.heap.get(object)?, ObjectData::Instance { .. }) {
        get(vm, object, key)
    } else {
        Ok(Value::Null)
    }
}

impl Runtime {
    pub(in crate::runtime) fn set_exception_hresult(&mut self, object: ObjectRef, code: i32) -> Result<()> {
        store(self, object, &[(HRESULT, Value::I32(code))])
    }

    pub(in crate::runtime) fn explicit_exception_hresult(&self, object: ObjectRef) -> Result<Option<i32>> {
        match read(self, object, HRESULT)? {
            Value::Null => Ok(None),
            value => value.as_i32().map(Some),
        }
    }

    /// `Exception.Data`, created by the first read.
    pub(in crate::runtime) fn exception_data(&mut self, object: ObjectRef) -> Result<Value> {
        let known = read(self, object, DATA)?;
        if known != Value::Null {
            return Ok(known);
        }
        let table = regex::object_table(self)?;
        store(self, object, &[(DATA, table.clone())])?;
        Ok(table)
    }
}

fn store(vm: &mut Runtime, object: ObjectRef, values: &[(u32, Value)]) -> Result<()> {
    let _object = vm.heap.root(object)?;
    let mut pinned = Vec::new();
    for (_, value) in values {
        pinned.extend(roots(vm, value)?);
    }
    let mut data = vm.heap.get(object)?.clone();
    if let ObjectData::Exception {
        ty,
        message,
        inner,
        stack_trace,
    } = data
    {
        let message = vm.string(&message)?;
        let _message = vm.heap.root(message)?;
        let mut frames = Vec::new();
        for frame in stack_trace {
            let text = vm.string(&frame)?;
            pinned.push(vm.heap.root(text)?);
            frames.push(Value::Object(text));
        }
        let trace = if frames.is_empty() {
            Value::Null
        } else {
            let array = vm.async_array(TypeHandle::builtin(14), frames)?;
            pinned.push(vm.heap.root(array)?);
            Value::Object(array)
        };
        data = ObjectData::Instance {
            ty: ty.clone(),
            fields: crate::value::FieldMap::from_iter([
                (field(&ty, EXCEPTION_MESSAGE), Value::Object(message)),
                (
                    field(&ty, EXCEPTION_INNER),
                    inner.map(Value::Object).unwrap_or(Value::Null),
                ),
                (field(&ty, 0xff00_0023), trace),
            ]),
        };
        // Keep the newly materialized message alive until the staged replacement
        // is validated and installed at the existing exception identity.
        pinned.push(vm.heap.root(message)?);
    }
    let ObjectData::Instance { ty, fields } = &mut data else {
        return Err(invalid("channel exception metadata requires an exception"));
    };
    fields
        .try_reserve(values.len())
        .map_err(|error| Error::ResourceLimit(error.to_string()))?;
    for (key, value) in values {
        fields.insert(field(ty, *key), value.clone());
    }
    vm.heap.replace_data(object, data)
}

pub(super) fn restore(
    vm: &mut Runtime,
    target: ObjectRef,
    info: &Value,
) -> VmResult<Option<Value>> {
    if matches!(info, Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "info"));
    }
    let info = info.as_object()?;
    let _info = vm.heap.root(info)?;
    let _target = vm.heap.root(target)?;
    let string = TypeHandle::builtin(14);
    let exception = vm.builtin_type("System.Exception");
    let dictionary = vm.builtin_type("System.Collections.IDictionary");
    let bytes = vm.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
    let mut values = Vec::new();
    let mut pinned = Vec::new();
    for (name, key, ty, typed, optional) in [
        ("Message", EXCEPTION_MESSAGE, string.clone(), true, false),
        ("Data", DATA, dictionary, false, true),
        ("InnerException", EXCEPTION_INNER, exception, false, false),
        ("HelpURL", HELP, string.clone(), true, false),
        ("StackTraceString", LOCAL_TRACE, string.clone(), true, false),
        (
            "RemoteStackTraceString",
            REMOTE_TRACE,
            string.clone(),
            true,
            false,
        ),
        ("HResult", HRESULT, TypeHandle::builtin(8), true, false),
        ("Source", SOURCE_NAME, string, true, false),
        ("WatsonBuckets", WATSON, bytes, false, true),
    ] {
        let value = if optional {
            vm.serialization_info_try_get(info, name, &ty, typed)?
                .unwrap_or(Value::Null)
        } else {
            vm.serialization_info_get(info, name, &ty, typed)?
        };
        if !vm.assignable(&value, &ty)? {
            return Err(managed(
                "System.InvalidCastException",
                "invalid exception serialization member",
            )
            .into());
        }
        pinned.extend(roots(vm, &value)?);
        values.push((key, value));
    }
    store(vm, target, &values)?;
    Ok(None)
}

fn local_stack(vm: &mut Runtime, object: ObjectRef) -> Result<Value> {
    let local = read(vm, object, LOCAL_TRACE)?;
    let frames = vm.exception_details(object)?.3;
    if frames.is_empty() {
        return Ok(local);
    }
    vm.string(&frames.join("\n")).map(Value::Object)
}

fn stack(vm: &mut Runtime, object: ObjectRef) -> Result<Value> {
    let local = local_stack(vm, object)?;
    let _local = roots(vm, &local)?;
    let remote = read(vm, object, REMOTE_TRACE)?;
    if matches!(local, Value::Null) && matches!(remote, Value::Null) {
        return Ok(Value::Null);
    }
    let mut text = Vec::new();
    for value in [remote, local] {
        if !matches!(value, Value::Null) {
            text.extend(vm.string_value(&value)?);
        }
    }
    vm.heap
        .allocate(ObjectData::String(text))
        .map(Value::Object)
}

fn hresult(vm: &Runtime, object: ObjectRef) -> Result<Value> {
    let value = read(vm, object, HRESULT)?;
    Ok(if matches!(value, Value::Null) {
        Value::I32(DEFAULT_HRESULT)
    } else {
        value
    })
}

pub(super) fn inherited(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    name: &str,
) -> Option<VmResult<Option<Value>>> {
    if !e.owner.is_builtin()
        || !matches!(
            name,
            "System.Exception"
                | "System.SystemException"
                | "System.InvalidOperationException"
                | CLOSED_EXCEPTION
        )
        || !matches!(
            e.name.as_str(),
            "get_HResult"
                | "set_HResult"
                | "get_HelpLink"
                | "set_HelpLink"
                | "get_Source"
                | "set_Source"
                | "get_Data"
                | "get_StackTrace"
                | "GetObjectData"
        )
    {
        return None;
    }
    let value = args.first()?;
    if matches!(value, Value::Null) {
        return None;
    }
    let actual = match vm.value_type(value) {
        Ok(actual) => actual,
        Err(error) => return Some(Err(error.into())),
    };
    let closed = vm.builtin_type(CLOSED_EXCEPTION);
    match vm.type_assignable(&actual, &closed) {
        Ok(true) => {}
        Ok(false) => return None,
        Err(error) => return Some(Err(error.into())),
    }
    Some((|| {
        let info = vm.builtin_type("System.Runtime.Serialization.SerializationInfo");
        let context = vm.builtin_type("System.Runtime.Serialization.StreamingContext");
        let dictionary = vm.builtin_type("System.Collections.IDictionary");
        let string = TypeHandle::builtin(14);
        let (parameters, result) = match e.name.as_str() {
            "get_HResult" => (vec![], TypeHandle::builtin(8)),
            "set_HResult" => (vec![TypeHandle::builtin(8)], TypeHandle::builtin(1)),
            "get_HelpLink" | "get_Source" | "get_StackTrace" => (vec![], string.clone()),
            "set_HelpLink" | "set_Source" => (vec![string.clone()], TypeHandle::builtin(1)),
            "get_Data" => (vec![], dictionary),
            "GetObjectData" => (vec![info, context], TypeHandle::builtin(1)),
            _ => unreachable!(),
        };
        if !e.owner.generic_args.is_empty() || !shape(vm, e, args, true, 0, &parameters, &result) {
            return Err(unsupported(e));
        }
        charge(vm, 1)?;
        let object = receiver(vm, e, args)?;
        let _object = vm.heap.root(object)?;
        match e.name.as_str() {
            "get_HResult" => Ok(Some(hresult(vm, object)?)),
            "get_HelpLink" => Ok(Some(read(vm, object, HELP)?)),
            "get_Source" => Ok(Some(read(vm, object, SOURCE_NAME)?)),
            "get_StackTrace" => Ok(Some(stack(vm, object)?)),
            "set_HResult" | "set_HelpLink" | "set_Source" => {
                let key = match e.name.as_str() {
                    "set_HResult" => HRESULT,
                    "set_HelpLink" => HELP,
                    _ => SOURCE_NAME,
                };
                store(vm, object, &[(key, args[1].clone())])?;
                Ok(None)
            }
            "get_Data" => {
                let mut data = read(vm, object, DATA)?;
                if matches!(data, Value::Null) {
                    let ty = generic(
                        vm,
                        "System.Collections.Generic.Dictionary`2",
                        &[TypeHandle::builtin(28), TypeHandle::builtin(28)],
                    );
                    data = vm.dictionary_new(&ty, 0, Value::Null)?;
                    store(vm, object, &[(DATA, data.clone())])?;
                }
                Ok(Some(data))
            }
            "GetObjectData" => {
                if matches!(args[1], Value::Null) {
                    return Err(
                        vm.completion_parameter_error("System.ArgumentNullException", "info")
                    );
                }
                let info = args[1].as_object()?;
                let (ty, message, inner, _) = vm.exception_details(object)?;
                let name = vm.type_name(&ty)?;
                let name = Value::Object(vm.string(&name)?);
                let _name = roots(vm, &name)?;
                let message = Value::Object(vm.string(&message)?);
                let _message = roots(vm, &message)?;
                let stack = local_stack(vm, object)?;
                let _stack = roots(vm, &stack)?;
                let exception = vm.builtin_type("System.Exception");
                let dictionary = vm.builtin_type("System.Collections.IDictionary");
                let bytes = vm.compound_type(TypeHandle::builtin(5), CompoundTypeKind::Vector)?;
                for (key, value, ty) in [
                    ("ClassName", name, string.clone()),
                    ("Message", message, string.clone()),
                    ("Data", read(vm, object, DATA)?, dictionary),
                    (
                        "InnerException",
                        inner.map(Value::Object).unwrap_or(Value::Null),
                        exception,
                    ),
                    ("HelpURL", read(vm, object, HELP)?, string.clone()),
                    ("StackTraceString", stack, string.clone()),
                    (
                        "RemoteStackTraceString",
                        read(vm, object, REMOTE_TRACE)?,
                        string.clone(),
                    ),
                    ("RemoteStackIndex", Value::I32(0), TypeHandle::builtin(8)),
                    ("ExceptionMethod", Value::Null, string.clone()),
                    ("HResult", hresult(vm, object)?, TypeHandle::builtin(8)),
                    ("Source", read(vm, object, SOURCE_NAME)?, string),
                    ("WatsonBuckets", read(vm, object, WATSON)?, bytes),
                ] {
                    vm.serialization_info_add(info, key, value, ty)?;
                }
                Ok(None)
            }
            _ => Err(unsupported(e)),
        }
    })())
}
