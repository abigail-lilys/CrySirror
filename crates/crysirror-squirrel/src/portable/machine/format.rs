// SPDX-License-Identifier: MPL-2.0
//! Bounded formatter for sqstdlib/sqstdstring.cpp at krkr2 dec49af9.
//! Parse guest format strings locally, never pass them to a host printf.
use super::*;

fn digits(it: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Result<usize> {
    let mut v = 0;
    while let Some(n) = it.peek().and_then(|c| c.to_digit(10)) {
        it.next();
        v = v * 10 + n as usize;
        ensure!(v <= 4096, "format field too large");
    }
    Ok(v)
}
fn trim_zeros(v: &str) -> &str {
    if v.contains('.') {
        v.trim_end_matches('0').trim_end_matches('.')
    } else {
        v
    }
}
fn number(f: f64, ty: char, p: usize, hash: bool) -> String {
    let g = matches!(ty, 'g' | 'G');
    let exp = if f > 0. { f.log10().floor() as i32 } else { 0 };
    let p = if g { p.max(1) } else { p };
    let mut out = if matches!(ty, 'e' | 'E') || (g && (exp < -4 || exp >= p as i32)) {
        let e = format!("{:.*e}", p - usize::from(g), f);
        if let Some((n, power)) = e.split_once('e') {
            let n = if g && !hash { trim_zeros(n) } else { n };
            format!("{n}e{:+03}", power.parse::<i32>().unwrap_or(0))
        } else {
            e
        }
    } else {
        let count = if g {
            (p as i32 - exp - 1).clamp(0, 4100) as usize
        } else {
            p
        };
        let f = format!("{f:.count$}");
        if g && !hash {
            trim_zeros(&f).to_owned()
        } else {
            f
        }
    };
    if ty.is_ascii_uppercase() {
        out.make_ascii_uppercase()
    }
    out
}
pub(super) fn render(args: &[V]) -> Result<String> {
    let Some(S(fmt)) = args.first() else {
        bail!("expected format string")
    };
    let mut args = args[1..].iter();
    let mut it = fmt.chars().peekable();
    let mut out = String::new();
    while let Some(ch) = it.next() {
        ensure!(out.len() < 1 << 20, "format result limit");
        if ch != '%' {
            out.push(ch);
            continue;
        }
        if it.next_if_eq(&'%').is_some() {
            out.push('%');
            continue;
        }
        let mut flags = String::new();
        while let Some(f) = it.next_if(|c| "-+ #0".contains(*c)) {
            ensure!(flags.len() < 20, "invalid format flags");
            flags.push(f);
        }
        let width = digits(&mut it)?;
        let precision = it.next_if_eq(&'.').map(|_| digits(&mut it)).transpose()?;
        let ty = it.next().context("missing format specifier")?;
        let x = args.next().context("missing format argument")?;
        let hash = flags.contains('#');
        let mut sign = "";
        if matches!(ty, 'i' | 'd' | 'f' | 'g' | 'G' | 'e' | 'E') {
            sign = if x.float()?.is_sign_negative() {
                "-"
            } else if flags.contains('+') {
                "+"
            } else if flags.contains(' ') {
                " "
            } else {
                ""
            };
        }
        let mut body = match ty {
            's' => x
                .text()?
                .chars()
                .take(precision.unwrap_or(usize::MAX))
                .collect(),
            'c' => char::from_u32(x.int()? as u32)
                .context("format character")?
                .to_string(),
            'i' | 'd' => x.int()?.unsigned_abs().to_string(),
            'u' => (x.int()? as u32).to_string(),
            'x' | 'X' | 'o' => {
                let n = x.int()? as u32;
                if hash && n != 0 {
                    sign = match ty {
                        'x' => "0x",
                        'X' => "0X",
                        _ => "0",
                    }
                }
                match ty {
                    'x' => format!("{n:x}"),
                    'X' => format!("{n:X}"),
                    _ => format!("{n:o}"),
                }
            }
            'f' | 'g' | 'G' | 'e' | 'E' => {
                number(x.float()?.abs(), ty, precision.unwrap_or(6), hash)
            }
            _ => bail!("unsupported format specifier"),
        };
        let int = "iduxXo".contains(ty);
        if let Some(p) = precision.filter(|_| int) {
            body = format!("{}{}", "0".repeat(p.saturating_sub(body.len())), body);
        }
        let pad = width.saturating_sub(sign.len() + body.encode_utf16().count());
        let zero = flags.contains('0') && !matches!(ty, 's' | 'c') && (!int || precision.is_none());
        if flags.contains('-') {
            out.push_str(sign);
            out.push_str(&body);
            out.push_str(&" ".repeat(pad))
        } else if zero {
            out.push_str(sign);
            out.push_str(&"0".repeat(pad));
            out.push_str(&body)
        } else {
            out.push_str(&" ".repeat(pad));
            out.push_str(sign);
            out.push_str(&body)
        }
    }
    ensure!(out.len() <= 1 << 20, "format result limit");
    Ok(out)
}
