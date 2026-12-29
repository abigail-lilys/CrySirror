//! Mutable UTF-16 StringBuilder chunks, composite formatting and compiler
//! handlers. Managed buffers, callback arguments and cursor state remain traced.
use super::*;
mod span_format;
#[cfg(test)]
mod tests;

const NAME: &str = "System.Text.StringBuilder";
const ENUM: &str = "System.Text.StringBuilder+ChunkEnumerator";
const HANDLER: &str =
    "System.Text.StringBuilder+AppendInterpolatedStringHandler";
const COMPOSITE: &str = "System.Text.CompositeFormat";
const LENGTHS: u32 = 0xfb00_0305;
const BUFFERS: u32 = 0xfb00_0306;
const ENUM_OWNER: u32 = 0xfb00_0310;
const ENUM_INDEX: u32 = 0xfb00_0311;
const HANDLER_BUILDER: u32 = 0xfb00_0320;
const HANDLER_PROVIDER: u32 = 0xfb00_0321;
const HANDLER_CUSTOM: u32 = 0xfb00_0322;
const FORMAT_TEXT: u32 = 0xfb00_0330;
const FORMAT_MINIMUM: u32 = 0xfb00_0331;
const SCOPE_DEPTH: u32 = 0xfb00_03ff;

pub(super) fn handles(name: &str) -> bool {
    matches!(name, NAME | ENUM | HANDLER | COMPOSITE)
}
pub(super) fn value_type(name: &str) -> bool {
    matches!(name, ENUM | HANDLER)
}
pub(super) fn default_value(ty: &TypeHandle) -> Value {
    Value::Struct(Box::new(StructValue {
                ty: ty.clone(),
                fields: crate::value::FieldMap::new(),
            }))
}
fn argument(vm: &mut Runtime, kind: &str, name: &str) -> Trap {
    vm.completion_parameter_error(kind, name)
}
fn range(vm: &mut Runtime, name: &str) -> Trap {
    argument(vm, "System.ArgumentOutOfRangeException", name)
}
fn null(vm: &mut Runtime, name: &str) -> Trap {
    argument(vm, "System.ArgumentNullException", name)
}
fn format_error() -> Trap {
    managed("System.FormatException",
            "Invalid composite format string or argument index").into()
}
fn work(vm: &mut Runtime, n: usize) -> Result<()> {
    vm.steps =
        vm.steps.checked_add(n as
                        u64).ok_or_else(||
                    Error::ResourceLimit("StringBuilder work overflow".into()))?;
    if vm.config.max_steps.is_some_and(|limit| vm.steps > limit) {
        return Err(Error::ResourceLimit("StringBuilder exhausted execution budget".into()));
    }
    Ok(())
}
fn scope<T>(vm: &mut Runtime,
    action: impl FnOnce(&mut Runtime) -> VmResult<T>) -> VmResult<T> {
    let owner = vm.builtin_type(NAME);
    let key = field(&owner, SCOPE_DEPTH);
    let thread = vm.thread_id;
    let previous =
        vm.thread_statics.get(&thread).and_then(|f|
                                f.get(&key)).map(Value::as_i32).transpose()?.unwrap_or(0);
    if previous < 0 || previous >= 12 {
        return Err(Error::ResourceLimit("StringBuilder/composite native callback depth exceeds 12".into()).into());
    }
    let inherited = vm.reflection_interpreted_enter()?;
    vm.thread_statics.entry(thread).or_default().insert(key.clone(),
        Value::I32(previous + 1));
    let result = action(vm);
    if previous == 0 {
        vm.thread_statics.entry(thread).or_default().remove(&key);
    } else {
        vm.thread_statics.entry(thread).or_default().insert(key,
            Value::I32(previous));
    }
    vm.reflection_interpreted_exit(inherited);
    result
}

#[derive(Clone)]
struct Chunk {
    data: Vec<u16>,
    capacity: usize,
    buffer: Option<ObjectRef>,
}
#[derive(Clone)]
struct State {
    chunks: Vec<Chunk>,
    maximum: usize,
}
impl State {
    fn length(&self) -> usize {
        self.chunks.iter().map(|c| c.data.len()).sum()
    }
    fn capacity(&self) -> usize {
        self.chunks[..self.chunks.len() -
                                    1].iter().map(|c| c.data.len()).sum::<usize>() +
            self.chunks.last().unwrap().capacity
    }
    fn text(&self) -> Vec<u16> {
        self.chunks.iter().flat_map(|c| c.data.iter().copied()).collect()
    }
    fn locate(&self, index: usize) -> (usize, usize) {
        let mut offset = 0;
        let mut selected = 0;
        for (i, c) in self.chunks.iter().enumerate() {
            if offset > index { break; }
            selected = i;
            if offset + c.data.len() > index { break; }
            offset += c.data.len();
        }
        let before =
            self.chunks[..selected].iter().map(|c|
                        c.data.len()).sum::<usize>();
        (selected, index - before)
    }
    fn append(&mut self, value: &[u16]) -> Result<()> {
        if value.is_empty() { return Ok(()); }
        let total =
            self.length().checked_add(value.len()).ok_or_else(||
                        range_error("requiredLength"))?;
        if total > i32::MAX as usize ||
                total > self.capacity() && total > self.maximum {
            return Err(range_error("requiredLength"));
        }
        let tail = self.chunks.last_mut().unwrap();
        let first = (tail.capacity - tail.data.len()).min(value.len());
        tail.data.extend_from_slice(&value[..first]);
        if first < value.len() {
            let capacity = (value.len() - first).max(self.length().min(8000));
            self.chunks.push(Chunk {
                    data: value[first..].to_vec(),
                    capacity,
                    buffer: None,
                });
        }
        Ok(())
    }
    fn make_room(&mut self, index: usize, count: usize, force: bool)
        -> Result<()> {
        if count == 0 { return Ok(()); }
        let total =
            self.length().checked_add(count).ok_or_else(||
                        range_error("requiredLength"))?;
        if total > self.maximum || total > i32::MAX as usize {
            return Err(range_error("requiredLength"));
        }
        let (at, local) = self.locate(index);
        let c = &mut self.chunks[at];
        if !force && c.data.len() <= 32 && count <= c.capacity - c.data.len()
            {
            c.data.splice(local..local, std::iter::repeat_n(0, count));
        } else {
            let mut combined = c.data.clone();
            combined.splice(local..local, std::iter::repeat_n(0, count));
            let new =
                Chunk {
                    data: combined[..count].to_vec(),
                    capacity: count.max(16),
                    buffer: None,
                };
            c.data = combined[count..].to_vec();
            self.chunks.insert(at, new);
        }
        Ok(())
    }
    fn write(&mut self, index: usize, value: &[u16]) {
        let mut at = index;
        let mut source = 0;
        for c in &mut self.chunks {
            if at >= c.data.len() { at -= c.data.len(); continue; }
            let n = (c.data.len() - at).min(value.len() - source);
            c.data[at..at + n].copy_from_slice(&value[source..source + n]);
            source += n;
            at = 0;
            if source == value.len() { break; }
        }
    }
    fn set_length(&mut self, length: usize) -> Result<()> {
        if length > self.maximum { return Err(range_error("value")); }
        let old = self.length();
        if length > old { return self.append(&vec![0;length-old]); }
        let capacity = self.capacity();
        let last_capacity = self.chunks.last().unwrap().capacity;
        let (at, local) = self.locate(length);
        if at + 1 < self.chunks.len() {
            let before =
                self.chunks[..at].iter().map(|c| c.data.len()).sum::<usize>();
            let retained =
                capacity.min((old.saturating_mul(6) / 5).max(last_capacity));
            let new_capacity =
                (retained - before).max(self.chunks[at].capacity);
            if new_capacity != self.chunks[at].capacity {
                self.chunks[at].buffer = None;
                self.chunks[at].capacity = new_capacity;
            }
            self.chunks.truncate(at + 1);
        }
        self.chunks[at].data.truncate(local);
        Ok(())
    }
    fn remove(&mut self, index: usize, count: usize) -> Result<()> {
        if count == 0 { return Ok(()); }
        if index == 0 && count == self.length() { return self.set_length(0); }
        let (start, first) = self.locate(index);
        let (end, last) = self.locate(index + count);
        if start == end {
            self.chunks[start].data.drain(first..last);
            return Ok(());
        }
        self.chunks[end].data.drain(..last);
        self.chunks[start].data.truncate(first);
        let from = if first == 0 { start } else { start + 1 };
        self.chunks.drain(from..end);
        Ok(())
    }
}

