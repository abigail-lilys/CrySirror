// SPDX-License-Identifier: MPL-2.0
//! VBScript runtime functions. Positions are one-based UTF-16 indices.
use super::*;
use V::{Integer as I, Real as F, String as Str};
fn set_error(rt: &mut Rt, h: H, n: i64, source: String, description: String) {
    rt.set_object_member(h, "Number", I(n));
    rt.set_object_member(h, "Source", Str(source));
    rt.set_object_member(h, "Description", Str(description));
}
pub(super) fn err_object(rt: &mut Rt, global: H) -> H {
    if let Some(h) = rt.object_member(global, "err").object_handle() {
        return h;
    }
    let h = rt.alloc_ordinary_object();
    set_error(rt, h, 0, String::new(), String::new());
    rt.register_object_native(h, "Clear", move |rt: &mut Rt, _, _| {
        set_error(rt, h, 0, String::new(), String::new());
        rt.set_object_member(h, "__raised", I(0));
        Ok(V::Void)
    });
    rt.register_object_native(h, "Raise", move |rt: &mut Rt, _, a: Vec<V>| {
        let code = a
            .first()
            .ok_or_else(TjsError::bad_param_count)?
            .to_integer()?;
        let source = a
            .get(1)
            .map(V::to_tjs_string)
            .transpose()?
            .unwrap_or_else(|| "VBScript".into());
        let description = a
            .get(2)
            .map(V::to_tjs_string)
            .transpose()?
            .unwrap_or_else(|| format!("Error {code}"));
        set_error(rt, h, code, source, description.clone());
        rt.set_object_member(h, "__raised", I(1));
        Err(error(description))
    });
    rt.set_object_member(global, "err", V::Object(h));
    h
}
pub(super) fn record(rt: &mut Rt, global: H, e: TjsError) {
    let h = err_object(rt, global);
    if rt.object_member(h, "__raised").is_truthy() {
        rt.set_object_member(h, "__raised", I(0));
        return;
    }
    let desc = e.to_string();
    let code = if desc.contains("division by zero") {
        11
    } else if desc.contains("subscript") {
        9
    } else if desc.contains("ProgID") {
        429
    } else if desc.contains("duplicate key") {
        457
    } else if desc.contains("object") {
        424
    } else {
        5
    };
    set_error(rt, h, code, "VBScript".into(), desc);
}
pub(super) fn builtin(rt: &mut Rt, k: &str, a: Vec<V>) -> Result<V> {
    let get = |i: usize| {
        a.get(i)
            .ok_or_else(|| error(format!("missing argument in {k}")))
    };
    let text = |i| get(i)?.to_tjs_string();
    let opt = |i: usize, d: i64| {
        a.get(i)
            .filter(|v| !matches!(v, V::Void))
            .map(V::to_integer)
            .transpose()
            .map(|v| v.unwrap_or(d))
    };
    let num = |i| get(i)?.to_real();
    let one_based = |v: i64| {
        usize::try_from(v)
            .map_err(error)?
            .checked_sub(1)
            .ok_or_else(|| error("invalid start"))
    };
    let result = match k {
        "vartype" | "typename" => {
            let v = get(0)?;
            let (t, n) = match v {
                V::Void => (0, "Empty"),
                V::Null => (1, "Null"),
                V::Integer(i) if i16::try_from(*i).is_ok() => (2, "Integer"),
                V::Integer(_) => (3, "Long"),
                V::Real(_) => (5, "Double"),
                V::String(_) => (8, "String"),
                V::Octet(_) => (8209, "Byte()"),
                _ if v
                    .object_handle()
                    .is_some_and(|h| rt.array_elements(h).is_some()) =>
                {
                    (8204, "Variant()")
                }
                _ => (9, "Object"),
            };
            if k == "vartype" { I(t) } else { Str(n.into()) }
        }
        "isnumeric" => boolean(match get(0)? {
            V::Integer(_) | V::Real(_) => true,
            V::String(s) => s.trim().parse::<f64>().is_ok_and(f64::is_finite),
            _ => false,
        }),
        "lenb" => I((text(0)?.encode_utf16().count() * 2) as i64),
        "strreverse" => Str(text(0)?.chars().rev().collect()),
        "strcomp" => {
            let (mut s, mut t) = (text(0)?, text(1)?);
            if opt(2, 0)? == 1 {
                s = s.to_lowercase();
                t = t.to_lowercase();
            }
            I(s.encode_utf16().cmp(t.encode_utf16()) as i64)
        }
        "space" | "string" => {
            let n = usize::try_from(get(0)?.to_integer()?).map_err(error)?;
            if n > 4 << 20 {
                return Err(error("string too long"));
            }
            let c = if k == "space" {
                ' '
            } else if let V::String(s) = get(1)? {
                s.chars().next().ok_or_else(|| error("empty character"))?
            } else {
                char::from_u32(get(1)?.to_integer()? as u8 as u32).unwrap()
            };
            Str(c.to_string().repeat(n))
        }
        "instrrev" => {
            let (mut s, mut pat) = (text(0)?, text(1)?);
            let pos = opt(2, -1)?;
            let len = s.encode_utf16().count();
            if pos == 0 || pos < -1 {
                return Err(error("invalid start"));
            }
            if pos > len as i64 || s.is_empty() {
                return Ok(I(0));
            }
            if pos >= 1 {
                s = String::from_utf16_lossy(
                    &s.encode_utf16().take(pos as usize).collect::<Vec<_>>(),
                );
            }
            if pat.is_empty() {
                return Ok(I(s.encode_utf16().count() as i64));
            }
            if opt(3, 0)? == 1 {
                s = s.to_lowercase();
                pat = pat.to_lowercase();
            }
            I(s.rfind(&pat)
                .map_or(0, |i| s[..i].encode_utf16().count() as i64 + 1))
        }
        "replace" | "split" => {
            let split = k == "split";
            let pat = if split && a.len() < 2 {
                " ".into()
            } else {
                text(1)?
            };
            let sub = if split { String::new() } else { text(2)? };
            let offset = if split { 0 } else { one_based(opt(3, 1)?)? };
            let s =
                String::from_utf16_lossy(&text(0)?.encode_utf16().skip(offset).collect::<Vec<_>>());
            let limit = opt(if split { 2 } else { 4 }, -1)?;
            let fold = opt(if split { 3 } else { 5 }, 0)? == 1;
            if limit < -1 {
                return Err(error("negative count"));
            }
            if split && (limit == 0 || s.is_empty()) {
                return Ok(V::Object(rt.alloc_array_object(vec![])));
            }
            if pat.is_empty() {
                return Ok(if split {
                    V::Object(rt.alloc_array_object(vec![Str(s)]))
                } else {
                    Str(s)
                });
            }
            let count = if limit < 0 {
                usize::MAX
            } else {
                limit as usize - usize::from(split)
            };
            let mut build = regex::RegexBuilder::new(&regex::escape(&pat));
            build.case_insensitive(fold);
            let re = build.build().map_err(error)?;
            let mut parts = vec![];
            let mut output = String::new();
            let mut pos = 0;
            for mat in re.find_iter(&s).take(count) {
                let prefix = &s[pos..mat.start()];
                if split {
                    if parts.len() >= 65535 {
                        return Err(error("array limit"));
                    }
                    parts.push(Str(prefix.into()));
                } else {
                    if output.len() + prefix.len() + sub.len() > 16 << 20 {
                        return Err(error("string too long"));
                    }
                    output.push_str(prefix);
                    output.push_str(&sub);
                }
                pos = mat.end();
            }
            if split {
                parts.push(Str(s[pos..].into()));
                V::Object(rt.alloc_array_object(parts))
            } else {
                output.push_str(&s[pos..]);
                Str(output)
            }
        }
        "filter" => {
            let pattern = text(1)?;
            let include = opt(2, -1)? != 0;
            let fold = opt(3, 0)? == 1;
            let re = regex::RegexBuilder::new(&regex::escape(&pattern))
                .case_insensitive(fold)
                .build()
                .map_err(error)?;
            let mut list = vec![];
            for item in rt
                .array_elements(obj(get(0)?.clone())?)
                .ok_or_else(|| error("array required"))?
            {
                let s = item.to_tjs_string()?;
                if re.is_match(&s) == include {
                    list.push(Str(s))
                }
            }
            V::Object(rt.alloc_array_object(list))
        }
        "atn" => F(num(0)?.atan()),
        "cos" => F(num(0)?.cos()),
        "sin" => F(num(0)?.sin()),
        "tan" => F(num(0)?.tan()),
        "exp" => F(num(0)?.exp()),
        "log" => F(num(0)?.ln()),
        "sgn" => I(if num(0)? == 0. {
            0
        } else if num(0)? < 0. {
            -1
        } else {
            1
        }),
        "oct" => Str(format!("{:o}", get(0)?.to_integer()? as u32)),
        "cbyte" => I(u8::try_from(num(0)?.round_ties_even() as i64)
            .map_err(error)?
            .into()),
        "round" => {
            let n = opt(1, 0)?;
            if !(0..=28).contains(&n) {
                return Err(error("decimal places"));
            }
            let unit = 10f64.powi(n as i32);
            F((num(0)? * unit).round_ties_even() / unit)
        }
        _ => return Err(error(format!("unknown function {k}"))),
    };
    if matches!(result,F(x) if !x.is_finite()) {
        return Err(error("numeric overflow"));
    }
    Ok(result)
}
