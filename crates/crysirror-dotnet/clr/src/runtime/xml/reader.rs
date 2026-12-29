use super::*;
fn reader(vm: &mut Runtime, source: Value, settings: Value, kind: i32) -> Result<Value> {
    let name_table = if matches!(get(vm, &settings, NAME_TABLE)?, Value::Null) {
        let data = array(vm, vec![])?;
        object(vm, "System.Xml.NameTable", &[(DATA, data)])?
    } else {
        get(vm, &settings, NAME_TABLE)?
    };
    object(
        vm,
        READER_IMPL,
        &[
            (SOURCE, source),
            (SETTINGS, settings),
            (STATE, Value::I32(0)),
            (POSITION, Value::I32(-1)),
            (ATTRIBUTE, Value::I32(-1)),
            (ATTRIBUTE_TEXT, Value::I32(0)),
            (ENDPOINT_KIND, Value::I32(kind)),
            (NAME_TABLE, name_table),
            (PARSER_LINE, Value::I32(1)),
            (PARSER_COLUMN, Value::I32(1)),
        ],
    )
}
fn atom(vm: &mut Runtime, table: &Value, value: &str) -> Result<Value> {
    let mut entries = values(vm, &get(vm, table, DATA)?)?;
    work(vm, entries.len())?;
    for e in &entries {
        if text(vm, e)? == value {
            return Ok(e.clone());
        }
    }
    let v = string(vm, value)?;
    entries.push(v.clone());
    let a = array(vm, entries)?;
    set(vm, table, DATA, a)?;
    Ok(v)
}
fn node(vm: &mut Runtime, n: parser::Node, table: &Value) -> Result<Value> {
    let name = atom(vm, table, &n.name)?;
    let local = atom(vm, table, &n.local)?;
    let prefix = atom(vm, table, &n.prefix)?;
    let ns = atom(vm, table, &n.ns)?;
    let value = string(vm, &n.value)?;
    let language = string(vm, &n.language)?;
    let mut attrs = Vec::new();
    for a in n.attributes {
        let name = atom(vm, table, &a.name)?;
        let local = atom(vm, table, &a.local)?;
        let prefix = atom(vm, table, &a.prefix)?;
        let ns = atom(vm, table, &a.ns)?;
        let value = string(vm, &a.value)?;
        attrs.push(object(
            vm,
            "System.Object",
            &[
                (NAME, name),
                (LOCAL, local),
                (PREFIX, prefix),
                (NAMESPACE, ns),
                (TEXT, value),
                (LINE, Value::I32(a.line as i32)),
                (COLUMN, Value::I32(a.column as i32)),
                (VALUE_LINE, Value::I32(a.value_line as i32)),
                (VALUE_COLUMN, Value::I32(a.value_column as i32)),
                (QUOTE, Value::I32(a.quote as i32)),
            ],
        )?);
    }
    let attrs = array(vm, attrs)?;
    let mut spaces = Vec::new();
    for (k, v) in n.namespaces {
        spaces.push(atom(vm, table, &k)?);
        spaces.push(atom(vm, table, &v)?);
    }
    let spaces = array(vm, spaces)?;
    object(
        vm,
        "System.Object",
        &[
            (KIND, Value::I32(n.kind)),
            (NAME, name),
            (LOCAL, local),
            (PREFIX, prefix),
            (NAMESPACE, ns),
            (TEXT, value),
            (DEPTH, Value::I32(n.depth as i32)),
            (EMPTY, Value::I32(n.empty as i32)),
            (ATTRIBUTES, attrs),
            (NAMESPACES, spaces),
            (LINE, Value::I32(n.line as i32)),
            (COLUMN, Value::I32(n.column as i32)),
            (SPACE, Value::I32(n.space)),
            (LANGUAGE, language),
        ],
    )
}
fn context(vm: &Runtime, r: &Value) -> Result<parser::State> {
    let mut stack = Vec::new();
    for frame in values(vm, &get(vm, r, STACK)?)? {
        let mut namespaces = std::collections::BTreeMap::new();
        for pair in values(vm, &get(vm, &frame, NAMESPACES)?)?.chunks_exact(2) {
            namespaces.insert(text(vm, &pair[0])?, text(vm, &pair[1])?);
        }
        stack.push(parser::Frame {
            name: text(vm, &get(vm, &frame, NAME)?)?,
            ns: text(vm, &get(vm, &frame, NAMESPACE)?)?,
            namespaces,
            space: int(vm, &frame, SPACE)?,
            language: text(vm, &get(vm, &frame, LANGUAGE)?)?,
        });
    }
    Ok(parser::State {
        stack,
        root: int(vm, r, PARSER_ROOT)? != 0,
        offset: number(vm, r, PARSER_OFFSET)? as u64,
        line: int(vm, r, PARSER_LINE)? as usize,
        column: int(vm, r, PARSER_COLUMN)? as usize,
        cr: int(vm, r, PARSER_CR)? != 0,
    })
}
fn save_context(
    vm: &mut Runtime,
    r: &Value,
    state: &parser::State,
    added: Option<&Value>,
) -> Result<()> {
    let mut frames = values(vm, &get(vm, r, STACK)?)?;
    if frames.len() != state.stack.len() {
        if frames.len() < state.stack.len() {
            frames.push(
                added
                    .ok_or_else(|| invalid("Missing XML element frame"))?
                    .clone(),
            );
        } else {
            frames.truncate(state.stack.len());
        }
        let stack = array(vm, frames)?;
        set(vm, r, STACK, stack)?;
    }
    set(vm, r, PARSER_ROOT, Value::I32(state.root as i32))?;
    set(vm, r, PARSER_OFFSET, Value::I64(state.offset as i64))?;
    set(vm, r, PARSER_LINE, Value::I32(state.line as i32))?;
    set(vm, r, PARSER_COLUMN, Value::I32(state.column as i32))?;
    set(vm, r, PARSER_CR, Value::I32(state.cr as i32))
}
fn options(vm: &Runtime, r: &Value) -> Result<parser::Options> {
    let settings = get(vm, r, SETTINGS)?;
    Ok(parser::Options {
        fragment: int(vm, &settings, CONFORMANCE)? == 1,
        ignore_whitespace: int(vm, &settings, IGNORE_WHITESPACE)? != 0,
        ignore_comments: int(vm, &settings, IGNORE_COMMENTS)? != 0,
        ignore_pi: int(vm, &settings, IGNORE_PI)? != 0,
        dtd: int(vm, &settings, DTD)?,
    })
}
pub(super) fn underlying(vm: &Runtime, r: &Value) -> Result<Option<Value>> {
    if !matches!(int(vm, r, STATE)?, 1 | 2) {
        return Ok(None);
    }
    let node = get(vm, r, DATA)?;
    Ok((!matches!(node, Value::Null)).then_some(node))
}
fn current(vm: &Runtime, r: &Value) -> Result<Option<Value>> {
    let Some(node) = underlying(vm, r)? else {
        return Ok(None);
    };
    let attr = int(vm, r, ATTRIBUTE)?;
    if attr < 0 {
        Ok(Some(node))
    } else {
        Ok(values(vm, &get(vm, &node, ATTRIBUTES)?)?
            .get(attr as usize)
            .cloned())
    }
}
pub(super) fn kind(vm: &Runtime, r: &Value) -> Result<i32> {
    let Some(n) = underlying(vm, r)? else {
        return Ok(0);
    };
    if int(vm, r, ATTRIBUTE)? >= 0 {
        Ok(if int(vm, r, ATTRIBUTE_TEXT)? != 0 {
            3
        } else {
            2
        })
    } else {
        int(vm, &n, KIND)
    }
}
fn property_text(vm: &mut Runtime, r: &Value, key: u32) -> VmResult<Value> {
    if key == TEXT {
        finish_value(vm, r)?;
    }
    if int(vm, r, ATTRIBUTE_TEXT)? != 0 && matches!(key, NAME | LOCAL | PREFIX | NAMESPACE) {
        return Ok(string(vm, "")?);
    }
    if key == TEXT && int(vm, r, VALUE_POSITION)? > 0 {
        return Ok(units(vm, value_units(vm, r)?)?);
    }
    Ok(match current(vm, r)? {
        Some(n) => get(vm, &n, key),
        None => string(vm, ""),
    }?)
}
fn value_units(vm: &Runtime, r: &Value) -> Result<Vec<u16>> {
    let Some(node) = current(vm, r)? else {
        return Ok(Vec::new());
    };
    let value = vm.string_value(&get(vm, &node, TEXT)?)?;
    let offset = (int(vm, r, VALUE_POSITION)? as usize).min(value.len());
    Ok(value[offset..].to_vec())
}
pub(super) fn value_text(vm: &Runtime, r: &Value) -> Result<String> {
    String::from_utf16(&value_units(vm, r)?).map_err(|_| xml_error("Invalid XML character value."))
}
fn commit_value_cursor(vm: &mut Runtime, r: &Value) -> Result<()> {
    if int(vm, r, VALUE_POSITION)? > 0 {
        if let Some(node) = current(vm, r)? {
            let value = units(vm, value_units(vm, r)?)?;
            set(vm, &node, TEXT, value)?;
        }
    }
    reset_value(vm, r)
}
fn reset_value(vm: &mut Runtime, r: &Value) -> Result<()> {
    set(vm, r, VALUE_POSITION, Value::I32(0))?;
    set(vm, r, CHUNK_FAILED, Value::I32(0))
}
/// Finish or extend the one current text value. ReadValueChunk can discard
/// completed portions, so arbitrarily many source blocks need not form a string.
fn more_value(vm: &mut Runtime, r: &Value, minimum: Option<usize>, discard: bool) -> VmResult<()> {
    if int(vm, r, VALUE_PARTIAL)? == 0 || int(vm, r, ATTRIBUTE)? >= 0 {
        return Ok(());
    }
    if minimum.is_some_and(|n| value_units(vm, r).is_ok_and(|v| v.len() >= n)) {
        return Ok(());
    }
    if int(vm, r, READING)? != 0 {
        return Err(state_error("A reader operation is already in progress.").into());
    }
    let node = underlying(vm, r)?.ok_or_else(|| invalid("Missing partial XML text node"))?;
    let mark = vm.transient_roots.len();
    vm.transient_roots.extend([r.clone(), node.clone()]);
    set(vm, r, READING, Value::I32(1))?;
    let mut output = if discard {
        String::new()
    } else {
        value_text(vm, r)?
    };
    if !discard && minimum.is_none() {
        let prefix = optional_text(vm, &get(vm, r, VALUE_RETRY_PREFIX)?)?;
        if !prefix.is_empty() {
            vm.heap.check_string_allocation(
                prefix
                    .encode_utf16()
                    .count()
                    .checked_add(output.encode_utf16().count())
                    .ok_or_else(|| Error::ResourceLimit("XML retry value overflow".into()))?,
            )?;
            output = prefix + &output;
        }
    }
    set(vm, r, VALUE_RETRY_PREFIX, Value::Null)?;
    set(vm, r, INPUT_CALLBACK_FAILED, Value::I32(0))?;
    let mut output_units = output.encode_utf16().count();
    let mut input = optional_text(vm, &get(vm, r, TEXT)?)?;
    let mut input_units = input.encode_utf16().count();
    let result = (|| {
        loop {
            if input.starts_with('<') {
                set(vm, r, VALUE_PARTIAL, Value::I32(0))?;
                break;
            }
            if input.is_empty() && !matches!(get(vm, r, DECODE_ERROR)?, Value::Null) {
                input::fill(vm, r, &mut input, &mut input_units)?;
            }
            let eof = int(vm, r, INPUT_EOF)? != 0;
            if input.is_empty() && eof {
                set(vm, r, VALUE_PARTIAL, Value::I32(0))?;
                break;
            }
            work(vm, input.len())?;
            let end = parser::text_prefix(&input, eof);
            if end == 0 {
                input::fill(vm, r, &mut input, &mut input_units)?;
                continue;
            }
            let opts = options(vm, r)?;
            let state = context(vm, r)?;
            let (event, state) = match parser::token(&input[..end], state, opts) {
                Ok(value) => value,
                Err(message) => {
                    set(vm, r, STATE, Value::I32(2))?;
                    return Err(xml_error(&message).into());
                }
            };
            let value = event
                .ok_or_else(|| invalid("Missing partial XML text event"))?
                .value;
            if !discard {
                let count = value.encode_utf16().count();
                let length = output_units
                    .checked_add(count)
                    .ok_or_else(|| Error::ResourceLimit("XML text value overflow".into()))?;
                vm.heap.check_string_allocation(length)?;
                output
                    .try_reserve(value.len())
                    .map_err(|_| Error::ResourceLimit("XML text value buffer".into()))?;
                output.push_str(&value);
                output_units = length;
            }
            save_context(vm, r, &state, None)?;
            input_units -= input[..end].encode_utf16().count();
            input.drain(..end);
            if input.starts_with('<') || input.is_empty() && eof {
                set(vm, r, VALUE_PARTIAL, Value::I32(0))?;
            }
            if int(vm, r, VALUE_PARTIAL)? == 0 || minimum.is_some_and(|n| output_units >= n) {
                break;
            }
        }
        Ok(())
    })();
    let saved = (|| {
        let value = string(vm, &output)?;
        if result.is_err()
            && int(vm, r, INPUT_CALLBACK_FAILED)? != 0
            && !discard
            && minimum.is_none()
        {
            // CoreCLR retains its accumulated Value builder on a callback
            // exception, then appends the current node's prefix again on retry.
            set(vm, r, VALUE_RETRY_PREFIX, value)?;
        } else {
            set(vm, &node, TEXT, value)?;
            set(vm, r, VALUE_POSITION, Value::I32(0))?;
        }
        input::save(vm, r, &input)
    })();
    let reset = set(vm, r, READING, Value::I32(0));
    vm.transient_roots.truncate(mark + 2);
    let collected = if result.is_ok()
        && saved.is_ok()
        && reset.is_ok()
        && (vm.config.gc_stress
            || vm.config.gc_threshold > 0 && vm.heap.stats().live_objects >= vm.config.gc_threshold)
    {
        vm.collect_garbage_automatic()
    } else {
        Ok(())
    };
    vm.transient_roots.truncate(mark);
    saved?;
    reset?;
    collected?;
    result
}

