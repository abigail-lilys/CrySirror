// SPDX-License-Identifier: MPL-2.0
//! Array.pack and octet.unpack, krkrz fd5c4baa tjs2/tjsOctPack.cpp.
//! Native integer widths follow the 32-bit Windows TJS ABI on every target.
use crate::{
    error::{Result, TjsError},
    runtime::Variant as V,
};
use base64::{Engine, engine::general_purpose::STANDARD};
const LIMIT: usize = 16 * 1024 * 1024;
fn limit() -> TjsError {
    TjsError::runtime("pack template or output limit")
}
fn template(args: &[V]) -> Result<Vec<(u8, Option<usize>)>> {
    let V::String(text) = args.first().ok_or_else(TjsError::bad_param_count)? else {
        return Err(TjsError::invalid_param());
    };
    if text.len() > 65536 {
        return Err(limit());
    }
    let mut it = text.bytes().peekable();
    let mut result = vec![];
    while let Some(k) = it.next() {
        if !b"aAbBcCdfhHiIlLnNpPsSvVuwxX@m".contains(&k) {
            return Err(TjsError::runtime("unknown pack template character"));
        }
        let n = if it.next_if_eq(&b'*').is_some() {
            None
        } else if it.peek().is_some_and(u8::is_ascii_digit) {
            let mut n = 0;
            while let Some(ch) = it.next_if(u8::is_ascii_digit) {
                n = n * 10 + usize::from(ch - b'0');
                if n > LIMIT {
                    return Err(limit());
                }
            }
            Some(n)
        } else {
            Some(1)
        };
        result.push((k, n))
    }
    Ok(result)
}
fn size(k: u8) -> Result<usize> {
    Ok(match k {
        b'c' | b'C' => 1,
        b's' | b'S' | b'n' | b'v' => 2,
        b'i' | b'I' | b'l' | b'L' | b'N' | b'V' | b'f' => 4,
        b'd' => 8,
        _ => return Err(TjsError::runtime("unsupported pack directive")),
    })
}
fn extend(buf: &mut Vec<u8>, n: usize, fill: u8) -> Result<&mut [u8]> {
    let base = buf.len();
    if n > LIMIT - base {
        return Err(limit());
    }
    buf.resize(base + n, fill);
    Ok(&mut buf[base..])
}
fn group(k: u8) -> (usize, usize) {
    match k.to_ascii_lowercase() {
        b'b' => (8, 1),
        b'h' => (2, 4),
        _ => (1, 8),
    }
}
fn shift(k: u8, i: usize, per: usize, bits: usize) -> usize {
    (if k.is_ascii_uppercase() {
        per - 1 - i % per
    } else {
        i % per
    }) * bits
}
pub(crate) fn pack(args: &[V], values: &[V]) -> Result<V> {
    let mut out = vec![];
    let mut i = 0;
    for (k, n) in template(args)? {
        if i >= values.len() {
            break;
        }
        match k {
            b'x' => {
                extend(&mut out, n.unwrap_or(0), 0)?;
            }
            b'X' => out.truncate(out.len().saturating_sub(n.unwrap_or(0))),
            b'@' => out.resize(out.len().max(n.unwrap_or(0)), 0),
            b'p' | b'P' => i += 1, // the native template reserves the argument, emits no address
            b'm' | b'a' | b'A' | b'b' | b'B' | b'h' | b'H' => loop {
                let text = values[i].to_tjs_string()?;
                i += 1;
                if text.len() > LIMIT {
                    return Err(limit());
                }
                if k == b'm' {
                    let data = STANDARD
                        .decode(text.as_bytes())
                        .map_err(|_| TjsError::invalid_param())?;
                    extend(&mut out, data.len(), 0)?.copy_from_slice(&data);
                } else {
                    let (per, bits) = group(k);
                    let count = n.unwrap_or_else(|| text.encode_utf16().count());
                    let buf = extend(
                        &mut out,
                        count.div_ceil(per),
                        if k == b'A' { 32 } else { 0 },
                    )?;
                    for (j, x) in text
                        .encode_utf16()
                        .take(count)
                        .take_while(|&x| x != 0)
                        .enumerate()
                    {
                        if bits == 8 {
                            buf[j] = x as u8
                        } else {
                            let digit = char::from_u32(x.into())
                                .and_then(|c| c.to_digit(1 << bits))
                                .ok_or_else(TjsError::invalid_param)?;
                            buf[j / per] |= (digit as u8) << shift(k, j, per, bits);
                        }
                    }
                }
                if n.is_some() || i == values.len() {
                    break;
                }
            },
            _ => {
                let width = size(k)?;
                let end = values.len().min(i + n.unwrap_or(values.len()));
                for v in &values[i..end] {
                    let raw = match k {
                        b'f' => (v.to_real()? as f32).to_bits() as u64,
                        b'd' => v.to_real()?.to_bits(),
                        _ => v.to_integer()? as u64,
                    };
                    let buf = extend(&mut out, width, 0)?;
                    buf.copy_from_slice(&raw.to_le_bytes()[..width]);
                    if matches!(k, b'n' | b'N') {
                        buf.reverse()
                    }
                }
                i = end
            }
        }
    }
    Ok(if out.is_empty() {
        V::Null
    } else {
        V::Octet(out)
    })
}
pub(crate) fn unpack(data: &[u8], args: &[V]) -> Result<Vec<V>> {
    let mut out = vec![];
    let mut pos = 0;
    let mut budget = LIMIT;
    for (k, n) in template(args)? {
        if pos >= data.len() {
            break;
        }
        let src = &data[pos..];
        match k {
            b'x' => pos += n.unwrap_or(src.len()),
            b'X' => pos = pos.saturating_sub(n.unwrap_or(pos)),
            b'@' => pos = n.unwrap_or(src.len()),
            b'p' | b'P' => (),
            b'm' => {
                if src.len() > budget / 4 * 3 {
                    return Err(limit());
                }
                let text = STANDARD.encode(src);
                budget -= text.len();
                out.push(V::String(text));
                pos = data.len();
            }
            b'a' | b'A' | b'b' | b'B' | b'h' | b'H' => {
                let (per, bits) = group(k);
                let count = n.unwrap_or(usize::MAX).min(src.len().saturating_mul(per));
                budget = budget.checked_sub(count).ok_or_else(limit)?;
                let mut text = String::with_capacity(count);
                for j in 0..count {
                    let x = src[j / per] >> shift(k, j, per, bits);
                    if bits == 8 {
                        if x != 0 {
                            text.push(char::from(x))
                        }
                    } else {
                        text.push(char::from(
                            b"0123456789abcdef"[(x as usize) & ((1 << bits) - 1)],
                        ))
                    }
                }
                out.push(V::String(text));
                pos += count.div_ceil(per);
            }
            _ => {
                let width = size(k)?;
                let count = (src.len() / width).min(n.unwrap_or(usize::MAX));
                if count + out.len() > 1_048_576 {
                    return Err(limit());
                }
                for chunk in src.chunks_exact(width).take(count) {
                    let mut raw = [0u8; 8];
                    raw[..width].copy_from_slice(chunk);
                    if matches!(k, b'n' | b'N') {
                        raw[..width].reverse()
                    }
                    let x = u64::from_le_bytes(raw);
                    out.push(match k {
                        b'c' => V::Integer(x as i8 as i64),
                        b's' => V::Integer(x as i16 as i64),
                        b'i' | b'l' => V::Integer(x as i32 as i64),
                        b'f' => V::Real(f32::from_bits(x as u32).into()),
                        b'd' => V::Real(f64::from_bits(x)),
                        _ => V::Integer(x as i64),
                    });
                }
                pos += count * width;
            }
        }
    }
    Ok(out)
}