fn stored(vm: &Runtime, object: ObjectRef, token: u32)
    -> Result<Option<Value>> {
    let ObjectData::Instance { ty, fields } =
        vm.heap.get(object)? else {
            return Err(invalid("StringBuilder receiver"));
        };
    Ok(fields.get(&field(ty, token)).cloned())
}
fn ints(vm: &Runtime, value: Option<Value>) -> Result<Vec<usize>> {
    let Some(Value::Object(array)) = value else { return Ok(vec![]); };
    let ObjectData::Array { elements, .. } =
        vm.heap.get(array)? else {
            return Err(invalid("StringBuilder chunk metadata"));
        };
    elements.iter().map(|v|
                usize::try_from(v.as_i32()?).map_err(|_|
                        invalid("StringBuilder negative chunk metadata"))).collect()
}
fn read(vm: &Runtime, object: ObjectRef) -> Result<State> {
    let text = vm.string_builder_text_units(object)?.to_vec();
    let maximum =
        stored(vm, object,
                                    BUILDER_MAX_CAPACITY)?.map(|v|
                                v.as_i32()).transpose()?.unwrap_or(i32::MAX) as usize;
    let mut capacities = ints(vm, stored(vm, object, BUILDER_CHUNKS)?)?;
    if capacities.is_empty() {
        capacities.push(vm.string_builder_capacity(object)?);
    }
    let lengths = ints(vm, stored(vm, object, LENGTHS)?)?;
    let owners =
        match stored(vm, object, BUFFERS)? {
            Some(Value::Object(a)) =>
                match vm.heap.get(a)? {
                    ObjectData::Array { elements, .. } => elements.to_vec(),
                    _ => return Err(invalid("StringBuilder buffers")),
                },
            _ => vec![],
        };
    let mut offset = 0;
    let mut chunks = vec![];
    for (i, capacity) in capacities.iter().copied().enumerate() {
        let length =
            lengths.get(i).copied().unwrap_or_else(||
                    capacity.min(text.len() - offset));
        if length > capacity || offset + length > text.len() {
            return Err(invalid("StringBuilder invalid chunk extent"));
        }
        let buffer = owners.get(i).and_then(|v| v.as_object().ok());
        let data =
            if let Some(buffer) = buffer {
                let ObjectData::Array { elements, .. } =
                    vm.heap.get(buffer)? else {
                        return Err(invalid("StringBuilder chunk buffer"));
                    };
                if elements.len() != capacity {
                    return Err(invalid("StringBuilder chunk buffer capacity"));
                }
                elements.slice_vec(..length)?.into_iter().map(|v|
                                v.as_i32().map(|n| n as u16)).collect::<Result<Vec<_>>>()?
            } else { text[offset..offset + length].to_vec() };
        chunks.push(Chunk { data, capacity, buffer });
        offset += length;
    }
    if offset != text.len() {
        return Err(invalid("StringBuilder chunk lengths differ from text"));
    }
    Ok(State { chunks, maximum })
}
pub(super) fn text(vm: &Runtime, object: ObjectRef) -> Result<Vec<u16>> {
    Ok(read(vm, object)?.text())
}
fn array(vm: &mut Runtime, element: TypeHandle, elements: Vec<Value>)
    -> Result<ObjectRef> {
    vm.heap.allocate(ObjectData::Array {
            element_type: element,
            lengths: vec![elements.len()],
            lower_bounds: vec![0],
            elements: elements.into(),
        })
}
fn publish(vm: &mut Runtime, object: ObjectRef, state: &mut State)
    -> Result<()> {
    let _receiver = vm.heap.root(object)?;
    let length = state.length();
    vm.heap.check_string_allocation(length)?;
    work(vm, length.saturating_add(state.chunks.len()))?;
    let mut keep = Vec::new();
    let string = vm.string_utf16(state.text())?;
    keep.push(vm.heap.root(string)?);
    let mut buffers = vec![];
    for c in &mut state.chunks {
        let existing =
            c.buffer.filter(|a|
                    matches!(vm.heap.get(*a),Ok(ObjectData::Array{elements,..})
                        if elements.len()==c.capacity));
        let owner =
            if let Some(a) = existing {
                a
            } else {
                vm.heap.check_array_allocation_for_type(&TypeHandle::builtin(3),
                        c.capacity, 1, &Value::I32(0))?;
                let mut data = Vec::new();
                data.try_reserve_exact(c.capacity).map_err(|e|
                            Error::ResourceLimit(e.to_string()))?;
                data.resize(c.capacity, Value::I32(0));
                let a = array(vm, TypeHandle::builtin(3), data)?;
                keep.push(vm.heap.root(a)?);
                a
            };
        c.buffer = Some(owner);
        buffers.push(Value::Object(owner));
    }
    let caps =
        array(vm, TypeHandle::builtin(8),
                state.chunks.iter().map(|c|
                            Value::I32(c.capacity as i32)).collect())?;
    keep.push(vm.heap.root(caps)?);
    let lengths =
        array(vm, TypeHandle::builtin(8),
                state.chunks.iter().map(|c|
                            Value::I32(c.data.len() as i32)).collect())?;
    keep.push(vm.heap.root(lengths)?);
    let buffers = array(vm, TypeHandle::builtin(28), buffers)?;
    keep.push(vm.heap.root(buffers)?);
    for c in &state.chunks {
        let ObjectData::Array { elements, .. } =
            vm.heap.get_mut(c.buffer.unwrap())? else { unreachable!() };
        for (k, value) in c.data.iter().enumerate().take(elements.len()) {
            elements.set(k, Value::I32(*value as i32))?;
        }
    }
    let capacity = state.capacity();
    let ObjectData::Instance { ty, fields } =
        vm.heap.get_mut(object)? else {
            return Err(invalid("StringBuilder receiver"));
        };
    for (token, value) in
        [(BUILDER_TEXT, Value::Object(string)),
                (BUILDER_CAPACITY, Value::I32(capacity as i32)),
                (BUILDER_MAX_CAPACITY, Value::I32(state.maximum as i32)),
                (BUILDER_CHUNKS, Value::Object(caps)),
                (LENGTHS, Value::Object(lengths)),
                (BUFFERS, Value::Object(buffers))] {
        fields.insert(field(ty, token), value);
    }
    Ok(())
}
pub(super) fn replace_text(vm: &mut Runtime, object: ObjectRef,
    text: Vec<u16>, native: bool) -> Result<()> {
    let mut state = read(vm, object)?;
    let old = state.text();
    vm.heap.check_string_allocation(text.len())?;
    if text.len() > state.maximum {
        return Err(range_error("requiredLength"));
    }
    if native {
        let capacity = state.capacity().max(text.len());
        state.chunks = vec![Chunk{data:text,capacity,buffer:None}];
    } else if text.starts_with(&old) {
        state.append(&text[old.len()..])?;
    } else if old.starts_with(&text) {
        state.set_length(text.len())?;
    } else {
        let capacity = state.capacity().max(text.len());
        state.chunks = vec![Chunk{data:text,capacity,buffer:None}];
    }
    publish(vm, object, &mut state)
}
fn append(vm: &mut Runtime, object: ObjectRef, text: &[u16], parameter: &str)
    -> VmResult<()> {
    if text.is_empty() { return Ok(()); }
    let mut state = read(vm, object)?;
    let total =
        state.length().checked_add(text.len()).ok_or_else(||
                    range(vm, parameter))?;
    if total > i32::MAX as usize ||
            total > state.capacity() && total > state.maximum {
        return Err(range(vm, parameter));
    }
    vm.heap.check_string_allocation(total)?;
    work(vm, text.len())?;
    state.append(text)?;
    publish(vm, object, &mut state)?;
    Ok(())
}
fn string(vm: &Runtime, value: &Value) -> Result<Vec<u16>> {
    if matches!(value,Value::Null) {
        Ok(vec![])
    } else { vm.string_value(value) }
}
fn chars(vm: &Runtime, value: &Value) -> Result<Vec<u16>> {
    if matches!(value,Value::Null) { return Ok(vec![]); }
    let ObjectData::Array { element_type, lengths, lower_bounds, elements } =
        vm.heap.get(value.as_object()?)? else {
            return Err(invalid("StringBuilder requires a Char vector"));
        };
    if *element_type != TypeHandle::builtin(3) || lengths.len() != 1 ||
            lower_bounds != &[0] {
        return Err(invalid("StringBuilder requires a Char vector"));
    }
    elements.iter().map(|v| v.as_i32().map(|n| n as u16)).collect()
}
fn check_shape(vm: &mut Runtime, e: &ExternalMethod, args: &[Value],
    instance: bool) -> VmResult<Vec<String>> {
    if !e.owner.is_builtin() || !e.owner.generic_args.is_empty() ||
                                    e.signature.has_this != instance ||
                                e.signature.explicit_this ||
                            e.signature.calling_convention != 0 ||
                        e.signature.sentinel.is_some() ||
                    e.method_args.len() != e.signature.generic_arity as usize ||
                args.len() != e.signature.params.len() + usize::from(instance)
            ||
            !e.signature.params.iter().chain(std::iter::once(&e.signature.return_type)).all(|sig|
                        vm.linq_signature_type_kind(e, sig, 0)) {
        return Err(unsupported(e));
    }
    Ok(vm.external_key(e)?.parameter_types.clone())
}
pub(super) fn call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value])
    -> VmResult<Option<Value>> {
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = scope(vm, |vm| call_inner(vm, e, args));
    vm.transient_roots.truncate(mark);
    result
}
fn call_inner(vm: &mut Runtime, e: &ExternalMethod, args: &[Value])
    -> VmResult<Option<Value>> {
    let name = vm.base_type_name(&e.owner)?;
    if name == ENUM { return enumerator(vm, e, args); }
    if name == HANDLER { return handler(vm, e, args); }
    if name == COMPOSITE { return composite(vm, e, args); }
    if name != NAME { return Err(unsupported(e)); }
    let p = check_shape(vm, e, args, true)?;
    let params = p.iter().map(String::as_str).collect::<Vec<_>>();
    let p = params.as_slice();
    let object = args[0].as_object()?;
    if vm.value_type(&args[0])? != e.owner { return Err(unsupported(e)); }
    if e.name == ".ctor" { return construct(vm, e, args, p, object); }
    let returned =
        vm.resolve_sig(e.assembly, &e.signature.return_type, &[],
                &e.method_args)?;
    let expected =
        match e.name.as_str() {
            "get_Length" | "get_Capacity" | "get_MaxCapacity" |
                "EnsureCapacity" => TypeHandle::builtin(8),
            "get_Chars" => TypeHandle::builtin(3),
            "set_Length" | "set_Capacity" | "set_Chars" | "CopyTo" |
                "GetObjectData" => TypeHandle::builtin(1),
            "Equals" => TypeHandle::builtin(2),
            "ToString" => TypeHandle::builtin(14),
            "GetChunks" => vm.builtin_type(ENUM),
            _ => e.owner.clone(),
        };
    if returned != expected { return Err(unsupported(e)); }
    match e.name.as_str() {
        "Append" | "AppendLine" => append_call(vm, e, args, p, object),
        "Insert" => insert_call(vm, e, args, p, object),
        "Replace" => replace_call(vm, e, args, p, object),
        "AppendFormat" => {
            format_into(vm, e, args, Some(object))?;
            Ok(Some(Value::Object(object)))
        }
        "AppendJoin" => join(vm, e, args, p, object),
        _ => simple(vm, e, args, p, object),
    }
}

