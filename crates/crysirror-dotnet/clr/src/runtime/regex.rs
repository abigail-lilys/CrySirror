//! Managed regular-expression objects with UTF-16 positions and traced captures.
use super::*;
mod block_data;
mod case_data;
mod compilation_info;
mod defaults;
mod engine;
mod exceptions;
mod generated_attribute;
mod interpreter;
mod operations;
mod runner;
mod runner_classes;
mod runner_metadata;
mod runner_tables;

/// An empty `Hashtable`.
pub(super) fn object_table(vm: &mut Runtime) -> Result<Value> {
    runner_tables::from_entries(vm, Vec::new())
}
mod spans;
#[cfg(test)]
mod tests;

/// A domain-local bounded cache contains no managed references. The domain's
/// execution permit serializes accesses on native and single-threaded hosts.
#[derive(Default)]
pub(super) struct EngineCache {
    entries: std::collections::VecDeque<(Vec<u16>, i32, Arc<engine::Program>)>,
}
fn compiled(vm: &mut Runtime, pattern: &[u16], options: i32) -> Result<Arc<engine::Program>> {
    let regex = vm.builtin_type(REGEX);
    let limit = vm
        .statics
        .get(&field(&regex, CACHE))
        .map(Value::as_i32)
        .transpose()?
        .unwrap_or(15) as usize;
    if let Some(index) = vm
        .regex_cache
        .entries
        .iter()
        .position(|(p, o, _)| p == pattern && *o == options)
    {
        let entry = vm.regex_cache.entries.remove(index).unwrap();
        let program = entry.2.clone();
        vm.regex_cache.entries.push_back(entry);
        return Ok(program);
    }
    let program = Arc::new(engine::parse(pattern, options)?);
    if limit > 0 {
        while vm.regex_cache.entries.len() >= limit {
            vm.regex_cache.entries.pop_front();
        }
        vm.regex_cache
            .entries
            .try_reserve(1)
            .map_err(|_| managed("System.OutOfMemoryException", "Regex program cache"))?;
        vm.regex_cache
            .entries
            .push_back((pattern.to_vec(), options, program.clone()));
    }
    Ok(program)
}

const COMPILATION_INFO: &str = "System.Text.RegularExpressions.RegexCompilationInfo";
const GENERATED_ATTRIBUTE: &str = "System.Text.RegularExpressions.GeneratedRegexAttribute";
const REGEX: &str = "System.Text.RegularExpressions.Regex";
const MATCH: &str = "System.Text.RegularExpressions.Match";
const GROUP: &str = "System.Text.RegularExpressions.Group";
const CAPTURE: &str = "System.Text.RegularExpressions.Capture";
const MATCHES: &str = "System.Text.RegularExpressions.MatchCollection";
const GROUPS: &str = "System.Text.RegularExpressions.GroupCollection";
const CAPTURES: &str = "System.Text.RegularExpressions.CaptureCollection";
const ENUMERATOR: &str = "UnityClr.RegexEnumerator`1";
const PARSE_ERROR: &str = "System.Text.RegularExpressions.RegexParseException";
const TIMEOUT_ERROR: &str = "System.Text.RegularExpressions.RegexMatchTimeoutException";
const PARSE_CODE: u32 = 0xfbb0_0017;
const PARSE_OFFSET: u32 = 0xfbb0_0018;
const SCAN_START: u32 = 0xfbb0_0019;
const VALUE_MATCH: &str = "System.Text.RegularExpressions.ValueMatch";
const VALUE_ENUM: &str = "System.Text.RegularExpressions.Regex+ValueMatchEnumerator";
const CHAR_SPAN: &str = "System.ReadOnlySpan`1[System.Char]";
const NEXT: u32 = 0xfbb0_0014;
const STATE: u32 = 0xfbb0_0015;
const MODE: u32 = 0xfbb0_0016;
const OPTIONS_TYPE: &str = "System.Text.RegularExpressions.RegexOptions";
const EVALUATOR: &str = "System.Text.RegularExpressions.MatchEvaluator";
const PATTERN: u32 = 0xfbb0_0001;
const OPTIONS: u32 = 0xfbb0_0002;
const TIMEOUT: u32 = 0xfbb0_0003;
const INPUT: u32 = 0xfbb0_0004;
const INDEX: u32 = 0xfbb0_0005;
const LENGTH: u32 = 0xfbb0_0006;
const DATA: u32 = 0xfbb0_0007;
const GROUP_DATA: u32 = 0xfbb0_0008;
const OWNER: u32 = 0xfbb0_0009;
const NAME: u32 = 0xfbb0_000a;
const SUCCESS: u32 = 0xfbb0_000b;
const NUMBER: u32 = 0xfbb0_000c;
const BEGIN: u32 = 0xfbb0_000d;
const END: u32 = 0xfbb0_000e;
const CULTURE: u32 = 0xfbb0_0010;
const CACHE: u32 = 0xfbb0_0011;
const INFINITE: u32 = 0xfbb0_0012;
const EMPTY: u32 = 0xfbb0_0013;

