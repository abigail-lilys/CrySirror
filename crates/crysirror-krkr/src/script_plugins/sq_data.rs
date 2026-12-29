// SPDX-License-Identifier: MPL-2.0
//! krkr2_extra_plugin a2b1f666 squirrel/Main.cpp, logical data only.
use super::*;
fn literal(value: &Value, nl: &str, out: &mut String) -> Result<()> {
    match value {
        Value::Array(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i != 0 {
                    out.push(',');
                    out.push_str(nl);
                }
                literal(v, nl, out)?;
            }
            out.push(']');
        }
        Value::Object(entries) => {
            out.push('{');
            for (i, (key, v)) in entries.iter().enumerate() {
                if i != 0 {
                    out.push(',')
                }
                out.push('[');
                out.push_str(&serde_json::to_string(key).map_err(err)?);
                out.push_str("]=");
                literal(v, nl, out)?;
            }
            out.push('}');
        }
        v => out.push_str(&v.to_string()),
    }
    if out.len() > 16 * 1024 * 1024 {
        return Err(err("Squirrel text limit"));
    }
    Ok(())
}
pub(super) fn install(rt: &mut Rt, h: H) {
    for op in ["saveSQ", "toSQString"] {
        rt.register_object_native(h, op, move |rt: &mut Rt, _, a: Vec<V>| {
            let save = op == "saveSQ";
            let obj = a
                .get(usize::from(save))
                .ok_or_else(TjsError::bad_param_count)?;
            let nl = if a.get(if save { 3 } else { 1 }).is_some_and(V::is_truthy) {
                "\n"
            } else {
                "\r\n"
            };
            let mut text = if save {
                "return ".to_owned()
            } else {
                String::new()
            };
            let data = data_args(rt, std::slice::from_ref(obj), true)?;
            literal(&data[0], nl, &mut text)?;
            if !save {
                return Ok(V::String(text));
            }
            let path = a[0].to_tjs_string()?;
            if a.get(2).is_some_and(V::is_truthy) {
                crate::binary_stream::commit(rt, &path, text.as_bytes())?;
            } else {
                let (b, _, loss) = encoding_rs::SHIFT_JIS.encode(&text);
                if loss {
                    return Err(err("saveSQ text cannot be represented in CP932"));
                }
                crate::binary_stream::commit(rt, &path, &b)?;
            }
            Ok(V::Void)
        });
    }
    for op in ["registerSQ", "unregisterSQ"] {
        rt.register_object_native(h, op, move |rt: &mut Rt, _, a: Vec<V>| {
            let key = input(rt, &a, false)?;
            if key.is_empty()
                || matches!(
                    key.as_str(),
                    "__host" | "suspend" | "wait" | "notify" | "Object" | "getroottable"
                )
            {
                return Err(err("reserved Squirrel binding"));
            }
            // Keep names and values out of source even when they contain quote
            // characters. The VM's root-table methods operate on data slots.
            if op == "registerSQ" {
                let value = a.get(1).cloned().unwrap_or_else(|| rt.global_member(&key));
                sq_invoke(
                    rt,
                    Callable::Source("getroottable().rawset(vargv[0], vargv[1]);"),
                    &[V::String(key), value],
                )?;
            } else {
                sq_invoke(
                    rt,
                    Callable::Source("getroottable().rawdelete(vargv[0]);"),
                    &[V::String(key)],
                )?;
            }
            Ok(V::Void)
        });
    }
    rt.register_object_native(h, "compareSQ", |rt: &mut Rt, _, a: Vec<V>| {
        if a.len() < 2 {
            return Err(TjsError::bad_param_count());
        }
        sq_invoke(
            rt,
            Callable::Source("return vargv[0] <=> vargv[1];"),
            &a[..2],
        )
    });
}