fn construct(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], p: &[&str],
    object: ObjectRef) -> VmResult<Option<Value>> {
    if e.signature.return_type != TypeSig::Void || !e.method_args.is_empty() {
        return Err(unsupported(e));
    }
    let mut maximum = i32::MAX;
    let (value, capacity) =
        match p {
            [] => (vec![], 16),
            ["System.Int32"] => (vec![], args[1].as_i32()?),
            ["System.String"] => (string(vm, &args[1])?, 16),
            ["System.String", "System.Int32"] =>
                (string(vm, &args[1])?, args[2].as_i32()?),
            ["System.Int32", "System.Int32"] => {
                maximum = args[2].as_i32()?;
                if args[1].as_i32()? > maximum {
                    return Err(range(vm, "capacity"));
                }
                if maximum < 1 { return Err(range(vm, "maxCapacity")); }
                (vec![], args[1].as_i32()?)
            }
            ["System.String", "System.Int32", "System.Int32", "System.Int32"]
                => {
                let capacity = args[4].as_i32()?;
                let start = args[2].as_i32()?;
                let count = args[3].as_i32()?;
                if capacity < 0 { return Err(range(vm, "capacity")); }
                if count < 0 { return Err(range(vm, "length")); }
                if start < 0 { return Err(range(vm, "startIndex")); }
                let value = string(vm, &args[1])?;
                if start as usize > value.len() ||
                        count as usize > value.len() - start as usize {
                    return Err(range(vm, "length"));
                }
                (value[start as
                                    usize..start as usize + count as usize].to_vec(), capacity)
            }
            _ => return Err(unsupported(e)),
        };
    if capacity < 0 || capacity > maximum {
        return Err(range(vm, "capacity"));
    }
    let capacity =
        (if capacity == 0 { 16.min(maximum) } else { capacity }) as usize;
    let capacity = capacity.max(value.len());
    let mut state =
        State {
            chunks: vec![Chunk{data:value,capacity,buffer:None}],
            maximum: maximum as usize,
        };
    publish(vm, object, &mut state)?;
    Ok(None)
}

fn append_call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value],
    p: &[&str], object: ObjectRef) -> VmResult<Option<Value>> {
    if !e.method_args.is_empty() { return Err(unsupported(e)); }
    let handler_param =
        p.iter().any(|p|
                *p ==
                    "System.Text.StringBuilder+AppendInterpolatedStringHandler&");
    if handler_param {
        if !matches!(p,["System.Text.StringBuilder+AppendInterpolatedStringHandler&"]|["System.IFormatProvider","System.Text.StringBuilder+AppendInterpolatedStringHandler&"])
            {
            return Err(unsupported(e));
        }
    } else {
        let mut parameter = "valueCount";
        let text =
            match p {
                [] if e.name == "AppendLine" => vec![],
                ["System.Char"] if e.name == "Append" => {
                    parameter = "requiredLength";
                    vec![args[1].as_i32()? as u16]
                }
                ["System.Char", "System.Int32"] if e.name == "Append" => {
                    parameter = "repeatCount";
                    let n = args[2].as_i32()?;
                    if n < 0 { return Err(range(vm, "repeatCount")); }
                    let state = read(vm, object)?;
                    let total =
                        state.length().checked_add(n as
                                        usize).ok_or_else(|| range(vm, "repeatCount"))?;
                    if total > i32::MAX as usize ||
                            total > state.capacity() && total > state.maximum {
                        return Err(range(vm, "repeatCount"));
                    }
                    vm.heap.check_string_allocation(total)?;
                    work(vm, n as usize)?;
                    vec![args[1].as_i32()? as u16;n as usize]
                }
                ["System.String"] => string(vm, &args[1])?,
                ["System.Char[]"] if e.name == "Append" =>
                    chars(vm, &args[1])?,
                ["System.String", "System.Int32", "System.Int32"] |
                    ["System.Text.StringBuilder", "System.Int32",
                    "System.Int32"] if e.name == "Append" => {
                    let start = args[2].as_i32()?;
                    let count = args[3].as_i32()?;
                    if start < 0 { return Err(range(vm, "startIndex")); }
                    if count < 0 { return Err(range(vm, "count")); }
                    if count == 0 { return Ok(Some(Value::Object(object))); }
                    if matches!(args[1],Value::Null) {
                        return Err(null(vm, "value"));
                    }
                    let source =
                        if p[0] == NAME {
                            vm.string_builder_text(args[1].as_object()?)?
                        } else { vm.string_value(&args[1])? };
                    if start as usize > source.len() ||
                            count as usize > source.len() - start as usize {
                        return Err(range(vm, "count"));
                    }
                    if p[0] == NAME && args[1].as_object()? != object {
                        parameter = "Capacity";
                        let state = read(vm, object)?;
                        if state.length() + count as usize > state.maximum {
                            return Err(range(vm, "Capacity"));
                        }
                    }
                    source[start as
                                    usize..start as usize + count as usize].to_vec()
                }
                ["System.Char[]", "System.Int32", "System.Int32"] if
                    e.name == "Append" => {
                    let start = args[2].as_i32()?;
                    let count = args[3].as_i32()?;
                    if start < 0 { return Err(range(vm, "startIndex")); }
                    if count < 0 { return Err(range(vm, "charCount")); }
                    if matches!(args[1],Value::Null) {
                        if start == 0 && count == 0 {
                            return Ok(Some(Value::Object(object)));
                        }
                        return Err(null(vm, "value"));
                    }
                    let source = chars(vm, &args[1])?;
                    if start as usize > source.len() ||
                            count as usize > source.len() - start as usize {
                        return Err(range(vm, "charCount"));
                    }
                    source[start as
                                    usize..start as usize + count as usize].to_vec()
                }
                ["System.Text.StringBuilder"] if e.name == "Append" => {
                    if matches!(args[1],Value::Null) {
                        vec![]
                    } else {
                        let source = args[1].as_object()?;
                        let text = vm.string_builder_text(source)?;
                        if source != object && !text.is_empty() {
                            parameter = "Capacity";
                            let state = read(vm, object)?;
                            if state.length() + text.len() > state.maximum {
                                return Err(range(vm, "Capacity"));
                            }
                        }
                        text
                    }
                }
                ["System.ReadOnlySpan`1[System.Char]"] if e.name == "Append"
                    => vm.span_char_text(&args[1])?,
                ["System.ReadOnlyMemory`1[System.Char]"] if e.name == "Append"
                    => {
                    let span = vm.memory_span(&args[1])?;
                    vm.span_char_text(&span)?
                }
                ["System.Char*", "System.Int32"] if e.name == "Append" => {
                    let count = args[2].as_i32()?;
                    if count < 0 { return Err(range(vm, "valueCount")); }
                    if count == 0 {
                        vec![]
                    } else {
                        vm.heap.check_string_allocation(count as usize)?;
                        work(vm, count as usize)?;
                        vm.memory_view_size(&TypeHandle::builtin(3))?;
                        let ty =
                            {
                                let mut ty = vm.builtin_type("System.ReadOnlySpan`1");
                                ty.generic_args = (vec![TypeHandle::builtin(3)]).into();
                                ty
                            };
                        let address = args[1].as_native_int()? as usize;
                        let span =
                            vm.span_view(&ty,
                                Value::ByRef(ManagedByRef::Native {
                                        address,
                                        element: TypeHandle::builtin(3).into(),
                                        read_only: true,
                                    }), 0, count);
                        vm.span_char_text(&span)?
                    }
                }
                [ty] if
                    e.name == "Append" &&
                        matches!(*ty,"System.Object"|"System.Boolean"|"System.SByte"|"System.Byte"|"System.Int16"|"System.UInt16"|"System.Int32"|"System.UInt32"|"System.Int64"|"System.UInt64"|"System.Single"|"System.Double"|"System.Decimal")
                    => {
                    let ty =
                        vm.resolve_sig(e.assembly, &e.signature.params[0], &[],
                                &[])?;
                    typed_text(vm, &args[1], &ty, None, &Value::Null, false)?
                }
                _ => return Err(unsupported(e)),
            };
        append(vm, object, &text, parameter)?;
    }
    if e.name == "AppendLine" {
        let nl: &[u16] = if crate::runtime::environment::newline(vm) == "\r\n" {
            &[13, 10]
        } else {
            &[10]
        };
        append(vm, object, nl, "valueCount")?;
    }
    Ok(Some(Value::Object(object)))
}

fn insert_call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value],
    p: &[&str], object: ObjectRef) -> VmResult<Option<Value>> {
    if p.first() != Some(&"System.Int32") || p.len() < 2 ||
            !e.method_args.is_empty() {
        return Err(unsupported(e));
    }
    let index = args[1].as_i32()?;
    // Object and numeric overloads evaluate ToString before forwarding to the
    // String overload, so callbacks can mutate the receiver before validation.
    let mut repeat = 1usize;
    let value =
        match &p[1..] {
            ["System.Object"] | ["System.Boolean"] | ["System.SByte"] |
                ["System.Byte"] | ["System.Int16"] | ["System.UInt16"] |
                ["System.Int32"] | ["System.UInt32"] | ["System.Int64"] |
                ["System.UInt64"] | ["System.Single"] | ["System.Double"] |
                ["System.Decimal"] => {
                let ty =
                    vm.resolve_sig(e.assembly, &e.signature.params[1], &[],
                            &[])?;
                typed_text(vm, &args[2], &ty, None, &Value::Null, false)?
            }
            ["System.Char"] => vec![args[2].as_i32()? as u16],
            ["System.String"] => string(vm, &args[2])?,
            ["System.String", "System.Int32"] => {
                let n = args[3].as_i32()?;
                if n < 0 { return Err(range(vm, "count")); }
                repeat = n as usize;
                string(vm, &args[2])?
            }
            ["System.Char[]"] => chars(vm, &args[2])?,
            ["System.Char[]", "System.Int32", "System.Int32"] => {
                let length = read(vm, object)?.length();
                if index < 0 || index as usize > length {
                    return Err(range(vm, "index"));
                }
                let start = args[3].as_i32()?;
                let count = args[4].as_i32()?;
                if matches!(args[2],Value::Null) {
                    if start == 0 && count == 0 {
                        return Ok(Some(Value::Object(object)));
                    }
                    return Err(null(vm, "value"));
                }
                if start < 0 { return Err(range(vm, "startIndex")); }
                if count < 0 { return Err(range(vm, "charCount")); }
                let source = chars(vm, &args[2])?;
                if start as usize > source.len() {
                    return Err(range(vm, "startIndex"));
                }
                if count as usize > source.len() - start as usize {
                    return Err(range(vm, "charCount"));
                }
                source[start as
                                usize..start as usize + count as usize].to_vec()
            }
            ["System.ReadOnlySpan`1[System.Char]"] =>
                vm.span_char_text(&args[2])?,
            _ => return Err(unsupported(e)),
        };
    let mut state = read(vm, object)?;
    if index < 0 || index as usize > state.length() {
        return Err(range(vm, "index"));
    }
    let count =
        value.len().checked_mul(repeat).ok_or_else(||
                    range(vm, "requiredLength"))?;
    if count == 0 { return Ok(Some(Value::Object(object))); }
    let total =
        state.length().checked_add(count).ok_or_else(||
                    range(vm, "requiredLength"))?;
    if total > state.maximum { return Err(range(vm, "requiredLength")); }
    vm.heap.check_string_allocation(total)?;
    work(vm, count)?;
    if count != 0 {
        state.make_room(index as usize, count, false)?;
        for n in 0..repeat {
            state.write(index as usize + n * value.len(), &value);
        }
        publish(vm, object, &mut state)?;
    }
    Ok(Some(Value::Object(object)))
}

