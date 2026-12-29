// SPDX-License-Identifier: MPL-2.0
//! krkr2 dec49af9 win32/{onigruma,xpressive}/tjsRegExp.cpp. The plugin
//! replaces the constructor. Existing instances keep their own dialect.
use crate::natives::{Rt, read_only, string, this_of};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use fancy_regex::{Captures, Regex, RegexBuilder};
use std::sync::Arc;

pub(crate) struct Pattern {
    regex: Arc<Regex>,
    global: bool,
}
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("RegExp: {e}"))
}
fn compile(rt: &mut Rt, h: H, pattern: String, flags: String, onig: bool) -> Result<()> {
    if pattern.len() > 65536 {
        return Err(err("pattern size limit"));
    }
    let regex = RegexBuilder::new(&pattern)
        .oniguruma_mode(onig)
        .case_insensitive(flags.contains('i'))
        .multi_line(flags.contains('m'))
        .dot_matches_new_line(flags.contains('s'))
        .backtrack_limit(1_000_000)
        .delegate_size_limit(4 << 20)
        .build()
        .map_err(err)?;
    rt.host_mut().expressions.insert(
        h.0,
        Pattern {
            regex: Arc::new(regex),
            global: flags.contains('g'),
        },
    );
    rt.set_object_member(h, "pattern", V::String(pattern));
    rt.set_object_member(h, "flags", V::String(flags));
    rt.set_object_member(h, "start", V::Integer(0));
    for key in [
        "index",
        "lastIndex",
        "matches",
        "lastMatch",
        "lastParen",
        "input",
        "leftContext",
        "rightContext",
    ] {
        let v = match key {
            "index" | "lastIndex" => V::Integer(0),
            "matches" => V::Object(rt.alloc_array_object(vec![])),
            _ => V::String(String::new()),
        };
        rt.set_object_member(h, format!("__{key}"), v);
    }
    Ok(())
}
fn values(c: &Captures<'_, String>) -> Vec<V> {
    c.iter()
        .map(|m| V::String(m.map_or("", |x| x.as_str()).into()))
        .collect()
}
fn offset(text: &str, n: usize) -> Option<usize> {
    let mut at = 0;
    for (b, c) in text.char_indices() {
        if at >= n {
            return Some(b);
        }
        at += c.len_utf16();
    }
    (at == n).then_some(text.len())
}
fn invoke(rt: &mut Rt, h: H, class: H, name: &str, a: Vec<V>) -> Result<V> {
    let text = string(&a, 0, name)?;
    let p = rt
        .host()
        .expressions
        .get(&h.0)
        .ok_or_else(TjsError::invalid_param)?;
    let (re, global) = (p.regex.clone(), p.global);
    if name == "split" {
        let purge = a.get(2).is_some_and(V::is_truthy);
        let mut parts = vec![];
        let mut last = 0;
        for m in re.find_iter(&text) {
            let m = m.map_err(err)?;
            if m.start() == m.end() {
                continue;
            }
            if !purge || last != m.start() {
                parts.push(V::String(text[last..m.start()].into()));
            }
            last = m.end();
        }
        if !purge || last < text.len() {
            parts.push(V::String(text[last..].into()));
        }
        return Ok(V::Object(rt.alloc_array_object(parts)));
    }
    if name == "replace" {
        let replacement = a.get(1).ok_or_else(TjsError::bad_param_count)?;
        let mut out = String::new();
        let mut last = 0;
        for c in re.captures_iter(&text) {
            let c = c.map_err(err)?;
            let m = c.get(0).unwrap();
            out.push_str(&text[last..m.start()]);
            if replacement.object_handle().is_some() {
                let args = V::Object(rt.alloc_array_object(values(&c)));
                out.push_str(
                    &rt.call_function(replacement.clone(), vec![args])?
                        .to_tjs_string()?,
                );
            } else {
                out.push_str(&replacement.to_tjs_string()?);
            }
            if out.len() > 64 << 20 {
                return Err(err("replacement size limit"));
            }
            last = m.end();
            if !global {
                break;
            }
        }
        out.push_str(&text[last..]);
        return Ok(V::String(out));
    }
    let start = rt.object_member(h, "start").to_integer()?.max(0) as usize;
    let pos = offset(&text, start);
    let capture = match pos {
        Some(b) => re.captures_from_pos(&text, b).map_err(err)?,
        None => None,
    };
    let groups = capture.as_ref().map(values).unwrap_or_default();
    let matched = capture.is_some();
    let last = groups
        .last()
        .cloned()
        .unwrap_or_else(|| V::String(String::new()));
    let array = V::Object(rt.alloc_array_object(groups));
    if name == "match" {
        return Ok(array);
    }
    let (begin, end, full) = if let Some(m) = capture.as_ref().and_then(|c| c.get(0)) {
        let i = text[..m.start()].encode_utf16().count();
        let end = i + m.as_str().encode_utf16().count();
        if global {
            rt.set_object_member(h, "start", V::Integer((end + usize::from(i == end)) as i64));
        }
        rt.set_object_member(h, "__rightContext", V::String(text[m.end()..].into()));
        (m.start(), end, m.as_str())
    } else {
        (pos.unwrap_or(text.len()), start, "")
    };
    for (key, v) in [
        ("__matches", array.clone()),
        ("__input", V::String(text.clone())),
        ("__lastParen", last),
        ("__lastMatch", V::String(full.into())),
        (
            "__index",
            V::Integer(text[..begin].encode_utf16().count() as i64),
        ),
        ("__lastIndex", V::Integer(end as i64)),
        ("__leftContext", V::String(text[..begin].into())),
    ] {
        rt.set_object_member(h, key, v);
    }
    rt.set_object_member(class, "last", V::Object(h));
    Ok(if name == "test" {
        V::Integer(matched.into())
    } else {
        array
    })
}
pub(crate) fn install(rt: &mut Rt, name: &str) -> Result<()> {
    let onig = name != "xpressive.dll";
    let class = rt.register_global_native("RegExp", move |rt: &mut Rt, _, a: Vec<V>| {
        let class = rt
            .global_member("RegExp")
            .object_handle()
            .ok_or_else(TjsError::invalid_param)?;
        let h = rt.alloc_ordinary_object();
        rt.add_object_class_info(h, "RegExp");
        rt.set_object_member(h, "__regexpClass", V::Object(class));
        for key in [
            "index",
            "lastIndex",
            "matches",
            "lastMatch",
            "lastParen",
            "input",
            "leftContext",
            "rightContext",
        ] {
            rt.register_object_native_property(
                h,
                key,
                move |rt, _| Ok(rt.object_member(h, &format!("__{key}"))),
                read_only,
            );
        }
        for method in ["compile", "_compile"] {
            rt.register_object_native(h, method, move |rt: &mut Rt, t, a: Vec<V>| {
                let h = this_of(rt, t, method)?;
                let source = string(&a, 0, method)?;
                let (pattern, flags) = if method == "_compile" {
                    let (flags, pat) = source
                        .strip_prefix("//")
                        .and_then(|s| s.split_once('/'))
                        .ok_or_else(TjsError::invalid_param)?;
                    (pat.to_string(), flags.to_string())
                } else {
                    (
                        source,
                        a.get(1)
                            .map(V::to_tjs_string)
                            .transpose()?
                            .unwrap_or_default(),
                    )
                };
                compile(rt, h, pattern, flags, onig)?;
                Ok(V::Object(h))
            });
        }
        for method in ["test", "exec", "match", "replace", "split"] {
            rt.register_object_native(h, method, move |rt: &mut Rt, t, a: Vec<V>| {
                invoke(rt, this_of(rt, t, method)?, class, method, a)
            });
        }
        compile(
            rt,
            h,
            a.first()
                .map(V::to_tjs_string)
                .transpose()?
                .unwrap_or_default(),
            a.get(1)
                .map(V::to_tjs_string)
                .transpose()?
                .unwrap_or_default(),
            onig,
        )?;
        Ok(V::Object(h))
    });
    rt.add_object_class_info(class, "RegExp");
    rt.set_object_member(class, "last", V::Void);
    Ok(())
}