pub(super) fn finish_value(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    more_value(vm, r, None, false)
}

fn value_chunk(vm: &mut Runtime, r: &Value, args: &[Value]) -> VmResult<i32> {
    if !matches!(kind(vm, r)?, 2 | 3 | 4 | 7 | 8 | 10 | 13 | 14 | 17) {
        return Err(state_error("The current node does not have a value.").into());
    }
    if matches!(args[1], Value::Null) {
        return Err(vm.completion_parameter_error("System.ArgumentNullException", "buffer"));
    }
    let count = usize::try_from(args[3].as_i32()?).map_err(|_| {
        vm.completion_parameter_error("System.ArgumentOutOfRangeException", "count")
    })?;
    let index = usize::try_from(args[2].as_i32()?).map_err(|_| {
        vm.completion_parameter_error("System.ArgumentOutOfRangeException", "index")
    })?;
    let buffer = args[1].as_object()?;
    let ObjectData::Array {
        element_type,
        elements,
        ..
    } = vm.heap.get(buffer)?
    else {
        return Err(argument("buffer").into());
    };
    if *element_type != TypeHandle::builtin(3) {
        return Err(argument("buffer").into());
    }
    if index > elements.len() || count > elements.len() - index {
        return Err(vm.completion_parameter_error("System.ArgumentOutOfRangeException", "count"));
    }
    if count == 0 || int(vm, r, CHUNK_FAILED)? != 0 {
        return Ok(0);
    }
    let mut copied = 0;
    while copied < count {
        more_value(vm, r, Some(1), false)?;
        let value = value_units(vm, r)?;
        let mut n = value.len().min(count - copied);
        if n == 0 {
            break;
        }
        if let ObjectData::Array { elements, .. } = vm.heap.get_mut(buffer)? {
            for (i, &unit) in value[..n].iter().enumerate() {
                elements.set(index + copied + i, Value::I32(unit as i32))?;
            }
        }
        if (0xd800..=0xdbff).contains(&value[n - 1]) {
            if n == 1 && copied == 0 {
                set(vm, r, CHUNK_FAILED, Value::I32(1))?;
                return Err(xml_error("The buffer is too small for a surrogate pair.").into());
            }
            n -= 1;
        }
        work(vm, n)?;
        let offset = int(vm, r, VALUE_POSITION)?;
        set(vm, r, VALUE_POSITION, Value::I32(offset + n as i32))?;
        copied += n;
        if n < value.len().min(count - (copied - n)) {
            break;
        }
        if int(vm, r, VALUE_PARTIAL)? == 0 && copied < count {
            break;
        }
    }
    Ok(copied as i32)
}