fn simple(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], p: &[&str],
    object: ObjectRef) -> VmResult<Option<Value>> {
    if !e.method_args.is_empty() { return Err(unsupported(e)); }
    if p.is_empty() {
        match e.name.as_str() {
            "get_Length" =>
                return Ok(Some(Value::I32(vm.string_builder_text_units(object)?.len()
                                    as i32))),
            "get_Capacity" =>
                return Ok(Some(Value::I32(vm.string_builder_capacity(object)?
                                    as i32))),
            "get_MaxCapacity" =>
                return Ok(Some(stored(vm, object,
                                        BUILDER_MAX_CAPACITY)?.unwrap_or(Value::I32(i32::MAX)))),
            _ => {}
        }
    }
    work(vm, vm.string_builder_text_units(object)?.len())?;
    let mut state = read(vm, object)?;
    let length = state.length();
    match (e.name.as_str(), p) {
        ("get_Length", []) => return Ok(Some(Value::I32(length as i32))),
        ("get_Capacity", []) =>
            return Ok(Some(Value::I32(state.capacity() as i32))),
        ("get_MaxCapacity", []) =>
            return Ok(Some(Value::I32(state.maximum as i32))),
        ("ToString", []) =>
            return Ok(Some(Value::Object(vm.string_utf16(state.text())?))),
        ("ToString", ["System.Int32", "System.Int32"]) => {
            let start = args[1].as_i32()?;
            let count = args[2].as_i32()?;
            if start < 0 || start as usize > length {
                return Err(range(vm, "startIndex"));
            }
            if count < 0 || count as usize > length - start as usize {
                return Err(range(vm, "length"));
            }
            return Ok(Some(Value::Object(vm.string_utf16(state.text()[start as
                                                    usize..start as usize + count as usize].to_vec())?)));
        }
        ("get_Chars", ["System.Int32"]) => {
            let at = args[1].as_i32()?;
            if at < 0 || at as usize >= length {
                return Err(managed("System.IndexOutOfRangeException",
                                "StringBuilder index").into());
            }
            return Ok(Some(Value::I32(state.text()[at as usize] as i32)));
        }
        ("set_Chars", ["System.Int32", "System.Char"]) => {
            let at = args[1].as_i32()?;
            if at < 0 || at as usize >= length {
                return Err(range(vm, "index"));
            }
            state.write(at as usize, &[args[2].as_i32()? as u16]);
            publish(vm, object, &mut state)?;
            return Ok(None);
        }
        ("set_Capacity", ["System.Int32"]) |
            ("EnsureCapacity", ["System.Int32"]) => {
            let requested = args[1].as_i32()?;
            let parameter =
                if e.name == "set_Capacity" { "value" } else { "capacity" };
            if requested < 0 || requested as usize > state.maximum ||
                    e.name == "set_Capacity" && (requested as usize) < length {
                return Err(range(vm, parameter));
            }
            let capacity =
                if e.name == "EnsureCapacity" {
                    state.capacity().max(requested as usize)
                } else { requested as usize };
            let before = length - state.chunks.last().unwrap().data.len();
            let last = state.chunks.last_mut().unwrap();
            if last.capacity != capacity - before {
                last.capacity = capacity - before;
                last.buffer = None;
                publish(vm, object, &mut state)?;
            }
            return Ok(if e.name == "EnsureCapacity" {
                        Some(Value::I32(capacity as i32))
                    } else { None });
        }
        ("set_Length", ["System.Int32"]) => {
            let n = args[1].as_i32()?;
            if n < 0 || n as usize > state.maximum {
                return Err(range(vm, "value"));
            }
            vm.heap.check_string_allocation(n as usize)?;
            work(vm, n as usize)?;
            state.set_length(n as usize)?;
            publish(vm, object, &mut state)?;
            return Ok(None);
        }
        ("Clear", []) => {
            state.set_length(0)?;
            publish(vm, object, &mut state)?;
        }
        ("Remove", ["System.Int32", "System.Int32"]) => {
            let start = args[1].as_i32()?;
            let count = args[2].as_i32()?;
            if count < 0 { return Err(range(vm, "length")); }
            if start < 0 { return Err(range(vm, "startIndex")); }
            if start as usize > length ||
                    count as usize > length - start as usize {
                return Err(range(vm, "length"));
            }
            state.remove(start as usize, count as usize)?;
            publish(vm, object, &mut state)?;
        }
        ("Equals", ["System.Text.StringBuilder"]) => {
            let equal =
                if matches!(args[1],Value::Null) {
                    false
                } else {
                    state.text() == read(vm, args[1].as_object()?)?.text()
                };
            return Ok(Some(Value::I32(i32::from(equal))));
        }
        ("Equals", ["System.ReadOnlySpan`1[System.Char]"]) =>
            return Ok(Some(Value::I32(i32::from(state.text() ==
                                    vm.span_char_text(&args[1])?)))),
        ("GetChunks", []) => {
            let ty = vm.builtin_type(ENUM);
            return Ok(Some(Value::Struct(Box::new(StructValue {
                                    ty: ty.clone(),
                                    fields: crate::value::FieldMap::from_iter([(field(&ty, ENUM_OWNER),
                                                    Value::Object(object)),
                                                (field(&ty, ENUM_INDEX), Value::I32(-1))]),
                                }))));
        }
        ("GetObjectData",
            ["System.Runtime.Serialization.SerializationInfo",
            "System.Runtime.Serialization.StreamingContext"]) => {
            if matches!(args[1],Value::Null) { return Err(null(vm, "info")); }
            let info = args[1].as_object()?;
            for (key, n) in
                [("m_MaxCapacity", state.maximum as i32),
                        ("Capacity", state.capacity() as i32)] {
                let value =
                    vm.box_for_type(Value::I32(n), &TypeHandle::builtin(8))?;
                vm.transient_roots.push(value.clone());
                vm.serialization_info_add(info, key, value,
                        TypeHandle::builtin(8))?;
            }
            let value = Value::Object(vm.string_utf16(state.text())?);
            vm.transient_roots.push(value.clone());
            vm.serialization_info_add(info, "m_StringValue", value,
                    TypeHandle::builtin(14))?;
            let value =
                vm.box_for_type(Value::I32(0), &TypeHandle::builtin(8))?;
            vm.transient_roots.push(value.clone());
            vm.serialization_info_add(info, "m_currentThread", value,
                    TypeHandle::builtin(8))?;
            return Ok(None);
        }
        ("CopyTo", _) => return copy_to(vm, e, args, p, &state),
        _ => return Err(unsupported(e)),
    }
    Ok(Some(Value::Object(object)))
}

fn copy_to(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], p: &[&str],
    state: &State) -> VmResult<Option<Value>> {
    if !matches!(p,["System.Int32","System.Char[]","System.Int32","System.Int32"]|["System.Int32","System.Span`1[System.Char]","System.Int32"])
        {
        return Err(unsupported(e));
    }
    let source = args[1].as_i32()?;
    let (destination, start, count, available, array) =
        match p {
            ["System.Int32", "System.Char[]", "System.Int32", "System.Int32"]
                => {
                if matches!(args[2],Value::Null) {
                    return Err(null(vm, "destination"));
                }
                let data = chars(vm, &args[2])?;
                (args[2].clone(), args[3].as_i32()?, args[4].as_i32()?,
                    data.len(), true)
            }
            ["System.Int32", "System.Span`1[System.Char]", "System.Int32"] =>
                {
                let (_, _, _, length) = vm.span_parts(&args[2])?;
                (args[2].clone(), 0, args[3].as_i32()?, length as usize,
                    false)
            }
            _ => return Err(unsupported(e)),
        };
    if source < 0 { return Err(range(vm, "sourceIndex")); }
    if start < 0 { return Err(range(vm, "destinationIndex")); }
    if count < 0 { return Err(range(vm, "count")); }
    if start as usize > available ||
            count as usize > available - start as usize {
        return Err(managed("System.ArgumentException",
                        "destination too short").into());
    }
    if source as usize > state.length() {
        return Err(range(vm, "sourceIndex"));
    }
    if count as usize > state.length() - source as usize {
        return Err(managed("System.ArgumentException",
                        "source range too long").into());
    }
    let text = state.text();
    let values =
        text[source as
                                usize..source as usize +
                                count as
                                    usize].iter().map(|c|
                    Value::I32(*c as i32)).collect::<Vec<_>>();
    if array {
        let ObjectData::Array { elements, .. } =
            vm.heap.get_mut(destination.as_object()?)? else {
                unreachable!()
            };
        elements.write_range(start as usize, &values[..count as usize])?;
    } else { vm.span_write_values(&destination, 0, &values)?; }
    Ok(None)
}

