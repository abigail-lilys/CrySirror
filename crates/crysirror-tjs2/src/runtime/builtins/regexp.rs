// SPDX-License-Identifier: MPL-2.0
//! tjsRegExp.cpp (krkrz fd5c4baa). Search state belongs to this instance,
//! while RegExp.last follows the last exec/test in this global context.
use super::*;
use Variant::{Integer as I, Object as O, String as S};
pub(super) fn install<H: TjsHost + 'static>(rt: &mut Runtime<H>, h: ObjectHandle) {
    rt.set_object_member(h, "__start", I(0));
    rt.register_object_native_property(
        h,
        "start",
        move |rt, _| Ok(rt.object_member(h, "__start")),
        move |rt, _, v| {
            rt.set_object_member(h, "__start", I(i64::from(v.to_integer()? as u32)));
            Ok(())
        },
    );
    for (key, slot, initial) in [
        ("index", "__index", I(0)),
        ("lastIndex", "__lastIndex", I(0)),
        ("input", "__input", S(String::new())),
        ("lastMatch", "__lastMatch", S(String::new())),
        ("lastParen", "__lastParen", S(String::new())),
        ("leftContext", "__leftContext", S(String::new())),
    ] {
        rt.set_object_member(h, slot, initial);
        rt.register_object_native_property_with_access(
            h,
            key,
            super::super::NativePropertyAccess::ReadOnly,
            move |rt, _| Ok(rt.object_member(h, slot)),
            |_, _, _| Err(TjsError::invalid_param()),
        );
    }
    rt.register_object_native(
        h,
        "split",
        move |rt: &mut Runtime<H>, _, a: Vec<Variant>| {
            let text = regexp_target(&a)?;
            let regex = regexp_regex(rt, h)?;
            let values =
                split_string_by_regex(&text, &regex, a.get(2).is_some_and(Variant::is_truthy));
            Ok(O(rt.alloc_array_object(values)))
        },
    );
    rt.register_object_native(
        h,
        "replace",
        move |rt: &mut Runtime<H>, _, a: Vec<Variant>| {
            let text = regexp_target(&a)?;
            let replacement = a.get(1).ok_or_else(TjsError::bad_param_count)?;
            let re = regexp_regex(rt, h)?;
            let global = rt.object_member(h, "flags").to_tjs_string()?.contains('g');
            let mut out = String::new();
            let mut at = 0;
            for groups in re.captures_iter(&text) {
                let whole = groups.get(0).ok_or_else(TjsError::invalid_param)?;
                out.push_str(&text[at..whole.start()]);
                at = whole.end();
                if replacement.object_handle().is_some() {
                    let arg = O(rt.alloc_array_object(regexp_capture_values(Some(groups))));
                    out.push_str(
                        &rt.call_function(replacement.clone(), vec![arg])?
                            .to_tjs_string()?,
                    );
                } else {
                    out.push_str(&replacement.to_tjs_string()?);
                }
                if out.len() > 64 << 20 {
                    return Err(TjsError::runtime("RegExp.replace output size limit"));
                }
                if !global {
                    break;
                }
            }
            out.push_str(&text[at..]);
            Ok(S(out))
        },
    );
}
pub(super) fn search<H: TjsHost + 'static>(
    rt: &mut Runtime<H>,
    h: ObjectHandle,
    args: &[Variant],
    update: bool,
    return_array: bool,
) -> Result<Variant> {
    let text = regexp_target(args)?;
    let start = rt.object_member(h, "__start").to_integer()? as u32 as usize;
    let mut units = 0;
    let offset = text.char_indices().find_map(|(i, c)| {
        let n = units;
        units += c.len_utf16();
        (n == start).then_some(i)
    });
    let regex = regexp_regex(rt, h)?;
    let hit = offset.and_then(|i| regex.captures(&text[i..]));
    let matched = hit.is_some();
    let range = hit.as_ref().and_then(|c| c.get(0)).map(|m| m.range());
    let values = regexp_capture_values(hit);
    let whole = values.first().cloned().unwrap_or_else(|| S(String::new()));
    let last = values.last().cloned().unwrap_or_else(|| S(String::new()));
    let array = O(rt.alloc_array_object(values));
    if !update {
        return Ok(array);
    }
    let mut before = offset.unwrap_or(text.len());
    let mut index = start;
    let mut end = start;
    if let Some(i) = offset
        && let Some(m) = range
    {
        before = i + m.start;
        // Oniguruma region->beg[0] is a byte offset. krkrz adds it
        // unscaled to Index, but divides the end by sizeof(tjs_char).
        index += text[i..before].encode_utf16().count() * 2;
        end += text[i..i + m.end].encode_utf16().count();
        rt.set_object_member(h, "__regexp_right_context", S(text[i + m.end..].into()));
        if rt.object_member(h, "flags").to_tjs_string()?.contains('g') {
            rt.set_object_member(h, "__start", I(end as i64));
        }
    }
    for (key, value) in [
        ("__regexp_matches", array.clone()),
        ("__index", I(index as i64)),
        ("__lastIndex", I(end as i64)),
        ("__lastMatch", whole),
        ("__lastParen", last),
        ("__leftContext", S(text[..before].into())),
        ("__input", S(text)),
    ] {
        rt.set_object_member(h, key, value);
    }
    if let Some(class) = rt.global_member("RegExp").object_handle() {
        rt.set_object_member(class, "__last", O(h));
    }
    Ok(if return_array {
        array
    } else {
        I(matched.into())
    })
}
