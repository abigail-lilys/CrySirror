//! Original ExtKAGParser dictionary layout, including suspended call/macro
//! buffers and typed argument/local dictionaries. No private save appendix.
use super::*;
use crysirror_kag::{
    Krkr2ConditionState, NativeCall, NativeExtControl, NativeLoop, NativePosition,
};

fn put(rt: &mut Rt, h: ObjectHandle, name: &str, value: Variant) {
    rt.set_object_member(h, name, value);
}
fn number(rt: &Rt, h: ObjectHandle, name: &str, max: usize) -> Result<usize> {
    let n = rt.object_member(h, name).to_integer()?;
    if n < 0 || n as u64 > max as u64 {
        return Err(error(format!("native Ext save {name} bounds")));
    }
    Ok(n as usize)
}
fn text(rt: &Rt, h: ObjectHandle, name: &str) -> Result<String> {
    let value = rt.object_member(h, name).to_tjs_string()?;
    if value.len() > 4 * 1024 * 1024 {
        return Err(error("native Ext save string budget"));
    }
    Ok(value)
}
fn array(rt: &Rt, h: ObjectHandle, name: &str, max: usize) -> Result<Vec<Variant>> {
    let object = rt
        .object_member(h, name)
        .object_handle()
        .ok_or_else(|| error(format!("native Ext save {name} array missing")))?;
    let values = rt
        .array_elements(object)
        .ok_or_else(|| error("native Ext save requires Array"))?;
    if values.len() > max {
        return Err(error("native Ext save array budget"));
    }
    Ok(values.to_vec())
}
fn object(value: &Variant) -> Result<ObjectHandle> {
    value
        .object_handle()
        .ok_or_else(|| error("native Ext save dictionary required"))
}
fn position(rt: &Rt, h: ObjectHandle, conditions: Krkr2ConditionState) -> Result<NativePosition> {
    Ok(NativePosition {
        storage: text(rt, h, "storage")?,
        label: text(rt, h, "label")?,
        offset: number(rt, h, "offset", 1_000_000)?,
        original_line: text(rt, h, "orgLineStr")?,
        line_buffer: text(rt, h, "lineBuffer")?,
        position: number(rt, h, "pos", 4 * 1024 * 1024)?,
        using_buffer: rt.object_member(h, "lineBufferUsing").is_truthy(),
        conditions,
    })
}
fn write_position(rt: &mut Rt, h: ObjectHandle, p: &NativePosition, full: bool) {
    for (name, value) in [
        ("storage", p.storage.clone()),
        ("label", p.label.clone()),
        ("orgLineStr", p.original_line.clone()),
        ("lineBuffer", p.line_buffer.clone()),
    ] {
        put(rt, h, name, Variant::String(value));
    }
    for (name, value) in [
        ("offset", p.offset),
        ("pos", p.position),
        ("lineBufferUsing", p.using_buffer as usize),
    ] {
        put(rt, h, name, Variant::Integer(value as i64));
    }
    if full {
        crate::kag_save::conditions(rt, h, &p.conditions);
    } else {
        put(
            rt,
            h,
            "ExcludeLevel",
            Variant::Integer(p.conditions.exclude_level),
        );
        put(rt, h, "IfLevel", Variant::Integer(p.conditions.if_level));
    }
}
fn write_loop_level(rt: &mut Rt, h: ObjectHandle, previous: Option<&NativeLoop>) {
    for (key, value) in [
        ("WhileLevelExp", previous.map(|v| v.expression.as_str())),
        ("WhileLevelEach", previous.map(|v| v.each.as_str())),
    ] {
        put(
            rt,
            h,
            key,
            Variant::String(value.unwrap_or_default().to_owned()),
        );
    }
}