fn replace_call(vm: &mut Runtime, e: &ExternalMethod, args: &[Value],
    p: &[&str], object: ObjectRef) -> VmResult<Option<Value>> {
    if !e.method_args.is_empty() ||
            !matches!(p,["System.Char","System.Char"]|["System.Char","System.Char","System.Int32","System.Int32"]|["System.String","System.String"]|["System.String","System.String","System.Int32","System.Int32"])
        {
        return Err(unsupported(e));
    }
    let mut state = read(vm, object)?;
    let original = state.text();
    let sliced = p.len() == 4;
    let (start, count) =
        if sliced {
            (args[3].as_i32()?, args[4].as_i32()?)
        } else { (0, original.len() as i32) };
    if start < 0 || start as usize > original.len() {
        return Err(range(vm, "startIndex"));
    }
    if count < 0 || count as usize > original.len() - start as usize {
        return Err(range(vm, "count"));
    }
    if matches!(p,["System.Char","System.Char"]|["System.Char","System.Char","System.Int32","System.Int32"])
        {
        let mut changed =
            original[start as
                            usize..start as usize + count as usize].to_vec();
        for c in &mut changed {
            if *c == args[1].as_i32()? as u16 {
                *c = args[2].as_i32()? as u16;
            }
        }
        state.write(start as usize, &changed);
        publish(vm, object, &mut state)?;
        return Ok(Some(Value::Object(object)));
    }
    if !matches!(p,["System.String","System.String"]|["System.String","System.String","System.Int32","System.Int32"])
        {
        return Err(unsupported(e));
    }
    if matches!(args[1],Value::Null) { return Err(null(vm, "oldValue")); }
    let old = vm.string_value(&args[1])?;
    if old.is_empty() {
        return Err(argument(vm, "System.ArgumentException", "oldValue"));
    }
    let new = string(vm, &args[2])?;
    let end = start as usize + count as usize;
    let mut at = start as usize;
    let mut groups: Vec<(usize, Vec<usize>)> = vec![];
    while at + old.len() <= end {
        work(vm, old.len().saturating_add(1))?;
        if original[at..at + old.len()] == old {
            let (chunk, _) = state.locate(at);
            if groups.last().is_none_or(|g| g.0 != chunk) {
                groups.push((chunk, vec![]));
            }
            groups.last_mut().unwrap().1.push(at);
            at += old.len();
        } else { at += 1; }
    }
    let mut adjustment = 0isize;
    for (_, positions) in groups {
        let first = positions[0];
        let last = positions.last().unwrap() + old.len();
        let mut replacement = vec![];
        let mut source = first;
        let delta =
            (new.len() as isize -
                                old.len() as
                                    isize).checked_mul(positions.len() as
                            isize).ok_or_else(|| range(vm, "requiredLength"))?;
        let total =
            state.length().checked_add_signed(delta).ok_or_else(||
                        range(vm, "requiredLength"))?;
        if total > state.maximum && delta > 0 {
            return Err(range(vm, "requiredLength"));
        }
        vm.heap.check_string_allocation(total)?;
        work(vm, total)?;
        for position in positions {
            replacement.extend_from_slice(&original[source..position]);
            replacement.extend_from_slice(&new);
            source = position + old.len();
        }
        let position =
            first.checked_add_signed(adjustment).ok_or_else(||
                        invalid("StringBuilder replacement offset"))?;
        if delta > 0 { state.make_room(position, delta as usize, true)?; }
        state.write(position, &replacement);
        if delta < 0 {
            state.remove(position + replacement.len(), delta.unsigned_abs())?;
        }
        debug_assert_eq!(replacement.len(),(last-first).checked_add_signed(delta).unwrap());
        publish(vm, object, &mut state)?;
        adjustment += delta;
    }
    Ok(Some(Value::Object(object)))
}

fn typed_text(vm: &mut Runtime, value: &Value, declared: &TypeHandle,
    format: Option<&Value>, provider: &Value, formattable: bool)
    -> VmResult<Vec<u16>> {
    let value = vm.deref(value)?;
    if matches!(value,Value::Null) { return Ok(vec![]); }
    let mut actual = declared.clone();
    let mut unboxed = value.clone();
    if let Value::Object(object) = &value {
        match vm.heap.get(*object)? {
            ObjectData::String(text) => return Ok(text.clone()),
            ObjectData::Boxed { ty, value } => {
                actual = ty.clone();
                unboxed = value.clone();
            }
            data => actual = vm.object_type_data(data),
        }
    } else if let Value::Struct(record) = &value {
        actual = record.ty.clone();
    }
    if actual == TypeHandle::builtin(2) {
        return Ok(if unboxed.as_i32()? == 0 {
                            "False"
                        } else { "True" }.encode_utf16().collect());
    }
    if actual == TypeHandle::builtin(3) {
        return Ok(vec![unboxed.as_i32()? as u16]);
    }
    let formatting =
        if formattable {
            format.cloned().unwrap_or(Value::Null)
        } else { Value::Null };
    let format_units = string(vm, &formatting)?;
    if matches!(actual.token,12|13) && actual.is_builtin() {
        let number =
            match unboxed {
                Value::F32(n) => f64::from(n),
                Value::F64(n) => n,
                _ => return Err(invalid("floating format value").into()),
            };
        let spec =
            String::from_utf16(&format_units).map_err(|_| format_error())?;
        return vm.format_float_provider(number, actual.token == 12, &spec, provider);
    }
    let enumeration = vm.enum_storage_type(&actual)?.is_some();
    let interface = vm.builtin_type("System.IFormattable");
    let supports = vm.type_assignable(&actual, &interface)?;
    if supports && (formattable || actual.is_builtin()) ||
            enumeration && formattable {
        let receiver =
            if let Value::Object(o) = value {
                if matches!(vm.heap.get(o)?,ObjectData::Boxed{..}) {
                    Value::ByRef(ManagedByRef::Boxed(o))
                } else { Value::Object(o) }
            } else { unboxed.clone() };
        let result =
            if actual.is_builtin() || enumeration {
                        let provider_type =
                            vm.builtin_type("System.IFormatProvider");
                        let owner =
                            if enumeration {
                                vm.builtin_type("System.Enum")
                            } else if actual.is_builtin() && actual.generic_args.is_empty()
                                    && vm.base_type_name(&actual)? == "System.Version" {
                                // Version implements this two-argument member
                                // explicitly. Its public ToString overloads
                                // are () and (Int32), so retain the interface
                                // owner instead of fabricating a public member.
                                interface.clone()
                            } else { actual.clone() };
                        let params =
                            if enumeration {
                                vec![TypeSig::String]
                            } else {
                                vec![TypeSig::String,TypeSig::Class(provider_type.token)]
                            };
                        let external =
                            ExternalMethod {
                                owner,
                                name: "ToString".into(),
                                signature: MethodSig {
                                    has_this: true,
                                    explicit_this: false,
                                    generic_arity: 0,
                                    params,
                                    return_type: TypeSig::String,
                                    calling_convention: 0,
                                    sentinel: None,
                                },
                                assembly: usize::MAX,
                                method_args: vec![],
                                method_token: None,
                            };
                        let mut arguments = vec![receiver,formatting];
                        if !enumeration { arguments.push(provider.clone()); }
                        vm.invoke_target(CallTarget::External(std::sync::Arc::new(external)), arguments)?
                    } else {
                        let receiver =
                            if vm.is_value_type(&actual)? &&
                                    !matches!(receiver,Value::ByRef(_)) {
                                let object =
                                    vm.heap.allocate(ObjectData::Boxed {
                                                ty: actual.clone(),
                                                value: unboxed,
                                            })?;
                                vm.transient_roots.push(Value::Object(object));
                                Value::ByRef(ManagedByRef::Boxed(object))
                            } else { receiver };
                        let provider_type =
                            vm.builtin_type("System.IFormatProvider");
                        vm.async_interface_call(receiver, interface, "ToString",
                                &[TypeHandle::builtin(14), provider_type],
                                TypeHandle::builtin(14), &[formatting, provider.clone()])?
                    }.ok_or_else(||
                        invalid("IFormattable.ToString returned void"))?;
        return string(vm, &result).map_err(Into::into);
    }
    if actual.is_builtin() && actual.token <= 28 {
        return vm.modern_text(&unboxed, &actual);
    }
    if actual.is_builtin() && enumeration {
        return vm.intrinsic_text(&value, true);
    }
    let object = vm.builtin_type("System.Object");
    let receiver =
        if vm.is_value_type(&actual)? && !matches!(value,Value::Object(_)) {
            let boxed =
                vm.heap.allocate(ObjectData::Boxed {
                            ty: actual,
                            value: unboxed,
                        })?;
            vm.transient_roots.push(Value::Object(boxed));
            Value::ByRef(ManagedByRef::Boxed(boxed))
        } else { value };
    let result =
        vm.async_interface_call(receiver, object, "ToString", &[],
                        TypeHandle::builtin(14),
                        &[])?.ok_or_else(||
                    invalid("Object.ToString returned void"))?;
    string(vm, &result).map_err(Into::into)
}