fn advance(vm: &mut Runtime, r: &Value, input: &mut String) -> VmResult<bool> {
    if matches!(int(vm, r, STATE)?, 2 | 3 | 4) {
        return Ok(false);
    }
    set(vm, r, STATE, Value::I32(1))?;
    set(vm, r, ATTRIBUTE, Value::I32(-1))?;
    set(vm, r, ATTRIBUTE_TEXT, Value::I32(0))?;
    set(vm, r, VALUE_POSITION, Value::I32(0))?;
    set(vm, r, CHUNK_FAILED, Value::I32(0))?;
    set(vm, r, VALUE_RETRY_PREFIX, Value::Null)?;
    let mut input_units = input.encode_utf16().count();
    // CoreCLR's initial declaration recognizer uses six UTF-16 code units of
    // lookahead. Subsequent tokens only request more input at their boundary.
    if int(vm, r, INITIALIZED)? == 0 {
        while input_units < 6 && int(vm, r, INPUT_EOF)? == 0 {
            input::fill(vm, r, input, &mut input_units)?;
        }
        set(vm, r, INITIALIZED, Value::I32(1))?;
    }
    let opts = options(vm, r)?;
    loop {
        let mut boundary = parser::Boundary::default();
        let mut state = context(vm, r)?;
        work(vm, 1 + state.stack.len())?;
        let mut partial = false;
        let end = loop {
            if input.is_empty() && !matches!(get(vm, r, DECODE_ERROR)?, Value::Null) {
                input::fill(vm, r, input, &mut input_units)?;
            }
            // Invalid top-level text is diagnosed as soon as its first
            // non-whitespace character is available, without draining a tail.
            if state.stack.is_empty()
                && !opts.fragment
                && input
                    .chars()
                    .next()
                    .is_some_and(|c| c != '<' && !parser::whitespace(&c.to_string()))
            {
                break input.chars().next().unwrap().len_utf8();
            }
            if let Some(end) = boundary.end(input, int(vm, r, INPUT_EOF)? != 0, opts.dtd == 0) {
                break end;
            }
            if !input.starts_with('<') {
                work(vm, input.len())?;
                let end = parser::text_prefix(input, false);
                if end > 0
                    && parser::decode(&input[..end], false)
                        .map(|s| !parser::whitespace(&s))
                        .unwrap_or(true)
                {
                    partial = true;
                    break end;
                }
            }
            input::fill(vm, r, input, &mut input_units)?;
        };
        let units = input[..end].encode_utf16().count();
        work(vm, end)?;
        let (event, next) = match parser::token(&input[..end], state, opts) {
            Ok(result) => result,
            Err(message) => {
                set(vm, r, STATE, Value::I32(2))?;
                return Err(xml_error(&message).into());
            }
        };
        state = next;
        vm.heap
            .check_array_allocation(state.stack.len(), 1, &Value::Null)?;
        let Some(event) = event else {
            set(vm, r, STATE, Value::I32(3))?;
            set(vm, r, DATA, Value::Null)?;
            set(vm, r, STACK, Value::Null)?;
            input.clear();
            return Ok(false);
        };
        if event.kind == 17 && int(vm, r, ENDPOINT_KIND)? == 2 {
            if let Some(encoding) = event.attributes.iter().find(|a| a.name == "encoding") {
                let codec = int(vm, r, CODEC)?;
                let name = encoding.value.to_ascii_lowercase();
                let matched = match name.as_str() {
                    "utf-8" | "utf8" => codec == 1,
                    "utf-16" | "unicode" => matches!(codec, 2 | 3),
                    "utf-16le" => codec == 2,
                    "utf-16be" | "unicodefffe" => codec == 3,
                    _ => {
                        return Err(Error::Unsupported(
                            "XML declaration encoding is outside the UTF-8/UTF-16 profile".into(),
                        )
                        .into())
                    }
                };
                if !matched {
                    set(vm, r, STATE, Value::I32(2))?;
                    return Err(xml_error(
                        "XML declaration encoding does not match the input bytes.",
                    )
                    .into());
                }
            }
        }
        let ignore = event.kind == 0
            || event.kind == 13 && opts.ignore_whitespace
            || event.kind == 8 && opts.ignore_comments
            || event.kind == 7 && opts.ignore_pi;
        if ignore {
            save_context(vm, r, &state, None)?;
            input.drain(..end);
            input_units -= units;
            continue;
        }
        let table = get(vm, r, NAME_TABLE)?;
        let event = node(vm, event, &table)?;
        save_context(vm, r, &state, Some(&event))?;
        set(vm, r, DATA, event)?;
        set(vm, r, VALUE_PARTIAL, Value::I32(partial as i32))?;
        input.drain(..end);
        return Ok(true);
    }
}