fn field(ty: &TypeHandle, token: u32) -> FieldHandle {
    FieldHandle::new(usize::MAX, token, ty.clone())
}
fn charge(vm: &mut Runtime, n: usize) -> Result<()> {
    vm.steps = vm
        .steps
        .checked_add(n as u64)
        .ok_or_else(|| Error::ResourceLimit("Regex work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|max| vm.steps > max) {
        return Err(Error::ResourceLimit(
            "regular-expression execution budget".into(),
        ));
    }
    Ok(())
}
fn unsupported(e: &ExternalMethod) -> Trap {
    Error::Unsupported(format!(
        "regular-expression API {} {:?}",
        e.name, e.signature
    ))
    .into()
}
fn argument(message: &str) -> Error {
    managed("System.ArgumentException", message)
}
fn range(message: &str) -> Error {
    managed("System.ArgumentOutOfRangeException", message)
}
fn null(message: &str) -> Error {
    managed("System.ArgumentNullException", message)
}
fn get(vm: &Runtime, value: &Value, key: u32) -> Result<Value> {
    match vm.deref(value)? {
        Value::Struct(record) => Ok(record
            .fields
            .get(&field(&record.ty, key))
            .cloned()
            .unwrap_or(Value::Null)),
        Value::Object(object) => match vm.heap.get(object)? {
            ObjectData::Instance { ty, fields } => Ok(fields
                .get(&field(ty, key))
                .or_else(|| {
                    fields
                        .iter()
                        .find(|(f, _)| f.assembly == usize::MAX && f.token == key)
                        .map(|(_, value)| value)
                })
                .cloned()
                .unwrap_or(Value::Null)),
            ObjectData::Boxed { value, .. } => get(vm, value, key),
            _ => Err(invalid("Regex managed object required")),
        },
        _ => Err(invalid("Regex managed object required")),
    }
}
fn number(vm: &Runtime, value: &Value, key: u32) -> Result<i32> {
    match get(vm, value, key)? {
        Value::Null => Ok(0),
        value => value.as_i32(),
    }
}
fn set(vm: &mut Runtime, value: &Value, key: u32, data: Value) -> Result<()> {
    if let Value::ByRef(address) = value {
        let mut current = vm.read_byref(address)?;
        if let Value::Struct(record) = &mut current {
            record.fields.insert(field(&record.ty, key), data);
            return vm.write_byref(address, current);
        }
        return set(vm, &current, key, data);
    }
    let object = value.as_object()?;
    let mut stored = vm.heap.get(object)?.clone();
    let ObjectData::Instance { ty, fields } = &mut stored else {
        return Err(invalid("Regex instance storage required"));
    };
    let destination = fields
        .keys()
        .find(|f| f.assembly == usize::MAX && f.token == key)
        .cloned()
        .unwrap_or_else(|| field(ty, key));
    fields.insert(destination, data);
    vm.heap.replace_data(object, stored)
}
fn object(vm: &mut Runtime, name: &str, fields: &[(u32, Value)]) -> Result<Value> {
    let ty = vm.builtin_type(name);
    object_type(vm, ty, fields)
}
fn object_type(vm: &mut Runtime, ty: TypeHandle, fields: &[(u32, Value)]) -> Result<Value> {
    let object = Value::Object(vm.new_object(&ty)?);
    vm.transient_roots.push(object.clone());
    for (key, value) in fields {
        set(vm, &object, *key, value.clone())?
    }
    Ok(object)
}
fn text(vm: &mut Runtime, units: &[u16]) -> Result<Value> {
    vm.heap.check_string_allocation(units.len())?;
    let mut copied = Vec::new();
    copied
        .try_reserve(units.len())
        .map_err(|_| managed("System.OutOfMemoryException", "Regex text"))?;
    copied.extend_from_slice(units);
    let value = Value::Object(vm.heap.allocate(ObjectData::String(copied))?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn text_str(vm: &mut Runtime, s: &str) -> Result<Value> {
    text(vm, &s.encode_utf16().collect::<Vec<_>>())
}
fn array(vm: &mut Runtime, element: TypeHandle, values: Vec<Value>) -> Result<Value> {
    i32::try_from(values.len()).map_err(|_| range("Regex collection too large"))?;
    let value = Value::Object(vm.make_array(element, values)?);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn values(vm: &Runtime, object: &Value) -> Result<Vec<Value>> {
    let data = get(vm, object, DATA)?;
    if matches!(data, Value::Null) {
        Ok(Vec::new())
    } else {
        vm.array_elements(&data)
    }
}
fn string_arg(vm: &Runtime, value: &Value, param: &str) -> Result<Vec<u16>> {
    if matches!(value, Value::Null) {
        return Err(null(param));
    }
    vm.string_value(value)
}
fn params(vm: &mut Runtime, e: &ExternalMethod, args: &[Value]) -> VmResult<(Vec<String>, String)> {
    let owner = vm.base_type_name(&e.owner)?;
    // Composite formatting asks an object for its virtual string value through
    // a CLR-synthesized signature. Regex captures and groups return their text.
    if owner == "System.Object" && e.name == "ToString"
        && vm.collection_internal_signature(e, args, &[], &TypeHandle::builtin(14))
    {
        return Ok((vec![], "System.String".into()));
    }
    if e.name == "GetEnumerator" && e.assembly == usize::MAX && e.method_token.is_none() {
        let expected = if owner == "System.Collections.Generic.IEnumerable`1"
            && e.owner.generic_args.len() == 1
        {
            let mut ty = vm.builtin_type("System.Collections.Generic.IEnumerator`1");
            ty.generic_args = e.owner.generic_args.clone();
            Some(ty)
        } else if owner == "System.Collections.IEnumerable" && e.owner.generic_args.is_empty() {
            Some(vm.builtin_type("System.Collections.IEnumerator"))
        } else {
            None
        };
        if let Some(expected) = expected {
            if vm.collection_internal_signature(e, args, &[], &expected) {
                return Ok((vec![], vm.type_name(&expected)?));
            }
        }
    }
    if matches!(
        owner.as_str(),
        runner::RUNNER
            | runner::FACTORY
            | runner_tables::TABLE
            | runner_tables::ITERATOR
            | runner_tables::VIEW
            | "System.Collections.IDictionary"
            | "System.Collections.IDictionaryEnumerator"
            | "System.Collections.IEnumerable"
            | "System.Collections.IEnumerator"
            | "System.Collections.ICollection"
    ) && e.assembly == usize::MAX
        && e.method_token.is_none()
        && !e.method_args.is_empty()
        && !e.signature.explicit_this
        && e.signature.calling_convention == 0
        && e.signature.sentinel.is_none()
        && e.signature.generic_arity == 0
        && e.signature.has_this
        && args.len() == e.signature.params.len() + 1
        && e.signature.params
            == (0..e.signature.params.len())
                .map(|n| TypeSig::MVar(n as u32))
                .collect::<Vec<_>>()
        && e.signature.return_type == TypeSig::MVar(e.signature.params.len() as u32)
        && e.method_args.len() == e.signature.params.len() + 1
        && e.method_args.iter().all(|ty| canonical(vm, ty))
    {
        let mut names = e
            .method_args
            .iter()
            .map(|ty| vm.type_name(ty))
            .collect::<Result<Vec<_>>>()?;
        let returned = names.pop().unwrap();
        return Ok((names, returned));
    }
    if e.signature.explicit_this
        || e.signature.calling_convention != 0
        || e.signature.sentinel.is_some()
        || e.signature.generic_arity != 0
        || !e.method_args.is_empty()
        || e.signature.params.len() + usize::from(e.signature.has_this) != args.len()
        || !e
            .signature
            .params
            .iter()
            .chain(std::iter::once(&e.signature.return_type))
            .all(|s| vm.linq_signature_type_kind(e, s, 0))
    {
        return Err(unsupported(e));
    }
    let mut result = Vec::new();
    for sig in e
        .signature
        .params
        .iter()
        .chain(std::iter::once(&e.signature.return_type))
    {
        let ty = vm.resolve_sig(e.assembly, sig, &e.owner.generic_args, &[])?;
        if !canonical(vm, &ty) {
            return Err(unsupported(e));
        }
        result.push(vm.type_name(&ty)?);
    }
    let ret = result.pop().unwrap();
    Ok((result, ret))
}
fn canonical(vm: &Runtime, ty: &TypeHandle) -> bool {
    if let Some((element, _)) = vm.array_types.get(ty) {
        return canonical(vm, element);
    }
    if let Some((element, _)) = vm.compound_elements.get(ty) {
        return canonical(vm, element);
    }
    ty.is_builtin() && ty.generic_args.iter().all(|arg| canonical(vm, arg))
}
pub(crate) fn is_value_type(name: &str) -> bool {
    matches!(name, VALUE_MATCH | VALUE_ENUM)
}
pub(crate) fn text_value(vm: &Runtime, value: &Value) -> Result<Option<Vec<u16>>> {
    let Value::Object(reference) = vm.deref(value)? else {
        return Ok(None);
    };
    let ObjectData::Boxed { ty, value } = vm.heap.get(reference)? else {
        return Ok(None);
    };
    if !ty.is_builtin() || vm.base_type_name(ty)? != OPTIONS_TYPE {
        return Ok(None);
    }
    let bits = value.as_i32()?;
    let labels = [
        (1, "IgnoreCase"),
        (2, "Multiline"),
        (4, "ExplicitCapture"),
        (8, "Compiled"),
        (16, "Singleline"),
        (32, "IgnorePatternWhitespace"),
        (64, "RightToLeft"),
        (256, "ECMAScript"),
        (512, "CultureInvariant"),
        (1024, "NonBacktracking"),
    ];
    let output = if bits == 0 {
        "None".to_owned()
    } else if bits & !1919 != 0 {
        bits.to_string()
    } else {
        labels
            .iter()
            .filter(|(bit, _)| bits & bit != 0)
            .map(|(_, label)| *label)
            .collect::<Vec<_>>()
            .join(", ")
    };
    Ok(Some(output.encode_utf16().collect()))
}
pub(crate) fn default_value(vm: &Runtime, ty: &TypeHandle) -> Result<Option<Value>> {
    Ok(is_value_type(&vm.base_type_name(ty)?)
        .then(|| Value::Struct(Box::new(StructValue::new(ty.clone())))))
}
fn record(vm: &mut Runtime, name: &str, entries: &[(u32, Value)]) -> Value {
    let ty = vm.builtin_type(name);
    let fields = entries
        .iter()
        .map(|(key, value)| (field(&ty, *key), value.clone()))
        .collect();
    Value::Struct(Box::new(StructValue { ty, fields }))
}
pub(crate) fn parents(
    vm: &mut Runtime,
    name: &str,
    ty: &TypeHandle,
) -> Vec<(&'static str, Vec<TypeHandle>)> {
    match name {
        GENERATED_ATTRIBUTE => vec![("System.Attribute", vec![])],
        interpreter::FACTORY => vec![(runner::FACTORY, vec![])],
        interpreter::RUNNER => vec![(runner::RUNNER, vec![])],
        runner_tables::TABLE => vec![
            ("System.Collections.IDictionary", vec![]),
            ("System.Collections.ICollection", vec![]),
            ("System.Collections.IEnumerable", vec![]),
            ("System.ICloneable", vec![]),
        ],
        runner_tables::VIEW => vec![
            ("System.Collections.ICollection", vec![]),
            ("System.Collections.IEnumerable", vec![]),
        ],
        runner_tables::ITERATOR => vec![
            ("System.Collections.IDictionaryEnumerator", vec![]),
            ("System.Collections.IEnumerator", vec![]),
        ],
        REGEX => vec![("System.Runtime.Serialization.ISerializable", vec![])],
        MATCH => vec![(GROUP, vec![])],
        GROUP => vec![(CAPTURE, vec![])],
        EVALUATOR => vec![("System.MulticastDelegate", vec![])],
        "System.Text.RegularExpressions.RegexParseException" => {
            vec![("System.ArgumentException", vec![])]
        }
        "System.Text.RegularExpressions.RegexMatchTimeoutException" => {
            vec![("System.TimeoutException", vec![])]
        }
        MATCHES | GROUPS | CAPTURES => {
            let item = vm.builtin_type(match name {
                MATCHES => MATCH,
                GROUPS => GROUP,
                _ => CAPTURE,
            });
            let mut parents = vec![
                ("System.Collections.IList", vec![]),
                ("System.Collections.ICollection", vec![]),
                (
                    "System.Collections.Generic.IReadOnlyList`1",
                    vec![item.clone()],
                ),
                ("System.Collections.Generic.IList`1", vec![item.clone()]),
                (
                    "System.Collections.Generic.ICollection`1",
                    vec![item.clone()],
                ),
                (
                    "System.Collections.Generic.IEnumerable`1",
                    vec![item.clone()],
                ),
            ];
            if name == GROUPS {
                parents.push((
                    "System.Collections.Generic.IReadOnlyDictionary`2",
                    vec![TypeHandle::builtin(14), item],
                ))
            }
            parents
        }
        ENUMERATOR => {
            let mut parents = vec![
                ("System.Collections.IEnumerator", vec![]),
                ("System.IDisposable", vec![]),
            ];
            if ty.generic_args.len() == 1 {
                parents.push((
                    "System.Collections.Generic.IEnumerator`1",
                    (ty.generic_args.clone()).into(),
                ))
            }
            parents
        }
        _ => Vec::new(),
    }
}
pub(crate) fn resolve_intrinsic_field(
    vm: &mut Runtime,
    owner: &TypeHandle,
    name: &str,
    assembly: usize,
    signature: &TypeSig,
    method_args: &[TypeHandle],
) -> Result<Option<FieldHandle>> {
    runner_metadata::resolve_field(vm, owner, name, assembly, signature, method_args)
}
pub(super) fn ensure_initialized(vm: &mut Runtime, ty: &TypeHandle) -> VmResult<()> {
    defaults::ensure_initialized(vm, ty)
}
fn validate_timeout_ticks(ticks: i64) -> Result<i64> {
    if ticks != -10_000 && (ticks <= 0 || ticks > (i64::from(i32::MAX) - 1) * 10_000) {
        return Err(range("matchTimeout"));
    }
    Ok(ticks)
}
fn timeout(vm: &mut Runtime, value: Option<&Value>) -> VmResult<i64> {
    if let Some(value) = value {
        Ok(validate_timeout_ticks(vm.timespan_ticks(value)?)?)
    } else {
        defaults::get(vm)
    }
}
fn create(
    vm: &mut Runtime,
    pattern: Value,
    options: i32,
    ticks: i64,
    receiver: Option<Value>,
) -> VmResult<Value> {
    let units = string_arg(vm, &pattern, "pattern")?;
    charge(vm, units.len())?;
    let mut diagnostic = None;
    let program = match engine::parse_diagnostic(&units, options, &mut diagnostic) {
        Ok(program) => program,
        Err(error) => {
            if let Some((kind, offset)) = diagnostic {
                let message = match error {
                    Error::Managed { message, .. } => message,
                    _ => unreachable!(),
                };
                let exception = exceptions::parse(vm, &units, kind, offset, &message)?;
                return Err(Trap::Exception(exception));
            }
            return Err(error.into());
        }
    };
    let culture = if options & engine::INVARIANT != 0 {
        String::new()
    } else {
        vm.globalization_current_name(false)?
    };
    let culture = text_str(vm, &culture)?;
    let instance = if let Some(value) = receiver {
        value
    } else {
        object(vm, REGEX, &[])?
    };
    runner_metadata::initialize_regex(vm, &instance, ticks)?;
    let duration = vm.time_value("System.TimeSpan", ticks, 0, 0);
    for (key, value) in [
        (PATTERN, pattern),
        (OPTIONS, Value::I32(options)),
        (TIMEOUT, duration),
        (CULTURE, culture),
    ] {
        set(vm, &instance, key, value)?;
    }
    runner_metadata::initialize_captures(vm, &instance, &program)?;
    let factory = interpreter::factory(vm, &instance)?;
    set(vm, &instance, runner_metadata::FACTORY_FIELD, factory)?;
    Ok(instance)
}
fn find(
    vm: &mut Runtime,
    regex: &Value,
    input: &[u16],
    origin: &Value,
    begin: usize,
    end: usize,
    start: usize,
    scan_start: usize,
    mode: u8,
    session: Option<&Value>,
) -> VmResult<Option<engine::Found>> {
    if start > input.len() {
        return Err(range("startat").into());
    }
    runner::find(
        vm, regex, input, origin, begin, end, start, scan_start, mode, session,
    )
}
fn checked_region(input: &[u16], start: i32, length: Option<i32>) -> Result<(usize, usize)> {
    let start = usize::try_from(start).map_err(|_| range("startat"))?;
    if start > input.len() {
        return Err(range("startat"));
    }
    if let Some(length) = length {
        let length = usize::try_from(length).map_err(|_| range("length"))?;
        let end = start
            .checked_add(length)
            .filter(|end| *end <= input.len())
            .ok_or_else(|| range("length"))?;
        Ok((start, end))
    } else {
        Ok((0, input.len()))
    }
}
fn capture(
    vm: &mut Runtime,
    name: &str,
    input: &Value,
    start: usize,
    end: usize,
    extra: &[(u32, Value)],
) -> Result<Value> {
    let mut fields = vec![
        (INPUT, input.clone()),
        (INDEX, Value::I32(start as i32)),
        (LENGTH, Value::I32((end - start) as i32)),
    ];
    fields.extend_from_slice(extra);
    object(vm, name, &fields)
}
fn collection(
    vm: &mut Runtime,
    name: &str,
    element: &str,
    items: Vec<Value>,
    owner: Value,
) -> Result<Value> {
    let ty = vm.builtin_type(element);
    let data = array(vm, ty, items)?;
    object(vm, name, &[(DATA, data), (OWNER, owner)])
}
fn match_object(
    vm: &mut Runtime,
    regex: &Value,
    input: &Value,
    begin: usize,
    end: usize,
    found: Option<engine::Found>,
) -> Result<Value> {
    let Some(found) = found else {
        return empty_match(vm);
    };
    let (names, numbers) = runner_metadata::groups(vm, regex)?;
    let success = true;
    let result = if let Some(value) = found.managed.clone() {
        value
    } else {
        object(vm, MATCH, &[])?
    };
    for (key, value) in [
        (INPUT, input.clone()),
        (INDEX, Value::I32(found.start as i32)),
        (LENGTH, Value::I32((found.end - found.start) as i32)),
        (SUCCESS, Value::I32(i32::from(success))),
        (OWNER, regex.clone()),
        (BEGIN, Value::I32(begin as i32)),
        (END, Value::I32(end as i32)),
        (NEXT, found.next.map(Value::I32).unwrap_or(Value::Null)),
    ] {
        set(vm, &result, key, value)?;
    }
    let mut groups = Vec::new();
    for (index, history) in found.captures.iter().enumerate() {
        let (start, end) = history.last().copied().unwrap_or((0, 0));
        let name = text_str(vm, names.get(index).map(String::as_str).unwrap_or(""))?;
        let group = if index == 0 {
            result.clone()
        } else {
            capture(
                vm,
                GROUP,
                input,
                start,
                end,
                &[(SUCCESS, Value::I32(i32::from(!history.is_empty())))],
            )?
        };
        set(vm, &group, NAME, name)?;
        set(
            vm,
            &group,
            NUMBER,
            Value::I32(*numbers.get(index).unwrap_or(&index) as i32),
        )?;
        let mut captures = Vec::new();
        for (i, (a, b)) in history.iter().enumerate() {
            captures.push(if i + 1 == history.len() {
                group.clone()
            } else {
                capture(vm, CAPTURE, input, *a, *b, &[])?
            });
        }
        let captures = collection(vm, CAPTURES, CAPTURE, captures, group.clone())?;
        set(vm, &group, DATA, captures)?;
        groups.push(group);
    }
    let groups = collection(vm, GROUPS, GROUP, groups, result.clone())?;
    set(vm, &result, GROUP_DATA, groups)?;
    Ok(result)
}
fn match_value(vm: &Runtime, matched: &Value) -> Result<Vec<u16>> {
    let input = get(vm, matched, INPUT)?;
    if matches!(input, Value::Null) {
        return Ok(vec![]);
    }
    let input = vm.string_value(&input)?;
    let start = number(vm, matched, INDEX)? as usize;
    let length = number(vm, matched, LENGTH)? as usize;
    let end = start
        .checked_add(length)
        .ok_or_else(|| range("Regex capture interval"))?;
    input
        .get(start..end)
        .map(|s| s.to_vec())
        .ok_or_else(|| invalid("Regex capture interval"))
}
fn continuation_start(options: i32, found: &engine::Found) -> usize {
    found
        .next
        .map(|n| n as usize)
        .unwrap_or(if options & engine::RTL != 0 {
            found.start
        } else {
            found.end
        })
}
fn next_start(
    program_options: i32,
    found: &engine::Found,
    begin: usize,
    end: usize,
) -> Option<usize> {
    let at = continuation_start(program_options, found);
    if program_options & engine::RTL != 0 {
        if found.start == found.end {
            at.checked_sub(1).filter(|p| *p >= begin)
        } else {
            Some(at)
        }
    } else if found.start == found.end {
        (at < end).then_some(at + 1)
    } else {
        Some(at)
    }
}
fn empty_match(vm: &mut Runtime) -> Result<Value> {
    let ty = vm.builtin_type(MATCH);
    let key = field(&ty, EMPTY);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    let input = text_str(vm, "")?;
    let name = text_str(vm, "0")?;
    let value = capture(
        vm,
        MATCH,
        &input,
        0,
        0,
        &[
            (SUCCESS, Value::I32(0)),
            (NAME, name),
            (NUMBER, Value::I32(0)),
        ],
    )?;
    let captures = collection(vm, CAPTURES, CAPTURE, vec![], value.clone())?;
    set(vm, &value, DATA, captures)?;
    let groups = collection(vm, GROUPS, GROUP, vec![value.clone()], value.clone())?;
    set(vm, &value, GROUP_DATA, groups)?;
    vm.statics.insert(key, value.clone());
    Ok(value)
}
fn empty_group(vm: &mut Runtime) -> Result<Value> {
    let ty = vm.builtin_type(GROUP);
    let key = field(&ty, EMPTY);
    if let Some(value) = vm.statics.get(&key) {
        return Ok(value.clone());
    }
    let input = text_str(vm, "")?;
    let name = text_str(vm, "")?;
    let value = capture(
        vm,
        GROUP,
        &input,
        0,
        0,
        &[(SUCCESS, Value::I32(0)), (NAME, name)],
    )?;
    let captures = collection(vm, CAPTURES, CAPTURE, vec![], value.clone())?;
    set(vm, &value, DATA, captures)?;
    vm.statics.insert(key, value.clone());
    Ok(value)
}
fn group_index(vm: &Runtime, items: &[Value], key: &Value) -> Result<Option<usize>> {
    match key {
        Value::I32(n) => Ok(items
            .iter()
            .position(|item| number(vm, item, NUMBER).is_ok_and(|x| x == *n))),
        Value::Null => Err(null("groupname")),
        _ => {
            let name = vm.get_string(key.as_object()?)?;
            let dense = items.iter().enumerate().all(|(i, item)| {
                get(vm, item, NAME)
                    .and_then(|v| vm.get_string(v.as_object()?))
                    .is_ok_and(|n| n == i.to_string())
            });
            Ok(items.iter().position(|item| {
                get(vm, item, NAME)
                    .and_then(|v| vm.get_string(v.as_object()?))
                    .is_ok_and(|n| n == name)
                    || dense
                        && !name.is_empty()
                        && name.bytes().all(|b| b.is_ascii_digit())
                        && name
                            .parse::<i32>()
                            .is_ok_and(|n| number(vm, item, NUMBER).is_ok_and(|x| x == n))
            }))
        }
    }
}
fn group_lookup(vm: &mut Runtime, groups: &Value, key: &Value) -> Result<Value> {
    let items = values(vm, groups)?;
    if let Some(index) = group_index(vm, &items, key)? {
        Ok(items[index].clone())
    } else {
        empty_group(vm)
    }
}
fn group_view(vm: &mut Runtime, groups: &Value) -> Result<Vec<Value>> {
    let count = values(vm, groups)?.len();
    (0..count)
        .map(|i| group_lookup(vm, groups, &Value::I32(i as i32)))
        .collect()
}
fn replacement(vm: &mut Runtime, matched: &Value, template: &[u16]) -> Result<Vec<u16>> {
    let groups = get(vm, matched, GROUP_DATA)?;
    let all = values(vm, &groups)?;
    let input = get(vm, matched, INPUT)?;
    let input = vm.string_value(&input)?;
    let begin = number(vm, matched, INDEX)? as usize;
    let end = begin + number(vm, matched, LENGTH)? as usize;
    let mut out = Vec::new();
    let mut i = 0;
    while i < template.len() {
        charge(vm, 1)?;
        if template[i] != 36 || i + 1 == template.len() {
            out.push(template[i]);
            i += 1;
            continue;
        }
        let old = i;
        i += 1;
        match template[i] {
            36 => {
                out.push(36);
                i += 1
            }
            38 => {
                out.extend_from_slice(&input[begin..end]);
                i += 1
            }
            96 => {
                out.extend_from_slice(&input[..begin]);
                i += 1
            }
            39 => {
                out.extend_from_slice(&input[end..]);
                i += 1
            }
            95 => {
                out.extend_from_slice(&input);
                i += 1
            }
            43 => {
                if let Some(last) = all.last() {
                    out.extend(match_value(vm, last)?)
                }
                i += 1
            }
            123 => {
                i += 1;
                let start = i;
                while i < template.len() && template[i] != 125 {
                    i += 1
                }
                if i < template.len() {
                    let name = String::from_utf16_lossy(&template[start..i]);
                    let exists = all.iter().any(|g| {
                        get(vm, g, NAME)
                            .and_then(|v| vm.get_string(v.as_object()?))
                            .is_ok_and(|n| n == name)
                            || name
                                .parse::<i32>()
                                .ok()
                                .is_some_and(|n| number(vm, g, NUMBER).is_ok_and(|x| x == n))
                    });
                    if exists {
                        let name = text(vm, &template[start..i])?;
                        let group = group_lookup(vm, &groups, &name)?;
                        out.extend(match_value(vm, &group)?);
                        i += 1
                    } else {
                        out.push(36);
                        i = old + 1
                    }
                } else {
                    out.push(36);
                    i = old + 1
                }
            }
            48..=57 => {
                let mut n = 0i64;
                while i < template.len() && (48..=57).contains(&template[i]) {
                    n = n
                        .saturating_mul(10)
                        .saturating_add(i64::from(template[i] - 48));
                    i += 1
                }
                if n <= i64::from(i32::MAX)
                    && all
                        .iter()
                        .any(|g| number(vm, g, NUMBER).is_ok_and(|x| x == n as i32))
                {
                    let group = group_lookup(vm, &groups, &Value::I32(n as i32))?;
                    out.extend(match_value(vm, &group)?)
                } else {
                    out.extend_from_slice(&template[old..i])
                }
            }
            _ => {
                out.push(36);
                i = old + 1
            }
        }
    }
    Ok(out)
}

pub(crate) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
) -> Option<VmResult<Option<Value>>> {
    let owner = vm.base_type_name(&e.owner).ok()?;
    if !e.owner.is_builtin() {
        return None;
    }
    if owner == PARSE_ERROR
        && !matches!(
            e.name.as_str(),
            "get_Error" | "get_Offset" | "GetObjectData"
        )
    {
        return None;
    }
    if owner == TIMEOUT_ERROR
        && !matches!(
            e.name.as_str(),
            ".ctor" | "get_Input" | "get_Pattern" | "get_MatchTimeout" | "GetObjectData"
        )
    {
        return None;
    }
    let mut actual = args
        .first()
        .filter(|_| e.signature.has_this)
        .and_then(|v| vm.value_type(v).ok())
        .and_then(|ty| vm.base_type_name(&ty).ok());
    if e.signature.has_this
        && (owner == "System.Object" && e.name == "ToString"
            || owner == "System.Runtime.Serialization.ISerializable"
            || owner.starts_with("System.Collections."))
    {
        if let Some(receiver) = args.first() {
            if let Ok(ty) = vm.value_type(receiver) {
                if !ty.is_builtin() {
                    for parent in [REGEX, runner_tables::TABLE] {
                        let parent_type = vm.builtin_type(parent);
                        if vm.type_assignable(&ty, &parent_type).unwrap_or(false) {
                            actual = Some((parent.to_string()).into());
                            break;
                        }
                    }
                }
            }
        }
    }
    let direct = matches!(
        owner.as_str(),
        REGEX
            | runner::RUNNER
            | runner::FACTORY
            | runner_tables::TABLE
            | runner_tables::VIEW
            | runner_tables::ITERATOR
            | COMPILATION_INFO
            | GENERATED_ATTRIBUTE
            | MATCH
            | GROUP
            | CAPTURE
            | MATCHES
            | GROUPS
            | CAPTURES
            | ENUMERATOR
            | VALUE_MATCH
            | VALUE_ENUM
            | PARSE_ERROR
            | TIMEOUT_ERROR
    );
    let serialization = owner == "System.Runtime.Serialization.ISerializable"
        && e.name == "GetObjectData"
        && actual
            .as_deref()
            .is_some_and(|n| matches!(n, REGEX | PARSE_ERROR | TIMEOUT_ERROR));
    let forwarding = serialization
        || !actual
            .as_deref()
            .is_some_and(|n| matches!(n, PARSE_ERROR | TIMEOUT_ERROR))
            && actual.as_deref().is_some_and(|n| {
                matches!(
                    n,
                    REGEX
                        | runner_tables::TABLE
                        | runner_tables::VIEW
                        | runner_tables::ITERATOR
                        | MATCH
                        | GROUP
                        | CAPTURE
                        | MATCHES
                        | GROUPS
                        | CAPTURES
                        | ENUMERATOR
                        | VALUE_MATCH
                        | VALUE_ENUM
                        | PARSE_ERROR
                        | TIMEOUT_ERROR
                )
            })
            && (owner == "System.Object" && e.name == "ToString"
                || owner.starts_with("System.Collections.")
                || owner == "System.IDisposable");
    if !direct && !forwarding {
        return None;
    }
    let roots = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = (|| {
        let (parameters, result) = params(vm, e, args)?;
        let p = parameters.iter().map(String::as_str).collect::<Vec<_>>();
        let target = if forwarding {
            actual.as_deref().unwrap()
        } else {
            owner.as_str()
        };
        dispatch(vm, e, args, target, &p, &result)
    })();
    let result = exceptions::annotate_argument(vm, result);
    vm.transient_roots.truncate(roots);
    Some(result)
}
fn dispatch(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    owner: &str,
    p: &[&str],
    r: &str,
) -> VmResult<Option<Value>> {
    let method = e.name.as_str();
    let instance = e.signature.has_this;
    if matches!(
        owner,
        runner_tables::TABLE | runner_tables::VIEW | runner_tables::ITERATOR
    ) {
        return runner_tables::call(vm, e, args, owner, p, r);
    }
    if owner == COMPILATION_INFO {
        return compilation_info::call(vm, e, args, p, r);
    }
    if owner == GENERATED_ATTRIBUTE {
        return generated_attribute::call(vm, e, args, p, r);
    }
    if matches!(owner, PARSE_ERROR | TIMEOUT_ERROR) {
        return exceptions::call(vm, e, args, owner, p, r);
    }
    if matches!(owner, VALUE_MATCH | VALUE_ENUM) {
        return spans::value_call(vm, e, args, owner, p, r);
    }
    if matches!(owner, runner::RUNNER | runner::FACTORY) {
        return runner::call(vm, e, args, owner, p, r);
    }
    if owner == REGEX {
        if let Some(result) = runner_metadata::call(vm, e, args, p, r) {
            return result;
        }
        if method == "CompileToAssembly"
            && !instance
            && r == "System.Void"
            && p.len() >= 2
            && p.len() <= 4
            && p[..2]
                == [
                    "System.Text.RegularExpressions.RegexCompilationInfo[]",
                    "System.Reflection.AssemblyName",
                ]
            && (p.len() == 2 || p[2] == "System.Reflection.Emit.CustomAttributeBuilder[]")
            && (p.len() < 4 || p[3] == "System.String")
        {
            return Err(managed(
                "System.PlatformNotSupportedException",
                "Regex assembly compilation is unavailable in the fixed .NET 8 profile.",
            )
            .into());
        }
        if method == "GetObjectData"
            && instance
            && r == "System.Void"
            && p == [
                "System.Runtime.Serialization.SerializationInfo",
                "System.Runtime.Serialization.StreamingContext",
            ]
        {
            return Err(managed(
                "System.PlatformNotSupportedException",
                "Regex serialization is unavailable in the fixed .NET 8 profile.",
            )
            .into());
        }
        if method == ".ctor"
            && instance
            && r == "System.Void"
            && (p == ["System.String"]
                || p == ["System.String", OPTIONS_TYPE]
                || p == ["System.String", OPTIONS_TYPE, "System.TimeSpan"])
        {
            // The two-argument constructor evaluates its default-timeout
            // initializer argument before validating pattern/options.
            let default = if p.len() == 2 {
                Some(defaults::get(vm)?)
            } else {
                None
            };
            let options = if p.len() > 1 { args[2].as_i32()? } else { 0 };
            string_arg(vm, &args[1], "pattern")?;
            engine::validate_options(options)?;
            let ticks = if let Some(ticks) = default {
                validate_timeout_ticks(ticks)?
            } else {
                timeout(vm, args.get(3))?
            };
            create(vm, args[1].clone(), options, ticks, Some(args[0].clone()))?;
            return Ok(None);
        }
        if method == "get_CacheSize" && !instance && p.is_empty() && r == "System.Int32" {
            let ty = vm.builtin_type(REGEX);
            return Ok(Some(
                vm.statics
                    .get(&field(&ty, CACHE))
                    .cloned()
                    .unwrap_or(Value::I32(15)),
            ));
        }
        if method == "set_CacheSize" && !instance && p == ["System.Int32"] && r == "System.Void" {
            let n = args[0].as_i32()?;
            if n < 0 {
                return Err(range("value").into());
            }
            let ty = vm.builtin_type(REGEX);
            vm.statics.insert(field(&ty, CACHE), Value::I32(n));
            while vm.regex_cache.entries.len() > n as usize {
                vm.regex_cache.entries.pop_front();
            }
            return Ok(None);
        }
        if instance && p.is_empty() {
            match (method, r) {
                ("ToString", "System.String") => return Ok(Some(get(vm, &args[0], PATTERN)?)),
                ("get_Options", OPTIONS_TYPE) => return Ok(Some(get(vm, &args[0], OPTIONS)?)),
                ("get_RightToLeft", "System.Boolean") => {
                    return Ok(Some(Value::I32(i32::from(
                        number(vm, &args[0], OPTIONS)? & engine::RTL != 0,
                    ))))
                }
                ("get_MatchTimeout", "System.TimeSpan") => {
                    return Ok(Some(get(vm, &args[0], TIMEOUT)?));
                }
                ("GetGroupNames", "System.String[]") => {
                    let names = runner_metadata::group_names(vm, &args[0])?;
                    return Ok(Some(array(vm, TypeHandle::builtin(14), names)?));
                }
                ("GetGroupNumbers", "System.Int32[]") => {
                    let numbers = runner_metadata::group_numbers(vm, &args[0])?;
                    return Ok(Some(array(
                        vm,
                        TypeHandle::builtin(8),
                        numbers.into_iter().map(Value::I32).collect(),
                    )?));
                }
                _ => {}
            }
        }
        if instance
            && method == "GroupNameFromNumber"
            && p == ["System.Int32"]
            && r == "System.String"
        {
            return Ok(Some(runner_metadata::group_name(
                vm,
                &args[0],
                args[1].as_i32()?,
            )?));
        }
        if instance
            && method == "GroupNumberFromName"
            && p == ["System.String"]
            && r == "System.Int32"
        {
            let n = runner_metadata::group_number(vm, &args[0], &args[1])?;
            return Ok(Some(Value::I32(n)));
        }
        if !instance
            && matches!(method, "Escape" | "Unescape")
            && p == ["System.String"]
            && r == "System.String"
        {
            let input = string_arg(vm, &args[0], "str")?;
            let output = if method == "Escape" {
                escape(&input)
            } else {
                unescape(&input)?
            };
            return Ok(Some(text(vm, &output)?));
        }
        if matches!(method, "EnumerateMatches")
            || p.first() == Some(&CHAR_SPAN) && matches!(method, "IsMatch" | "Count")
        {
            return spans::operation(vm, e, args, p, r);
        }
        if matches!(
            method,
            "Match" | "Matches" | "IsMatch" | "Count" | "Replace" | "Split"
        ) {
            return operations::regex_operation(vm, e, args, p, r);
        }
    }
    if matches!(owner, MATCH | GROUP | CAPTURE) && instance {
        if p.is_empty() {
            match (method, r) {
                ("get_Index", "System.Int32") => return Ok(Some(get(vm, &args[0], INDEX)?)),
                ("get_Length", "System.Int32") => return Ok(Some(get(vm, &args[0], LENGTH)?)),
                ("get_ValueSpan", CHAR_SPAN) => {
                    let mut ty = vm.builtin_type("System.ReadOnlySpan`1");
                    ty.generic_args = (vec![TypeHandle::builtin(3)]).into();
                    let input = get(vm, &args[0], INPUT)?;
                    let index = number(vm, &args[0], INDEX)?;
                    let length = number(vm, &args[0], LENGTH)?;
                    return Ok(Some(vm.span_from_array(&ty, input, index, Some(length))?));
                }
                ("get_Value" | "ToString", "System.String") => {
                    let data = match_value(vm, &args[0])?;
                    return Ok(Some(text(vm, &data)?));
                }
                ("get_Success", "System.Boolean") => return Ok(Some(get(vm, &args[0], SUCCESS)?)),
                ("get_Name", "System.String") => return Ok(Some(get(vm, &args[0], NAME)?)),
                ("get_Groups", GROUPS) => {
                    runner::prepare_groups(vm, &args[0])?;
                    return Ok(Some(get(vm, &args[0], GROUP_DATA)?));
                }
                ("get_Captures", CAPTURES) => {
                    let data = get(vm, &args[0], DATA)?;
                    if !matches!(data, Value::Null) {
                        return Ok(Some(data));
                    }
                    return Ok(Some(collection(
                        vm,
                        CAPTURES,
                        CAPTURE,
                        vec![],
                        args[0].clone(),
                    )?));
                }
                ("NextMatch", MATCH) => {
                    let matched = &args[0];
                    if number(vm, matched, SUCCESS)? == 0 {
                        return Ok(Some(matched.clone()));
                    }
                    let regex = get(vm, matched, OWNER)?;
                    let input = get(vm, matched, INPUT)?;
                    let units = vm.string_value(&input)?;
                    let begin = number(vm, matched, BEGIN)? as usize;
                    let end = number(vm, matched, END)? as usize;
                    let a = number(vm, matched, INDEX)? as usize;
                    let b = a + number(vm, matched, LENGTH)? as usize;
                    let prior = engine::Found {
                        start: a,
                        end: b,
                        captures: vec![],
                        managed: None,
                        next: match get(vm, matched, NEXT)? {
                            Value::I32(n) => Some(n),
                            _ => None,
                        },
                    };
                    let found = if let Some(start) =
                        next_start(number(vm, &regex, OPTIONS)?, &prior, begin, end)
                    {
                        find(
                            vm,
                            &regex,
                            &units,
                            &input,
                            begin,
                            end,
                            start,
                            continuation_start(number(vm, &regex, OPTIONS)?, &prior),
                            2,
                            None,
                        )?
                    } else {
                        None
                    };
                    return Ok(Some(match_object(vm, &regex, &input, begin, end, found)?));
                }
                _ => {}
            }
        }
        if method == "Result" && owner == MATCH && p == ["System.String"] && r == "System.String" {
            let template = string_arg(vm, &args[1], "replacement")?;
            if number(vm, &args[0], SUCCESS)? == 0 {
                return Err(managed(
                    "System.NotSupportedException",
                    "Result cannot be called on a failed Match.",
                )
                .into());
            }
            let output = replacement(vm, &args[0], &template)?;
            return Ok(Some(text(vm, &output)?));
        }
    }
    if matches!(owner, MATCH | GROUP)
        && !instance
        && method == "Synchronized"
        && p == [owner]
        && r == owner
    {
        if matches!(args[0], Value::Null) {
            return Err(null("inner").into());
        }
        return Ok(Some(args[0].clone()));
    }
    if owner == MATCH && !instance && method == "get_Empty" && p.is_empty() && r == MATCH {
        return Ok(Some(empty_match(vm)?));
    }
    if matches!(owner, MATCHES | GROUPS | CAPTURES | ENUMERATOR) {
        return operations::collection_call(vm, e, args, owner, p, r);
    }
    Err(unsupported(e))
}
fn escape(input: &[u16]) -> Vec<u16> {
    let mut output = Vec::new();
    for &c in input {
        let escaped = match c {
            10 => Some(110),
            13 => Some(114),
            9 => Some(116),
            12 => Some(102),
            _ => None,
        };
        if let Some(c) = escaped {
            output.extend([92, c])
        } else {
            if matches!(
                c,
                32 | 35 | 36 | 40 | 41 | 42 | 43 | 46 | 63 | 91 | 92 | 94 | 123 | 124
            ) {
                output.push(92)
            }
            output.push(c)
        }
    }
    output
}
fn unescape(input: &[u16]) -> Result<Vec<u16>> {
    let mut output = Vec::new();
    let mut i = 0;
    while i < input.len() {
        if input[i] != 92 {
            output.push(input[i]);
            i += 1;
            continue;
        }
        i += 1;
        if i == input.len() {
            return Err(argument("Trailing backslash."));
        }
        let c = input[i];
        i += 1;
        let value = match c {
            97 => 7,
            98 => 8,
            101 => 27,
            102 => 12,
            110 => 10,
            114 => 13,
            116 => 9,
            118 => 11,
            120 | 117 => {
                let count = if c == 120 { 2 } else { 4 };
                let mut n = 0u16;
                for _ in 0..count {
                    let x = input
                        .get(i)
                        .and_then(|x| char::from_u32(u32::from(*x)))
                        .and_then(|c| c.to_digit(16))
                        .ok_or_else(|| argument("Invalid hexadecimal escape."))?;
                    i += 1;
                    n = (n << 4) | x as u16
                }
                n
            }
            99 => {
                let c = *input
                    .get(i)
                    .ok_or_else(|| argument("Missing control character."))?;
                i += 1;
                let c = if (97..=122).contains(&c) { c - 32 } else { c };
                if !(64..=95).contains(&c) {
                    return Err(argument("Invalid control character."));
                }
                c - 64
            }
            48..=55 => {
                let mut n = c - 48;
                for _ in 0..2 {
                    if let Some(x @ 48..=55) = input.get(i) {
                        n = (n << 3) + (x - 48);
                        i += 1
                    } else {
                        break;
                    }
                }
                n & 255
            }
            c if char::from_u32(u32::from(c)).is_some_and(|c| c.is_ascii_alphanumeric()) => {
                return Err(argument("Unrecognized escape."))
            }
            c => c,
        };
        output.push(value)
    }
    Ok(output)
}

impl Runtime {
    /// Construct a BCL Regex for a native managed frontend that already ran the
    /// guest class initializer. The supplied timeout is expressed in CLR ticks.
    pub fn regex_with_timeout(
        &mut self,
        pattern: Value,
        options: i32,
        ticks: i64,
    ) -> Result<(RootedObject, i32)> {
        let build = (|| -> VmResult<_> {
            string_arg(self, &pattern, "pattern")?;
            engine::validate_options(options)?;
            let regex = create(self, pattern, options, validate_timeout_ticks(ticks)?, None)?;
            let groups = number(self, &regex, runner_metadata::CAP_SIZE)?;
            Ok((self.root(regex.as_object()?)?, groups))
        })();
        build.map_err(|trap| self.transport_error(trap))
    }

    /// Execute IsMatch(string) on a rooted BCL instance in this runtime.
    pub fn regex_is_match(&mut self, instance: &RootedObject, input: Value) -> Result<bool> {
        let regex = Value::Object(instance.object());
        let outcome = (|| -> VmResult<_> {
            let units = string_arg(self, &input, "input")?;
            let start = if number(self, &regex, OPTIONS)? & engine::RTL != 0 {
                units.len()
            } else {
                0
            };
            runner::batch(self, &regex, &input, false, |vm, session| {
                Ok(find(
                    vm,
                    &regex,
                    &units,
                    &input,
                    0,
                    units.len(),
                    start,
                    start,
                    0,
                    session,
                )?
                .is_some())
            })
        })();
        outcome.map_err(|trap| self.transport_error(trap))
    }
}