fn enumerator(vm: &mut Runtime, e: &ExternalMethod, args: &[Value])
    -> VmResult<Option<Value>> {
    let p = check_shape(vm, e, args, true)?;
    if !p.is_empty() || !e.method_args.is_empty() {
        return Err(unsupported(e));
    }
    let returned =
        vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
    let expected =
        match e.name.as_str() {
            "GetEnumerator" => e.owner.clone(),
            "MoveNext" => TypeHandle::builtin(2),
            "get_Current" => {
                let mut ty = vm.builtin_type("System.ReadOnlyMemory`1");
                ty.generic_args = (vec![TypeHandle::builtin(3)]).into();
                ty
            }
            _ => return Err(unsupported(e)),
        };
    if returned != expected { return Err(unsupported(e)); }
    let mut record = vm.modern_record(&args[0])?;
    if record.ty != e.owner { return Err(unsupported(e)); }
    if e.name == "GetEnumerator" {
        return Ok(Some(Value::Struct(Box::new(record))));
    }
    let owner =
        record.fields.get(&field(&record.ty,
                            ENUM_OWNER)).cloned().unwrap_or(Value::Null);
    let mut index =
        record.fields.get(&field(&record.ty,
                                    ENUM_INDEX)).map(Value::as_i32).transpose()?.unwrap_or(-1);
    if e.name == "MoveNext" {
        if matches!(owner,Value::Null) { return Ok(Some(Value::I32(0))); }
        let state = read(vm, owner.as_object()?)?;
        let next = index.saturating_add(1);
        if next as usize >= state.chunks.len() {
            return Ok(Some(Value::I32(0)));
        }
        index = next;
        record.fields.insert(field(&record.ty, ENUM_INDEX),
            Value::I32(index));
        vm.write_modern_value(&args[0], Value::Struct(Box::new(record)))?;
        return Ok(Some(Value::I32(i32::from((index as usize) <
                                state.chunks.len()))));
    }
    if e.name == "get_Current" {
        if matches!(owner,Value::Null) || index < 0 {
            return Err(managed("System.InvalidOperationException",
                            "unpositioned StringBuilder chunk enumerator").into());
        }
        let state = read(vm, owner.as_object()?)?;
        let chunk =
            state.chunks.get(index as
                            usize).ok_or_else(||
                        managed("System.NullReferenceException",
                            "completed StringBuilder chunk enumerator"))?;
        let memory =
            {
                let mut ty = vm.builtin_type("System.ReadOnlyMemory`1");
                ty.generic_args = (vec![TypeHandle::builtin(3)]).into();
                ty
            };
        return Ok(Some(vm.memory_from_array(&memory,
                            Value::Object(chunk.buffer.ok_or_else(||
                                            invalid("missing StringBuilder chunk buffer"))?), 0,
                            Some(chunk.data.len() as i32))?));
    }
    Err(unsupported(e))
}

fn object_argument(vm: &mut Runtime, value: Value, ty: &TypeHandle)
    -> Result<Value> {
    if matches!(value,Value::Null|Value::Object(_)) || !vm.is_value_type(ty)?
        {
        return Ok(value);
    }
    let object =
        vm.heap.allocate(ObjectData::Boxed { ty: ty.clone(), value })?;
    let value = Value::Object(object);
    vm.transient_roots.push(value.clone());
    Ok(value)
}
fn custom_formatter(vm: &mut Runtime, provider: &Value) -> VmResult<Value> {
    provider_formatter(vm, provider, true)
}
fn provider_formatter(vm: &mut Runtime, provider: &Value, checked: bool)
    -> VmResult<Value> {
    if matches!(provider,Value::Null) { return Ok(Value::Null); }
    let actual = vm.value_type(&vm.deref(provider)?)?;
    // The built-in standard providers do not offer ICustomFormatter. Managed
    // subclasses/custom providers still execute their actual virtual slot.
    if actual.is_builtin() &&
            matches!(vm.base_type_name(&actual)?.as_str(),"System.Globalization.CultureInfo"|"System.Globalization.NumberFormatInfo"|"System.Globalization.DateTimeFormatInfo")
        {
        return Ok(Value::Null);
    }
    let custom = vm.builtin_type("System.ICustomFormatter");
    let reflection =
        Value::Object(vm.reflection_object(RuntimeToken::Type(custom.clone().into()))?);
    vm.transient_roots.push(reflection.clone());
    let interface = vm.builtin_type("System.IFormatProvider");
    let ty = vm.builtin_type("System.Type");
    let result =
        vm.async_interface_call(provider.clone(), interface, "GetFormat",
                        &[ty], TypeHandle::builtin(28),
                        &[reflection])?.ok_or_else(||
                    invalid("IFormatProvider.GetFormat returned void"))?;
    if checked && !matches!(result,Value::Null) {
        let actual = vm.value_type(&result)?;
        if !vm.type_assignable(&actual, &custom)? {
            return Err(managed("System.InvalidCastException",
                            "format provider returned a non-ICustomFormatter").into());
        }
    }
    vm.transient_roots.push(result.clone());
    Ok(result)
}
fn custom_text(vm: &mut Runtime, value: Value, ty: &TypeHandle,
    format: Option<&[u16]>, provider: &Value, custom: &Value)
    -> VmResult<Option<Vec<u16>>> {
    if matches!(custom,Value::Null) { return Ok(None); }
    vm.transient_roots.push(value.clone());
    let format =
        match format {
            Some(text) => Value::Object(vm.string_utf16(text.to_vec())?),
            None => Value::Null,
        };
    vm.transient_roots.push(format.clone());
    let input = object_argument(vm, value, ty)?;
    let interface = vm.builtin_type("System.ICustomFormatter");
    let provider_type = vm.builtin_type("System.IFormatProvider");
    let result =
        vm.async_interface_call(custom.clone(), interface, "Format",
                        &[TypeHandle::builtin(14), TypeHandle::builtin(28),
                                    provider_type], TypeHandle::builtin(14),
                        &[format, input,
                                    provider.clone()])?.ok_or_else(||
                    invalid("ICustomFormatter.Format returned void"))?;
    Ok(if matches!(result,Value::Null) {
            None
        } else { Some(vm.string_value(&result)?) })
}
fn ordinary_text(vm: &mut Runtime, value: Value, ty: &TypeHandle,
    format: Option<&[u16]>, provider: &Value) -> VmResult<Vec<u16>> {
    vm.transient_roots.push(value.clone());
    let format =
        match format {
            Some(text) => Value::Object(vm.string_utf16(text.to_vec())?),
            None => Value::Null,
        };
    vm.transient_roots.push(format.clone());
    typed_text(vm, &value, ty, Some(&format), provider, true)
}
fn spaces(vm: &mut Runtime, count: usize, length: usize) -> Result<Vec<u16>> {
    let total =
        length.checked_add(count).ok_or_else(||
                    Error::ResourceLimit("formatted padding overflow".into()))?;
    vm.heap.check_string_allocation(total)?;
    work(vm, count)?;
    let mut text = Vec::new();
    text.try_reserve_exact(count).map_err(|e|
                Error::ResourceLimit(e.to_string()))?;
    text.resize(count, 32);
    Ok(text)
}
fn pad_builder(vm: &mut Runtime, builder: ObjectRef, count: usize)
    -> VmResult<()> {
    if count == 0 { return Ok(()); }
    let state = read(vm, builder)?;
    let total =
        state.length().checked_add(count).ok_or_else(||
                    range(vm, "repeatCount"))?;
    if total > i32::MAX as usize ||
            total > state.capacity() && total > state.maximum {
        return Err(range(vm, "repeatCount"));
    }
    let text = spaces(vm, count, state.length())?;
    append(vm, builder, &text, "repeatCount")
}
fn temporary_handler_text(vm: &mut Runtime, value: Value, ty: &TypeHandle,
    format: Option<&[u16]>, provider: &Value, has_custom: bool,
    capacity: usize, offset: usize) -> VmResult<Vec<u16>> {
    if has_custom {
        let custom = custom_formatter(vm, provider)?;
        return Ok(custom_text(vm, value, ty, format, provider,
                            &custom)?.unwrap_or_default());
    }
    if span_format::supported(vm, &value, ty)? {
        span_format::grow(vm, value, ty, format, provider, capacity, offset)
    } else { ordinary_text(vm, value, ty, format, provider) }
}
fn handler_value(vm: &mut Runtime, builder: ObjectRef, value: Value,
    ty: &TypeHandle, format: Option<&[u16]>, provider: &Value,
    has_custom: bool, alignment: i32) -> VmResult<()> {
    vm.transient_roots.push(value.clone());
    let initial = read(vm, builder)?.length();
    if alignment > 0 {
        let custom =
            !matches!(provider_formatter(vm,provider,false)?,Value::Null);
        let text =
            temporary_handler_text(vm, value, ty, format, provider, custom,
                    256, 0)?;
        pad_builder(vm, builder,
                (alignment as usize).saturating_sub(text.len()))?;
        append(vm, builder, &text, "valueCount")?;
    } else {
        if has_custom {
            let custom = custom_formatter(vm, provider)?;
            let text =
                custom_text(vm, value, ty, format, provider,
                            &custom)?.unwrap_or_default();
            append(vm, builder, &text, "valueCount")?;
        } else if span_format::supported(vm, &value, ty)? {
            if span_format::builder(vm, builder, value.clone(), ty, format,
                            provider)?.is_none() {
                let custom =
                    !matches!(provider_formatter(vm,provider,false)?,Value::Null);
                let text =
                    temporary_handler_text(vm, value, ty, format, provider,
                            custom, 256, 0)?;
                append(vm, builder, &text, "valueCount")?;
            }
        } else {
            let text = ordinary_text(vm, value, ty, format, provider)?;
            append(vm, builder, &text, "valueCount")?;
        }
        if alignment < 0 {
            let written = read(vm, builder)?.length().saturating_sub(initial);
            pad_builder(vm, builder,
                    (alignment.unsigned_abs() as
                                usize).saturating_sub(written))?;
        }
    }
    Ok(())
}

fn join(vm: &mut Runtime, e: &ExternalMethod, args: &[Value], p: &[&str],
    object: ObjectRef) -> VmResult<Option<Value>> {
    if p.len() != 2 || !matches!(p[0],"System.String"|"System.Char") {
        return Err(unsupported(e));
    }
    let separator =
        if p[0] == "System.Char" {
            vec![args[1].as_i32()? as u16]
        } else { string(vm, &args[1])? };
    if matches!(args[2],Value::Null) { return Err(null(vm, "values")); }
    if matches!(p[1],"System.Object[]"|"System.String[]") &&
            e.method_args.is_empty() {
        let array = args[2].as_object()?;
        let length =
            match vm.heap.get(array)? {
                ObjectData::Array { elements, .. } => elements.len(),
                _ => return Err(unsupported(e)),
            };
        for i in 0..length {
            if i > 0 { append(vm, object, &separator, "valueCount")?; }
            let value =
                match vm.heap.get(array)? {
                    ObjectData::Array { elements, .. } => elements.at(i),
                    _ => unreachable!(),
                };
            let mark = vm.transient_roots.len();
            vm.transient_roots.push(value.clone());
            let text =
                typed_text(vm, &value, &TypeHandle::builtin(28), None,
                    &Value::Null, false);
            vm.transient_roots.truncate(mark);
            append(vm, object, &text?, "valueCount")?;
        }
    } else if e.method_args.len() == 1 &&
            p[1].starts_with("System.Collections.Generic.IEnumerable`1[") {
        let element = e.method_args[0].clone();
        let enumerator = vm.linq_enumerator(args[2].clone(), &element)?;
        vm.transient_roots.push(enumerator.clone());
        let result: VmResult<()> =
            (||
                        {
                            let mut first = true;
                            while vm.linq_next(&enumerator)? {
                                if !first { append(vm, object, &separator, "valueCount")?; }
                                first = false;
                                let value = vm.linq_current(&enumerator, &element)?;
                                let mark = vm.transient_roots.len();
                                vm.transient_roots.push(value.clone());
                                let text =
                                    typed_text(vm, &value, &element, None, &Value::Null, false);
                                vm.transient_roots.truncate(mark);
                                append(vm, object, &text?, "valueCount")?;
                                work(vm, 1)?;
                            }
                            Ok(())
                        })();
        vm.linq_dispose(enumerator)?;
        result?;
    } else { return Err(unsupported(e)); }
    Ok(Some(Value::Object(object)))
}