pub(super) fn read(vm: &mut Runtime, r: &Value) -> VmResult<bool> {
    if matches!(int(vm, r, STATE)?, 2 | 3 | 4) {
        return Ok(false);
    }
    if int(vm, r, VALUE_PARTIAL)? != 0 {
        more_value(vm, r, None, true)?;
    }
    if int(vm, r, READING)? != 0 {
        return Err(state_error("A reader operation is already in progress.").into());
    }
    let mark = vm.transient_roots.len();
    vm.transient_roots.push(r.clone());
    set(vm, r, READING, Value::I32(1))?;
    let mut input = optional_text(vm, &get(vm, r, TEXT)?)?;
    let result = advance(vm, r, &mut input);
    // Persist a partial lexical token even when a managed Read callback throws;
    // a subsequent attempt must not lose bytes already returned by the source.
    let saved = input::save(vm, r, &input);
    let reset = set(vm, r, READING, Value::I32(0));
    vm.transient_roots.truncate(mark + 1);
    let collected = if result.is_ok()
        && saved.is_ok()
        && reset.is_ok()
        && (vm.config.gc_stress
            || vm.config.gc_threshold > 0 && vm.heap.stats().live_objects >= vm.config.gc_threshold)
    {
        vm.collect_garbage_automatic()
    } else {
        Ok(())
    };
    vm.transient_roots.truncate(mark);
    saved?;
    reset?;
    collected?;
    result
}
pub(super) fn move_content(vm: &mut Runtime, r: &Value) -> VmResult<i32> {
    if int(vm, r, ATTRIBUTE)? >= 0 {
        commit_value_cursor(vm, r)?;
        set(vm, r, ATTRIBUTE, Value::I32(-1))?;
        set(vm, r, ATTRIBUTE_TEXT, Value::I32(0))?;
        reset_value(vm, r)?;
    }
    loop {
        let k = kind(vm, r)?;
        if matches!(k, 1 | 3 | 4 | 5 | 15 | 16) {
            return Ok(k);
        }
        if !read(vm, r)? {
            return Ok(0);
        }
    }
}
fn selected_attribute(
    vm: &Runtime,
    r: &Value,
    args: &[Value],
    p: &[String],
) -> Result<Option<usize>> {
    let Some(n) = underlying(vm, r)? else {
        if p == ["System.Int32"] {
            return Err(range("i"));
        }
        return Ok(None);
    };
    let attrs = values(vm, &get(vm, &n, ATTRIBUTES)?)?;
    match p {
        [s] if s == "System.Int32" => {
            let i = usize::try_from(args[1].as_i32()?).map_err(|_| range("i"))?;
            if i >= attrs.len() {
                Err(range("i"))
            } else {
                Ok(Some(i))
            }
        }
        [s] if s == "System.String" => {
            let name = text(vm, &args[1])?;
            for (i, a) in attrs.iter().enumerate() {
                if text(vm, &get(vm, a, NAME)?)? == name {
                    return Ok(Some(i));
                }
            }
            Ok(None)
        }
        [a, b] if a == "System.String" && b == "System.String" => {
            let name = text(vm, &args[1])?;
            let ns = optional_text(vm, &args[2])?;
            for (i, a) in attrs.iter().enumerate() {
                if text(vm, &get(vm, a, LOCAL)?)? == name
                    && text(vm, &get(vm, a, NAMESPACE)?)? == ns
                {
                    return Ok(Some(i));
                }
            }
            Ok(None)
        }
        _ => Err(Error::Unsupported("XML attribute signature".into())),
    }
}
fn element_matches(vm: &Runtime, r: &Value, args: &[Value], p: &[String]) -> Result<bool> {
    if p.is_empty() {
        return Ok(true);
    }
    let Some(n) = underlying(vm, r)? else {
        return Ok(false);
    };
    if p == ["System.String"] {
        return Ok(text(vm, &get(vm, &n, NAME)?)? == text(vm, &args[1])?);
    }
    if p == ["System.String", "System.String"] {
        return Ok(text(vm, &get(vm, &n, LOCAL)?)? == text(vm, &args[1])?
            && text(vm, &get(vm, &n, NAMESPACE)?)? == optional_text(vm, &args[2])?);
    }
    Err(Error::Unsupported("XML element name signature".into()))
}
pub(super) fn content_string(vm: &mut Runtime, r: &Value, element: bool) -> VmResult<String> {
    if element {
        if kind(vm, r)? != 1 {
            return Err(state_error("The reader is not positioned on an element.").into());
        }
        let n = underlying(vm, r)?.unwrap();
        if int(vm, &n, EMPTY)? != 0 {
            read(vm, r)?;
            return Ok(String::new());
        }
        read(vm, r)?;
    }
    if kind(vm, r)? == 2 {
        return value_text(vm, r).map_err(Trap::from);
    }
    let mut output = String::new();
    loop {
        match kind(vm, r)? {
            3 | 4 | 13 | 14 => {
                finish_value(vm, r)?;
                let value = value_text(vm, r)?;
                vm.heap.check_string_allocation(
                    output
                        .encode_utf16()
                        .count()
                        .checked_add(value.encode_utf16().count())
                        .ok_or_else(|| Error::ResourceLimit("XML content size overflow".into()))?,
                )?;
                output.push_str(&value);
                read(vm, r)?;
            }
            7 | 8 => {
                read(vm, r)?;
            }
            15 => {
                if element {
                    read(vm, r)?;
                }
                break;
            }
            0 => break,
            _ => return Err(xml_error("Element content contains child elements.").into()),
        }
    }
    Ok(output)
}
fn markup(vm: &mut Runtime, r: &Value, inner: bool) -> VmResult<Value> {
    if int(vm, r, STATE)? != 1 {
        return Ok(string(vm, "")?);
    }
    if kind(vm, r)? == 2 {
        let value = value_text(vm, r)?;
        let escaped = if inner {
            value
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        } else {
            value
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\r', "&#xD;")
                .replace('\n', "&#xA;")
        };
        let output = if inner {
            escaped
        } else {
            format!(
                "{}=\"{}\"",
                text(vm, &get(vm, &current(vm, r)?.unwrap(), NAME)?)?,
                escaped
            )
        };
        return Ok(string(vm, &output)?);
    }
    if kind(vm, r)? != 1 {
        if int(vm, r, STATE)? == 1 {
            read(vm, r)?;
        }
        return Ok(string(vm, "")?);
    }
    let n = underlying(vm, r)?.unwrap();
    let depth = int(vm, &n, DEPTH)?;
    let empty = int(vm, &n, EMPTY)? != 0;
    let writer = writer::fragment_writer(vm)?;
    if !inner {
        writer::copy_node(vm, &writer, r)?;
    } else {
        read(vm, r)?;
        if !empty {
            loop {
                let Some(n) = underlying(vm, r)? else {
                    break;
                };
                if kind(vm, r)? == 15 && int(vm, &n, DEPTH)? == depth {
                    read(vm, r)?;
                    break;
                }
                let mark = vm.transient_roots.len();
                let result = writer::copy_event(vm, &writer, r);
                vm.transient_roots.truncate(mark);
                result?;
                if !read(vm, r)? {
                    break;
                }
            }
        }
    }
    Ok(get(vm, &writer, DATA)?)
}