fn write_loops(
    rt: &mut Rt,
    owner: ObjectHandle,
    level: ObjectHandle,
    position: &NativePosition,
    rows: &[NativeLoop],
    out: &mut Vec<Variant>,
) -> Result<()> {
    let mut conditions = position.conditions.clone();
    if conditions.if_level > 128 {
        return Err(error("native Ext condition depth"));
    }
    for row in rows.iter().rev() {
        let index = row.position.conditions.if_level as usize;
        if index >= conditions.exclude_level_stack.len() {
            return Err(error("native Ext loop condition depth"));
        }
        conditions.exclude_level_stack.remove(index);
        conditions.if_level_executed_stack.remove(index);
    }
    crate::kag_save::conditions(rt, owner, &conditions);
    let mut previous = None;
    for checkpoint in rows {
        let item = rt.alloc_dictionary_object();
        write_position(rt, item, &checkpoint.position, false);
        write_loop_level(rt, item, previous);
        previous = Some(checkpoint);
        out.push(Variant::Object(item));
    }
    write_loop_level(rt, level, previous);
    Ok(())
}

fn read_loops(
    rt: &Rt,
    owner: ObjectHandle,
    level: ObjectHandle,
    rows: &[Variant],
) -> Result<(Vec<NativeLoop>, Krkr2ConditionState)> {
    if rows.is_empty() {
        if !text(rt, level, "WhileLevelExp")?.is_empty()
            || !text(rt, level, "WhileLevelEach")?.is_empty()
        {
            return Err(error("native Ext orphan loop level"));
        }
        return Ok((Vec::new(), crate::kag_save::read_conditions(rt, owner)?));
    }
    if rows.len() > 128 {
        return Err(error("native Ext loop depth"));
    }
    let mut loops = Vec::new();
    let mut depths = Vec::new();
    let mut previous = object(&rows[0])?;
    if !text(rt, previous, "WhileLevelExp")?.is_empty()
        || !text(rt, previous, "WhileLevelEach")?.is_empty()
    {
        return Err(error("native Ext loop base"));
    }
    for index in 0..rows.len() {
        let next = match rows.get(index + 1) {
            Some(v) => object(v)?,
            None => level,
        };
        let depth = number(rt, previous, "IfLevel", 128)?;
        let exclude = rt.object_member(previous, "ExcludeLevel").to_integer()?;
        depths.push((depth, exclude));
        let conditions = Krkr2ConditionState {
            if_level: depth as i64,
            exclude_level: exclude,
            exclude_level_stack: vec![],
            if_level_executed_stack: vec![],
        };
        loops.push(NativeLoop {
            position: position(rt, previous, conditions)?,
            expression: text(rt, next, "WhileLevelExp")?,
            each: text(rt, next, "WhileLevelEach")?,
        });
        previous = next;
    }
    let state = crysirror_kag::krkr_store::read_conditions_with_loops(rt, owner, &depths)?;
    Ok((loops, state))
}
pub(super) fn augment(
    rt: &mut Rt,
    h: ObjectHandle,
    owner: ObjectHandle,
    p: &KagParser,
) -> Result<()> {
    let control = p.native_ext_control().map_err(error)?;
    let values = array(rt, owner, "__kag_arg_stack", 1025)?;
    if values.len() <= control.macro_depth {
        return Err(error("native Ext argument ownership mismatch"));
    }
    let mut args = Vec::new();
    for value in values.iter().skip(1).take(control.macro_depth) {
        let source = object(value)?;
        let saved = if p.uses_parameter_pairs() {
            extended::pair_array(rt, rt.object_members(source))
        } else {
            extended::copy_struct(rt, source)?
        };
        args.push(Variant::Object(saved));
    }
    let args = rt.alloc_array_object(args);
    put(rt, h, "macroArgs", Variant::Object(args));
    let mut calls = Vec::new();
    let mut whiles = Vec::new();
    for call in &control.calls {
        let row = rt.alloc_dictionary_object();
        write_position(rt, row, &call.position, true);
        for (name, value) in [
            ("macroArgStackBase", call.macro_base),
            ("macroArgStackDepth", call.macro_depth),
        ] {
            put(rt, row, name, Variant::Integer(value as i64));
        }
        calls.push(Variant::Object(row));
        if p.uses_parameter_pairs() {
            continue;
        }
        put(
            rt,
            row,
            "WhileStackDepth",
            Variant::Integer(call.while_depth as i64),
        );
        put(
            rt,
            row,
            "LocalVariablesCount",
            Variant::Integer(call.local_count as i64),
        );
        // Native PushCallStack pushes this while sentinel before recording
        // its stack depth, even when no while loop is active.
        let sentinel = rt.alloc_dictionary_object();
        write_position(rt, sentinel, &call.position, false);
        write_loops(rt, row, sentinel, &call.position, &call.loops, &mut whiles)?;
        whiles.push(Variant::Object(sentinel));
    }
    let calls = rt.alloc_array_object(calls);
    put(rt, h, "callStack", Variant::Object(calls));
    if !p.uses_parameter_pairs() {
        write_loops(rt, h, h, &control.current, &control.loops, &mut whiles)?;
        let whiles = rt.alloc_array_object(whiles);
        put(rt, h, "whileStack", Variant::Object(whiles));
    }
    rt.delete_object_member(h, "WhileStack");
    put(
        rt,
        h,
        "macroArgStackBase",
        Variant::Integer(control.macro_base as i64),
    );
    put(
        rt,
        h,
        "macroArgStackDepth",
        Variant::Integer(control.macro_depth as i64),
    );
    put(
        rt,
        h,
        "lineBuffer",
        Variant::String(control.current.line_buffer),
    );
    put(
        rt,
        h,
        "lineBufferUsing",
        Variant::Integer(control.current.using_buffer as i64),
    );
    put(
        rt,
        h,
        "curPos",
        Variant::Integer(control.current.position as i64),
    );
    let line = p
        .label_line(&control.current.storage, &control.current.label)
        .unwrap_or(0)
        + control.current.offset;
    put(rt, h, "curLine", Variant::Integer(line as i64));
    Ok(())
}
fn decode(rt: &Rt, h: ObjectHandle, ordered_pairs: bool) -> Result<(NativeExtControl, Vec<Vec<Attribute>>)> {
    let rows = array(rt, h, "callStack", 128)?;
    let loops = if ordered_pairs {
        Vec::new()
    } else {
        array(rt, h, "whileStack", 1024)?
    };
    let mut start = 0;
    let mut calls = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let row = object(row)?;
        if ordered_pairs {
            let p = position(rt, row, crate::kag_save::read_conditions(rt, row)?)?;
            calls.push(NativeCall {
                position: p,
                loops: Vec::new(),
                macro_base: number(rt, row, "macroArgStackBase", 1024)?,
                macro_depth: number(rt, row, "macroArgStackDepth", 1024)?,
                while_depth: index + 1,
                local_count: 1,
            });
            continue;
        }
        let depth = number(rt, row, "WhileStackDepth", 1024)?;
        if depth <= start || depth > loops.len() {
            return Err(error("native Ext call loop bounds"));
        }
        let sentinel = object(&loops[depth - 1])?;
        let (checkpoints, conditions) = read_loops(rt, row, sentinel, &loops[start..depth - 1])?;
        let p = position(rt, row, conditions)?;
        start = depth;
        for (key, value) in [
            ("storage", p.storage.as_str()),
            ("label", p.label.as_str()),
            ("orgLineStr", p.original_line.as_str()),
            ("lineBuffer", p.line_buffer.as_str()),
        ] {
            if text(rt, sentinel, key)? != value {
                return Err(error("native Ext call/while sentinel mismatch"));
            }
        }
        for (key, value) in [
            ("offset", p.offset),
            ("pos", p.position),
            ("lineBufferUsing", p.using_buffer as usize),
        ] {
            if number(rt, sentinel, key, 4 * 1024 * 1024)? != value {
                return Err(error("native Ext call/while sentinel mismatch"));
            }
        }
        calls.push(NativeCall {
            loops: checkpoints,
            position: p,
            macro_base: number(rt, row, "macroArgStackBase", 1024)?,
            macro_depth: number(rt, row, "macroArgStackDepth", 1024)?,
            while_depth: depth,
            local_count: number(rt, row, "LocalVariablesCount", 1024)?,
        });
    }
    let local_count = if ordered_pairs {
        1
    } else {
        array(rt, h, "LocalVariables", 1024)?.len()
    };
    let (current_loops, conditions) = if ordered_pairs {
        (Vec::new(), crate::kag_save::read_conditions(rt, h)?)
    } else {
        read_loops(rt, h, h, &loops[start..])?
    };
    let current = NativePosition {
        storage: text(rt, h, "storageName")?,
        label: text(rt, h, "curLabel")?,
        offset: 0,
        original_line: String::new(),
        line_buffer: text(rt, h, "lineBuffer")?,
        position: number(rt, h, "curPos", 4 * 1024 * 1024)?,
        using_buffer: rt.object_member(h, "lineBufferUsing").is_truthy(),
        conditions,
    };
    let args = array(rt, h, "macroArgs", 1024)?
        .iter()
        .map(|v| {
            let handle = object(v)?;
            if ordered_pairs {
                extended::attributes(extended::read_pairs(rt, handle)?, false)
            } else {
                extended::attrs(rt, handle)
            }
        })
        .collect::<Result<Vec<_>>>()?;
    let mut control = NativeExtControl {
        loops: current_loops,
        current,
        calls,
        macro_base: number(rt, h, "macroArgStackBase", 1024)?,
        macro_depth: number(rt, h, "macroArgStackDepth", 1024)?,
        local_count,
    };
    // LoadScenario pops local scopes created since the latest call.
    let retained = control.calls.last().map_or(1, |call| call.local_count);
    if retained > control.local_count {
        return Err(error("native Ext caller local count exceeds saved stack"));
    }
    control.local_count = retained;
    Ok((control, args))
}
pub(super) fn restore(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    data: ObjectHandle,
) -> Result<Variant> {
    let owner = this_of(rt, this, "KAGParser.restore")?;
    let ordered_pairs = state(rt, owner)?.parser.uses_parameter_pairs();
    let (control, args) = decode(rt, data, ordered_pairs)?;
    operate(rt, this, |p, host| {
        let mut staged = p.clone();
        let multiline = p.multi_line_tag_enabled();
        let numeric = p.numeric_macro_arguments_enabled();
        let macro_value = host.rt.object_member(data, "macros");
        let macros = if matches!(macro_value, Variant::Void) {
            staged
                .macro_definitions()
                .map(|(name, source)| (name.to_owned(), source.to_owned()))
                .collect::<Vec<_>>()
        } else {
            let dictionary = object(&macro_value).map_err(|e| host.wrap(e))?;
            read_macro_table(host.rt, dictionary, ordered_pairs).map_err(|e| host.wrap(e))?
        };
        for storage in std::iter::once(&control.current.storage)
            .chain(control.calls.iter().map(|call| &call.position.storage))
        {
            if staged.line_text_for_offset(storage, 0).is_none() {
                let source = host
                    .rt
                    .read_storage_text(storage, "")
                    .map_err(|e| host.wrap(e))?;
                staged.cache_native_scenario(storage.clone(), source)?;
            }
        }
        staged.restore_native_ext_control(control.clone(), args.clone(), macros.clone())?;
        extended::restore_values(host.rt, host.owner, data, &mut staged, multiline, numeric)
            .map_err(|e| host.wrap(e))?;
        extended::restore_saved_arguments(host.rt, host.owner, data, ordered_pairs, control.macro_base)
            .map_err(|e| host.wrap(e))?;
        // The reload publishes staged state before invoking onScenarioLoaded.
        // Import the restored Exb aliases first so that publication cannot erase them.
        extended::read(host.rt, host.owner, &mut staged).map_err(|e| host.wrap(e))?;
        staged.reload_native_scenario_with(
            control.current.storage.clone(),
            args[..control.macro_base].last().cloned().unwrap_or_default(),
            host,
        )?;
        staged.restore_native_ext_control(control, args, macros)?;
        extended::read(host.rt, host.owner, &mut staged).map_err(|e| host.wrap(e))?;
        *p = staged;
        host.rt
            .host_mut()
            .parsers
            .get_mut(&host.owner.0)
            .unwrap()
            .boundary = true;
        Ok(Variant::Void)
    })
}