#[derive(Clone)]
enum Segment {
    Literal(Vec<u16>),
    Item {
        index: usize,
        alignment: i32,
        format: Option<Vec<u16>>,
    },
}
fn parse_segment(text: &[u16], at: &mut usize, parsed: bool)
    -> VmResult<Option<Segment>> {
    if *at == text.len() { return Ok(None); }
    let mut literal = vec![];
    while *at < text.len() {
        let unit = text[*at];
        if matches!(unit,123|125) {
            if text.get(*at + 1) == Some(&unit) {
                literal.push(unit);
                *at += 2;
                continue;
            }
            if !literal.is_empty() {
                return Ok(Some(Segment::Literal(literal)));
            }
            if unit == 125 { return Err(format_error()); }
            break;
        }
        literal.push(unit);
        *at += 1;
    }
    if !literal.is_empty() { return Ok(Some(Segment::Literal(literal))); }
    if *at == text.len() { return Ok(None); }
    *at += 1;
    let begin = *at;
    let mut index = 0usize;
    while let Some(n) = text.get(*at).filter(|n| **n >= 48 && **n <= 57) {
        if !parsed && index >= 1_000_000 { return Err(format_error()); }
        index =
            index.checked_mul(10).and_then(|v|
                                v.checked_add((*n - 48) as
                                        usize)).filter(|v|
                            *v <= i32::MAX as usize).ok_or_else(format_error)?;
        *at += 1;
    }
    if *at == begin { return Err(format_error()); }
    while text.get(*at) == Some(&32) { *at += 1; }
    let mut alignment = 0i32;
    if text.get(*at) == Some(&44) {
        *at += 1;
        while text.get(*at) == Some(&32) { *at += 1; }
        let negative = text.get(*at) == Some(&45);
        if negative { *at += 1; }
        let begin = *at;
        while let Some(n) = text.get(*at).filter(|n| **n >= 48 && **n <= 57) {
            if !parsed && alignment >= 1_000_000 {
                return Err(format_error());
            }
            alignment =
                alignment.checked_mul(10).and_then(|v|
                                v.checked_add((*n - 48) as i32)).ok_or_else(format_error)?;
            *at += 1;
        }
        if *at == begin { return Err(format_error()); }
        if negative { alignment = -alignment; }
        while text.get(*at) == Some(&32) { *at += 1; }
    }
    let mut format = None;
    if text.get(*at) == Some(&58) {
        *at += 1;
        let begin = *at;
        while *at < text.len() && text[*at] != 125 {
            if text[*at] == 123 { return Err(format_error()); }
            *at += 1;
        }
        if begin < *at { format = Some(text[begin..*at].to_vec()); }
    }
    if text.get(*at) != Some(&125) { return Err(format_error()); }
    *at += 1;
    Ok(Some(Segment::Item { index, alignment, format }))
}
fn parse_all(text: &[u16]) -> VmResult<(Vec<Segment>, usize)> {
    let mut at = 0;
    let mut segments = vec![];
    let mut minimum = 0;
    while let Some(segment) = parse_segment(text, &mut at, true)? {
        if let Segment::Item { index, .. } = &segment {
            minimum =
                minimum.max((*index as i32).wrapping_add(1).max(0) as usize);
        }
        segments.push(segment);
    }
    Ok((segments, minimum))
}

fn composite(vm: &mut Runtime, e: &ExternalMethod, args: &[Value])
    -> VmResult<Option<Value>> {
    let p = check_shape(vm, e, args, e.name != "Parse")?;
    if !e.method_args.is_empty() { return Err(unsupported(e)); }
    let returned =
        vm.resolve_sig(e.assembly, &e.signature.return_type, &[], &[])?;
    if e.name == "Parse" && p == ["System.String"] && returned == e.owner {
        if matches!(args[0],Value::Null) { return Err(null(vm, "format")); }
        let text = vm.string_value(&args[0])?;
        work(vm, text.len())?;
        let (_, minimum) = parse_all(&text)?;
        let ty = vm.builtin_type(COMPOSITE);
        let object =
            vm.heap.allocate(ObjectData::Instance {
                        ty: ty.clone(),
                        fields: crate::value::FieldMap::from_iter([(field(&ty, FORMAT_TEXT),
                                        args[0].clone()),
                                    (field(&ty, FORMAT_MINIMUM), Value::I32(minimum as i32))]),
                    })?;
        return Ok(Some(Value::Object(object)));
    }
    if e.name == "Parse" || !p.is_empty() { return Err(unsupported(e)); }
    let object = args[0].as_object()?;
    if vm.value_type(&args[0])? != e.owner { return Err(unsupported(e)); }
    match e.name.as_str() {
        "get_Format" if returned == TypeHandle::builtin(14) =>
            Ok(stored(vm, object, FORMAT_TEXT)?),
        "get_MinimumArgumentCount" if returned == TypeHandle::builtin(8) =>
            Ok(stored(vm, object, FORMAT_MINIMUM)?),
        _ => Err(unsupported(e)),
    }
}