fn close(vm: &mut Runtime, r: &Value) -> VmResult<()> {
    if int(vm, r, STATE)? == 4 {
        return Ok(());
    }
    set(vm, r, STATE, Value::I32(4))?;
    set(vm, r, ATTRIBUTE, Value::I32(-1))?;
    let inner = get(vm, r, SOURCE)?;
    vm.transient_roots.push(inner.clone());
    set(vm, r, SOURCE, Value::Null)?;
    for key in [
        DATA,
        TEXT,
        STACK,
        INPUT_BLOCK,
        DECODE_ERROR,
        VALUE_RETRY_PREFIX,
    ] {
        set(vm, r, key, Value::Null)?;
    }
    let settings = get(vm, r, SETTINGS)?;
    if int(vm, &settings, CLOSE_ENDPOINT)? != 0 {
        let owner = if int(vm, r, ENDPOINT_KIND)? == 2 {
            "System.IO.Stream"
        } else {
            "System.IO.TextReader"
        };
        if int(vm, r, ENDPOINT_KIND)? != 0 {
            virtual_call(vm, &inner, owner, "Close", vec![], TypeSig::Void, &[])?;
        }
    }
    Ok(())
}
// Reuse only an explicit game-domain File.ReadAllBytes binding. The Unity
// player supplies its scoped ClientStorage implementation for this operation.
fn scoped_uri_stream(vm: &mut Runtime, uri: &Value) -> VmResult<Value> {
    let unsupported = || Error::Unsupported("XML URI requires a scoped game file reader".into());
    let path = text(vm, uri)?;
    if path.is_empty() || path.starts_with(['/', '\\']) || path.contains(['?', '#'])
        || path.split_once(':').is_some_and(|(drive, rest)| {
            drive.len() != 1 || !drive.as_bytes()[0].is_ascii_alphabetic()
                || !rest.starts_with(['/', '\\']) || rest.contains(':')
        }) {
        return Err(unsupported().into());
    }
    let key = MethodKey::new("System.IO.File", "ReadAllBytes", &["System.String"], true);
    let callback = vm.bindings.get(&key).cloned().ok_or_else(unsupported)?;
    let data = vm.call_host_binding(&callback, std::slice::from_ref(uri))?
        .ok_or_else(|| invalid("XML file reader returned void"))?;
    vm.transient_roots.push(data.clone());
    let stream = vm.io_readonly_array_stream(data.as_object()?)?;
    vm.transient_roots.push(stream.clone());
    Ok(stream)
}

pub(super) fn call(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
) -> VmResult<Option<Value>> {
    if !e.signature.has_this {
        if e.name != "Create" || !(p.len() == 1 || p.len() == 2 || p.len() == 3) {
            return Err(unsupported(e));
        }
        if p.len() >= 2 && p[1] != READER_SETTINGS || p.len() == 3 && p[2] != "System.String" {
            return Err(unsupported(e));
        }
        if matches!(args[0], Value::Null) {
            return Err(null("input").into());
        }
        let is_uri = p[0] == "System.String";
        let endpoint = match p[0].as_str() {
            "System.IO.TextReader" => 1,
            "System.IO.Stream" => 2,
            "System.String" if vm.game_host && p.len() <= 2 => 2,
            "System.String" => return Err(Error::Unsupported(
                "XmlReader.Create(uri) requires an explicit URI resolver; use a Stream or TextReader".into()
            ).into()),
            _ => return Err(unsupported(e)),
        };
        let s = if p.len() >= 2 && !matches!(args[1], Value::Null) {
            snapshot(vm, &args[1], true)?
        } else {
            let s = object(vm, READER_SETTINGS, &[])?;
            initialize_settings(vm, &s, false)?;
            set(vm, &s, READ_ONLY, Value::I32(1))?;
            s
        };
        if int(vm, &s, CONFORMANCE)? == 0 {
            return Err(Error::Unsupported(
                "automatic XML conformance detection is not implemented".into(),
            )
            .into());
        }
        if int(vm, &s, ASYNC)? != 0 {
            return Err(
                Error::Unsupported("asynchronous XML reader is not implemented".into()).into(),
            );
        }
        let source = if is_uri {
            set(vm, &s, CLOSE_ENDPOINT, Value::I32(1))?;
            scoped_uri_stream(vm, &args[0])?
        } else { args[0].clone() };
        let result = reader(vm, source, s, endpoint)?;
        let base = if is_uri {
            args[0].clone()
        } else if p.len() == 3 {
            args[2].clone()
        } else {
            string(vm, "")?
        };
        set(vm, &result, BASE_URI, base)?;
        input::initialize(vm, &result)?;
        return Ok(Some(result));
    }
    let r = &args[0];
    if matches!(e.name.as_str(), "Close" | "Dispose") && (p.is_empty() || p == ["System.Boolean"]) {
        close(vm, r)?;
        return Ok(None);
    }
    if e.name == "get_Settings" && p.is_empty() {
        return Ok(Some(get(vm, r, SETTINGS)?));
    }
    if e.name == "get_NameTable" && p.is_empty() {
        return Ok(Some(get(vm, r, NAME_TABLE)?));
    }
    if e.name == "get_ReadState" && p.is_empty() {
        return Ok(Some(Value::I32(int(vm, r, STATE)?)));
    }
    if e.name == "get_EOF" && p.is_empty() {
        return Ok(Some(Value::I32((int(vm, r, STATE)? == 3) as i32)));
    }
    if e.name == "get_NodeType" && p.is_empty() {
        return Ok(Some(Value::I32(kind(vm, r)?)));
    }
    if matches!(
        e.name.as_str(),
        "get_Name" | "get_LocalName" | "get_Prefix" | "get_NamespaceURI" | "get_Value"
    ) && p.is_empty()
    {
        let key = match e.name.as_str() {
            "get_Name" => NAME,
            "get_LocalName" => LOCAL,
            "get_Prefix" => PREFIX,
            "get_NamespaceURI" => NAMESPACE,
            _ => TEXT,
        };
        return Ok(Some(property_text(vm, r, key)?));
    }
    if p.is_empty() {
        let n = underlying(vm, r)?;
        let number = match e.name.as_str() {
            "get_Depth" => {
                n.as_ref().map_or(Ok(0), |n| int(vm, n, DEPTH))?
                    + if int(vm, r, ATTRIBUTE)? >= 0 {
                        1 + int(vm, r, ATTRIBUTE_TEXT)?
                    } else {
                        0
                    }
            }
            "get_AttributeCount" => n.as_ref().map_or(Ok(0), |n| {
                values(vm, &get(vm, n, ATTRIBUTES)?).map(|v| v.len() as i32)
            })?,
            "get_IsEmptyElement" => {
                if int(vm, r, ATTRIBUTE)? >= 0 {
                    0
                } else {
                    n.as_ref().map_or(Ok(0), |n| int(vm, n, EMPTY))?
                }
            }
            "get_HasValue" => matches!(kind(vm, r)?, 2 | 3 | 4 | 7 | 8 | 10 | 13 | 14 | 17) as i32,
            "get_HasAttributes" => n.as_ref().map_or(Ok(false), |n| {
                values(vm, &get(vm, n, ATTRIBUTES)?).map(|v| !v.is_empty())
            })? as i32,
            "get_QuoteChar" => {
                if int(vm, r, ATTRIBUTE)? >= 0 && int(vm, r, ATTRIBUTE_TEXT)? == 0 {
                    int(vm, &current(vm, r)?.unwrap(), QUOTE)?
                } else {
                    b'"' as i32
                }
            }
            "get_CanResolveEntity" => 0,
            "get_CanReadBinaryContent" | "get_IsDefault" => 0,
            "get_CanReadValueChunk" => 1,
            "get_XmlSpace" => n.as_ref().map_or(Ok(0), |n| int(vm, n, SPACE))?,
            "HasLineInfo" => 1,
            "get_LineNumber" => current(vm, r)?.as_ref().map_or(Ok(0), |n| {
                int(
                    vm,
                    n,
                    if int(vm, r, ATTRIBUTE_TEXT)? != 0 {
                        VALUE_LINE
                    } else {
                        LINE
                    },
                )
            })?,
            "get_LinePosition" => current(vm, r)?.as_ref().map_or(Ok(0), |n| {
                int(
                    vm,
                    n,
                    if int(vm, r, ATTRIBUTE_TEXT)? != 0 {
                        VALUE_COLUMN
                    } else {
                        COLUMN
                    },
                )
            })?,
            _ => -999,
        };
        if number != -999 {
            return Ok(Some(Value::I32(number)));
        }
        if e.name == "get_BaseURI" {
            let v = get(vm, r, BASE_URI)?;
            return Ok(Some(if matches!(v, Value::Null) {
                string(vm, "")?
            } else {
                v
            }));
        }
        if e.name == "get_XmlLang" {
            return Ok(Some(if let Some(n) = n {
                get(vm, &n, LANGUAGE)?
            } else {
                string(vm, "")?
            }));
        }
        if e.name == "get_ValueType" {
            let ty = vm.builtin_type("System.String");
            return Ok(Some(Value::Object(
                vm.reflection_object(RuntimeToken::Type(ty.into()))?,
            )));
        }
    }
    match e.name.as_str() {
        "Read" if p.is_empty() => Ok(Some(Value::I32(read(vm, r)? as i32))),
        "ReadValueChunk" => Ok(Some(Value::I32(value_chunk(vm, r, args)?))),
        "ReadInnerXml" | "ReadOuterXml" if p.is_empty() => {
            Ok(Some(markup(vm, r, e.name == "ReadInnerXml")?))
        }
        "MoveToContent" if p.is_empty() => Ok(Some(Value::I32(move_content(vm, r)?))),
        "GetAttribute" | "get_Item" | "MoveToAttribute" => {
            let index = selected_attribute(vm, r, args, p)?;
            if e.name == "MoveToAttribute" {
                if let Some(i) = index {
                    commit_value_cursor(vm, r)?;
                    set(vm, r, ATTRIBUTE, Value::I32(i as i32))?;
                    set(vm, r, ATTRIBUTE_TEXT, Value::I32(0))?;
                    reset_value(vm, r)?;
                }
                return Ok(if p == ["System.Int32"] {
                    None
                } else {
                    Some(Value::I32(index.is_some() as i32))
                });
            }
            let result = if let Some(i) = index {
                let n = underlying(vm, r)?.unwrap();
                get(vm, &values(vm, &get(vm, &n, ATTRIBUTES)?)?[i], TEXT)?
            } else {
                Value::Null
            };
            Ok(Some(result))
        }
        "MoveToFirstAttribute" | "MoveToNextAttribute" if p.is_empty() => {
            let i = if e.name == "MoveToFirstAttribute" {
                0
            } else {
                int(vm, r, ATTRIBUTE)? + 1
            };
            let count = underlying(vm, r)?.map_or(Ok(0), |n| {
                values(vm, &get(vm, &n, ATTRIBUTES)?).map(|v| v.len())
            })?;
            let ok = (i as usize) < count;
            if ok {
                commit_value_cursor(vm, r)?;
                set(vm, r, ATTRIBUTE, Value::I32(i))?;
                set(vm, r, ATTRIBUTE_TEXT, Value::I32(0))?;
                reset_value(vm, r)?;
            }
            Ok(Some(Value::I32(ok as i32)))
        }
        "MoveToElement" if p.is_empty() => {
            let changed = int(vm, r, ATTRIBUTE)? >= 0;
            if changed {
                commit_value_cursor(vm, r)?;
            }
            set(vm, r, ATTRIBUTE, Value::I32(-1))?;
            set(vm, r, ATTRIBUTE_TEXT, Value::I32(0))?;
            if changed {
                reset_value(vm, r)?;
            }
            Ok(Some(Value::I32(changed as i32)))
        }
        "ReadAttributeValue" if p.is_empty() => {
            let yes = int(vm, r, ATTRIBUTE)? >= 0 && int(vm, r, ATTRIBUTE_TEXT)? == 0;
            if yes {
                commit_value_cursor(vm, r)?;
                set(vm, r, ATTRIBUTE_TEXT, Value::I32(1))?;
                reset_value(vm, r)?;
            }
            Ok(Some(Value::I32(yes as i32)))
        }
        "LookupNamespace" if p == ["System.String"] => {
            let prefix = text(vm, &args[1])?;
            let Some(n) = underlying(vm, r)? else {
                return Ok(Some(Value::Null));
            };
            let pairs = values(vm, &get(vm, &n, NAMESPACES)?)?;
            for pair in pairs.chunks_exact(2) {
                if text(vm, &pair[0])? == prefix {
                    return Ok(Some(pair[1].clone()));
                }
            }
            Ok(Some(Value::Null))
        }
        "IsStartElement" => {
            let yes = move_content(vm, r)? == 1 && element_matches(vm, r, args, p)?;
            Ok(Some(Value::I32(yes as i32)))
        }
        "ReadStartElement" => {
            if move_content(vm, r)? != 1 || !element_matches(vm, r, args, p)? {
                return Err(xml_error("Expected the requested start element.").into());
            }
            read(vm, r)?;
            Ok(None)
        }
        "ReadEndElement" if p.is_empty() => {
            if move_content(vm, r)? != 15 {
                return Err(xml_error("Expected an end element.").into());
            }
            read(vm, r)?;
            Ok(None)
        }
        "Skip" if p.is_empty() => {
            if int(vm, r, STATE)? == 0 {
                read(vm, r)?;
                return Ok(None);
            }
            if int(vm, r, STATE)? != 1 {
                return Ok(None);
            }
            set(vm, r, ATTRIBUTE, Value::I32(-1))?;
            let n = underlying(vm, r)?.unwrap();
            let depth = int(vm, &n, DEPTH)?;
            if int(vm, &n, KIND)? == 1 && int(vm, &n, EMPTY)? == 0 {
                while read(vm, r)? {
                    let c = underlying(vm, r)?.unwrap();
                    if int(vm, &c, KIND)? == 15 && int(vm, &c, DEPTH)? == depth {
                        break;
                    }
                }
            }
            read(vm, r)?;
            Ok(None)
        }
        "ReadToFollowing" => {
            while read(vm, r)? {
                if kind(vm, r)? == 1 && element_matches(vm, r, args, p)? {
                    return Ok(Some(Value::I32(1)));
                }
            }
            Ok(Some(Value::I32(0)))
        }
        "ReadElementContentAsString" | "ReadContentAsString" | "ReadElementString" => {
            let element = e.name != "ReadContentAsString";
            if e.name == "ReadElementString" {
                move_content(vm, r)?;
            }
            if element && !p.is_empty() {
                if kind(vm, r)? != 1 || !element_matches(vm, r, args, p)? {
                    return Err(xml_error("Expected the requested element.").into());
                }
            }
            let value = content_string(vm, r, element)?;
            Ok(Some(string(vm, &value)?))
        }
        "ReadElementContentAsInt"
        | "ReadContentAsInt"
        | "ReadElementContentAsLong"
        | "ReadContentAsLong"
        | "ReadElementContentAsBoolean"
        | "ReadContentAsBoolean"
        | "ReadElementContentAsDouble"
        | "ReadContentAsDouble"
            if p.is_empty() =>
        {
            let value = content_string(vm, r, e.name.starts_with("ReadElement"))?;
            let val =
                if e.name.ends_with("Boolean") {
                    Value::I32(parse_bool(&value)? as i32)
                } else if e.name.ends_with("Double") {
                    Value::F64(parse_double(&value)?)
                } else if e.name.ends_with("Long") {
                    Value::I64(
                        value.trim().parse().map_err(|_| {
                            managed("System.FormatException", "Invalid XML integer.")
                        })?,
                    )
                } else {
                    Value::I32(
                        value.trim().parse().map_err(|_| {
                            managed("System.FormatException", "Invalid XML integer.")
                        })?,
                    )
                };
            Ok(Some(val))
        }
        _ => Err(unsupported(e)),
    }
}
fn parse_bool(value: &str) -> Result<bool> {
    match value.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(managed("System.FormatException", "Invalid XML boolean.")),
    }
}
fn parse_double(value: &str) -> Result<f64> {
    match value.trim() {
        "INF" => Ok(f64::INFINITY),
        "-INF" => Ok(f64::NEG_INFINITY),
        "NaN" => Ok(f64::NAN),
        v => v
            .parse()
            .map_err(|_| managed("System.FormatException", "Invalid XML number.")),
    }
}
pub(super) fn convert(
    vm: &mut Runtime,
    e: &ExternalMethod,
    args: &[Value],
    p: &[String],
) -> VmResult<Option<Value>> {
    if e.signature.has_this {
        return Err(unsupported(e));
    }
    if p == ["System.String"] {
        let s = text(vm, &args[0])?;
        let value = match e.name.as_str() {
            "VerifyName" => {
                if !parser::valid_name(&s, false) {
                    return Err(xml_error("Invalid XML name.").into());
                }
                return Ok(Some(args[0].clone()));
            }
            "VerifyNCName" => {
                if !parser::valid_name(&s, true) {
                    return Err(xml_error("Invalid XML name.").into());
                }
                return Ok(Some(args[0].clone()));
            }
            "VerifyXmlChars" => {
                if s.chars().any(|c| !parser::valid_char(c)) {
                    return Err(xml_error("Invalid XML character.").into());
                }
                return Ok(Some(args[0].clone()));
            }
            "ToBoolean" => Value::I32(parse_bool(&s)? as i32),
            "ToInt32" => Value::I32(
                s.trim()
                    .parse()
                    .map_err(|_| managed("System.FormatException", "Invalid XML integer."))?,
            ),
            "ToInt64" => Value::I64(
                s.trim()
                    .parse()
                    .map_err(|_| managed("System.FormatException", "Invalid XML integer."))?,
            ),
            "ToDouble" => Value::F64(parse_double(&s)?),
            _ => return Err(unsupported(e)),
        };
        return Ok(Some(value));
    }
    if e.name == "ToString" && p.len() == 1 {
        let s = match p[0].as_str() {
            "System.Boolean" => {
                if args[0].as_i32()? != 0 {
                    "true".into()
                } else {
                    "false".into()
                }
            }
            "System.Int32" => args[0].as_i32()?.to_string(),
            "System.Int64" => args[0].as_i64()?.to_string(),
            "System.Double" => {
                let d = args[0].as_f64()?;
                if d == f64::INFINITY {
                    "INF".into()
                } else if d == f64::NEG_INFINITY {
                    "-INF".into()
                } else if d.is_nan() {
                    "NaN".into()
                } else {
                    d.to_string()
                }
            }
            _ => return Err(unsupported(e)),
        };
        return Ok(Some(string(vm, &s)?));
    }
    Err(unsupported(e))
}