enum Arguments {
    Values(Vec<(Value, TypeHandle)>),
    Array(ObjectRef),
    Span(Value),
}
impl Arguments {
    fn len(&self, vm: &Runtime) -> Result<usize> {
        match self {
            Self::Values(v) => Ok(v.len()),
            Self::Array(o) =>
                match vm.heap.get(*o)? {
                    ObjectData::Array { elements, .. } => Ok(elements.len()),
                    _ => Err(invalid("format arguments")),
                },
            Self::Span(s) => Ok(vm.span_parts(s)?.3 as usize),
        }
    }
    fn get(&self, vm: &Runtime, index: usize) -> Result<(Value, TypeHandle)> {
        match self {
            Self::Values(v) =>
                v.get(index).cloned().ok_or_else(||
                        invalid("format argument index")),
            Self::Array(o) =>
                match vm.heap.get(*o)? {
                    ObjectData::Array { elements, .. } =>
                        Ok((elements.at(index), TypeHandle::builtin(28))),
                    _ => Err(invalid("format arguments")),
                },
            Self::Span(s) =>
                Ok((vm.read_byref(&vm.span_element_address(s,
                                            index as i32)?)?, TypeHandle::builtin(28))),
        }
    }
}
fn emit(vm: &mut Runtime, builder: Option<ObjectRef>, output: &mut Vec<u16>,
    text: &[u16]) -> VmResult<()> {
    if let Some(object) = builder {
        return append(vm, object, text, "valueCount");
    }
    let total =
        output.len().checked_add(text.len()).ok_or_else(||
                    Error::ResourceLimit("formatted text length overflow".into()))?;
    vm.heap.check_string_allocation(total)?;
    work(vm, text.len())?;
    output.try_reserve(text.len()).map_err(|e|
                Error::ResourceLimit(e.to_string()))?;
    output.extend_from_slice(text);
    Ok(())
}
fn format_into(vm: &mut Runtime, e: &ExternalMethod, args: &[Value],
    builder: Option<ObjectRef>) -> VmResult<Value> {
    let p = check_shape(vm, e, args, builder.is_some())?;
    let offset = usize::from(builder.is_some());
    let has_provider =
        p.first().is_some_and(|p| p == "System.IFormatProvider");
    let fi = usize::from(has_provider);
    if p.len() < fi + 2 || !matches!(p[fi].as_str(),"System.String"|COMPOSITE)
        {
        return Err(unsupported(e));
    }
    let tail = &p[fi + 1..];
    let valid =
        if p[fi] == COMPOSITE {
            has_provider &&
                if e.method_args.is_empty() {
                    tail == ["System.Object[]"] ||
                        tail == ["System.ReadOnlySpan`1[System.Object]"]
                } else {
                    (1..=3).contains(&e.method_args.len()) &&
                            tail.len() == e.method_args.len() &&
                        e.signature.params[fi +
                                                1..].iter().enumerate().all(|(i, p)|
                                *p == TypeSig::MVar(i as u32))
                }
        } else {
            e.method_args.is_empty() &&
                (tail == ["System.Object[]"] ||
                        (1..=3).contains(&tail.len()) &&
                            tail.iter().all(|p| p == "System.Object"))
        };
    if !valid { return Err(unsupported(e)); }
    if builder.is_none() &&
            (e.owner != TypeHandle::builtin(14) || e.name != "Format" ||
                    e.signature.return_type != TypeSig::String) {
        return Err(unsupported(e));
    }
    let provider =
        if has_provider { args[offset].clone() } else { Value::Null };
    let format_value = &args[offset + fi];
    if matches!(format_value,Value::Null) { return Err(null(vm, "format")); }
    let format =
        if p[fi] == COMPOSITE {
            stored(vm, format_value.as_object()?,
                            FORMAT_TEXT)?.ok_or_else(||
                        invalid("CompositeFormat has no source"))?
        } else { format_value.clone() };
    let text = vm.string_value(&format)?;
    work(vm, text.len())?;
    let values =
        if p.len() == fi + 2 && p[fi + 1] == "System.Object[]" {
            if matches!(args[offset+fi+1],Value::Null) {
                return Err(null(vm, "args"));
            }
            Arguments::Array(args[offset + fi + 1].as_object()?)
        } else if p.len() == fi + 2 &&
                p[fi + 1] == "System.ReadOnlySpan`1[System.Object]" {
            Arguments::Span(args[offset + fi + 1].clone())
        } else {
            let mut values = vec![];
            for i in fi + 1..p.len() {
                let ty =
                    vm.resolve_sig(e.assembly, &e.signature.params[i], &[],
                            &e.method_args)?;
                values.push((args[offset + i].clone(), ty));
            }
            Arguments::Values(values)
        };
    let count = values.len(vm)?;
    let cached =
        if p[fi] == COMPOSITE {
            let (parsed, minimum) = parse_all(&text)?;
            if minimum > count { return Err(format_error()); }
            Some(parsed)
        } else { None };
    // The parsed-format entry point passes the first three arguments by value;
    // later object-array/span entries stay live across formatter callbacks.
    let mut first = vec![];
    if cached.is_some() {
        for i in 0..count.min(3) {
            let item = values.get(vm, i)?;
            vm.transient_roots.push(item.0.clone());
            first.push(item);
        }
    }
    let custom =
        if cached.is_some() {
            provider_formatter(vm, &provider, false)?
        } else { custom_formatter(vm, &provider)? };
    let has_custom = !matches!(custom,Value::Null);
    let mut output = vec![];
    let mut output_capacity = 256usize;
    let mut at = 0;
    let mut ci = 0;
    loop {
        let segment =
            if let Some(cached) = &cached {
                let s = cached.get(ci).cloned();
                ci += 1;
                s
            } else { parse_segment(&text, &mut at, false)? };
        let Some(segment) = segment else { break; };
        match segment {
            Segment::Literal(literal) =>
                emit(vm, builder, &mut output, &literal)?,
            Segment::Item { index, alignment, format } => {
                if index >= count { return Err(format_error()); }
                let (value, ty) =
                    if cached.is_some() && index < 3 {
                        first[index].clone()
                    } else { values.get(vm, index)? };
                let mark = vm.transient_roots.len();
                vm.transient_roots.push(value.clone());
                let result: VmResult<()> =
                    (||
                                {
                                    if cached.is_some() {
                                        if let Some(object) = builder {
                                            return handler_value(vm, object, value, &ty,
                                                    format.as_deref(), &provider, has_custom, alignment);
                                        }
                                        let item =
                                            temporary_handler_text(vm, value, &ty, format.as_deref(),
                                                    &provider, has_custom, output_capacity, output.len())?;
                                        let padding =
                                            (alignment.unsigned_abs() as
                                                        usize).saturating_sub(item.len());
                                        if alignment > 0 {
                                            let text = spaces(vm, padding, output.len())?;
                                            emit(vm, builder, &mut output, &text)?;
                                        }
                                        emit(vm, builder, &mut output, &item)?;
                                        if alignment < 0 {
                                            let text = spaces(vm, padding, output.len())?;
                                            emit(vm, builder, &mut output, &text)?;
                                        }
                                        return Ok(());
                                    }
                                    let mut item =
                                        custom_text(vm, value.clone(), &ty, format.as_deref(),
                                                &provider, &custom)?;
                                    if item.is_none() && alignment <= 0 &&
                                            span_format::supported(vm, &value, &ty)? {
                                        if let Some(object) = builder {
                                            if let Some(written) =
                                                    span_format::builder(vm, object, value.clone(), &ty,
                                                            format.as_deref(), &provider)? {
                                                if alignment < 0 {
                                                    pad_builder(vm, object,
                                                            (alignment.unsigned_abs() as
                                                                        usize).saturating_sub(written))?;
                                                }
                                                return Ok(());
                                            }
                                        } else {
                                            item =
                                                span_format::temporary(vm, value.clone(), &ty,
                                                        format.as_deref(), &provider, output_capacity,
                                                        output.len())?;
                                        }
                                    }
                                    let item =
                                        match item {
                                            Some(item) => item,
                                            None =>
                                                ordinary_text(vm, value, &ty, format.as_deref(),
                                                        &provider)?,
                                        };
                                    let padding =
                                        (alignment.unsigned_abs() as
                                                    usize).saturating_sub(item.len());
                                    if alignment > 0 {
                                        if let Some(object) = builder {
                                            pad_builder(vm, object, padding)?;
                                        } else {
                                            let text = spaces(vm, padding, output.len())?;
                                            emit(vm, None, &mut output, &text)?;
                                        }
                                    }
                                    emit(vm, builder, &mut output, &item)?;
                                    if alignment < 0 {
                                        if let Some(object) = builder {
                                            pad_builder(vm, object, padding)?;
                                        } else {
                                            let text = spaces(vm, padding, output.len())?;
                                            emit(vm, None, &mut output, &text)?;
                                        }
                                    }
                                    Ok(())
                                })();
                vm.transient_roots.truncate(mark);
                result?;
            }
        }
        if output.len() > output_capacity {
            output_capacity =
                output.len().checked_next_power_of_two().ok_or_else(||
                            Error::ResourceLimit("format temporary capacity overflow".into()))?;
        }
    }
    Ok(if let Some(object) = builder {
            Value::Object(object)
        } else { Value::Object(vm.string_utf16(output)?) })
}

pub(super) fn format_call(vm: &mut Runtime, e: &ExternalMethod,
    args: &[Value]) -> VmResult<Option<Value>> {
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend_from_slice(args);
    let result = scope(vm, |vm| format_into(vm, e, args, None).map(Some));
    vm.transient_roots.truncate(mark);
    result
}

fn handler(vm: &mut Runtime, e: &ExternalMethod, args: &[Value])
    -> VmResult<Option<Value>> {
    let p = check_shape(vm, e, args, true)?;
    if e.signature.return_type != TypeSig::Void {
        return Err(unsupported(e));
    }
    if e.name == ".ctor" {
        if !e.method_args.is_empty() ||
                p != ["System.Int32", "System.Int32", NAME] &&
                    p !=
                        ["System.Int32", "System.Int32", NAME,
                                "System.IFormatProvider"] {
            return Err(unsupported(e));
        }
        let provider =
            if args.len() == 5 { args[4].clone() } else { Value::Null };
        let custom =
            !matches!(provider_formatter(vm,&provider,false)?,Value::Null);
        let ty = e.owner.clone();
        let value =
            Value::Struct(Box::new(StructValue {
                        ty: ty.clone(),
                        fields: crate::value::FieldMap::from_iter([(field(&ty, HANDLER_BUILDER),
                                        args[3].clone()), (field(&ty, HANDLER_PROVIDER), provider),
                                    (field(&ty, HANDLER_CUSTOM),
                                        Value::I32(i32::from(custom)))]),
                    }));
        vm.write_modern_value(&args[0], value)?;
        return Ok(None);
    }
    if !matches!(e.name.as_str(),"AppendLiteral"|"AppendFormatted") ||
                e.name == "AppendLiteral" &&
                    (p != ["System.String"] || !e.method_args.is_empty()) ||
            e.name == "AppendFormatted" && (p.is_empty() || p.len() > 3) {
        return Err(unsupported(e));
    }
    let record = vm.modern_record(&args[0])?;
    if record.ty != e.owner { return Err(unsupported(e)); }
    let receiver =
        record.fields.get(&field(&record.ty,
                            HANDLER_BUILDER)).cloned().unwrap_or(Value::Null);
    if matches!(receiver,Value::Null) {
        return Err(managed("System.NullReferenceException",
                        "default StringBuilder append handler").into());
    }
    let builder = receiver.as_object()?;
    let provider =
        record.fields.get(&field(&record.ty,
                            HANDLER_PROVIDER)).cloned().unwrap_or(Value::Null);
    let has_custom =
        record.fields.get(&field(&record.ty,
                                        HANDLER_CUSTOM)).map(Value::as_i32).transpose()?.unwrap_or(0)
            != 0;
    if e.name == "AppendLiteral" && p == ["System.String"] &&
            e.method_args.is_empty() {
        append(vm, builder, &string(vm, &args[1])?, "valueCount")?;
        return Ok(None);
    }
    if e.name != "AppendFormatted" || p.is_empty() || p.len() > 3 {
        return Err(unsupported(e));
    }
    let generic =
        e.method_args.len() == 1 && e.signature.params[0] == TypeSig::MVar(0);
    let span = p[0] == "System.ReadOnlySpan`1[System.Char]";
    if generic {
        if !matches!(p[1..].iter().map(String::as_str).collect::<Vec<_>>().as_slice(),[]|["System.Int32"]|["System.String"]|["System.Int32","System.String"])
            {
            return Err(unsupported(e));
        }
    } else if !e.method_args.is_empty() ||
            !matches!(p.iter().map(String::as_str).collect::<Vec<_>>().as_slice(),["System.String"]|["System.String","System.Int32","System.String"]|["System.Object","System.Int32","System.String"]|["System.ReadOnlySpan`1[System.Char]"]|["System.ReadOnlySpan`1[System.Char]","System.Int32","System.String"])
        {
        return Err(unsupported(e));
    }
    let mut alignment = 0;
    let mut format = None;
    for i in 1..p.len() {
        match p[i].as_str() {
            "System.Int32" => alignment = args[i + 1].as_i32()?,
            "System.String" =>
                if !matches!(args[i+1],Value::Null) {
                    format = Some(vm.string_value(&args[i + 1])?);
                },
            _ => return Err(unsupported(e)),
        }
    }
    if span {
        let text = vm.span_char_text(&args[1])?;
        if alignment > 0 {
            pad_builder(vm, builder,
                    (alignment as usize).saturating_sub(text.len()))?;
        }
        append(vm, builder, &text, "valueCount")?;
        if alignment < 0 {
            pad_builder(vm, builder,
                    (alignment.unsigned_abs() as
                                usize).saturating_sub(text.len()))?;
        }
    } else {
        let ty =
            vm.resolve_sig(e.assembly, &e.signature.params[0], &[],
                    &e.method_args)?;
        handler_value(vm, builder, args[1].clone(), &ty, format.as_deref(),
                &provider, has_custom, alignment)?;
    }
    Ok(None)
}
