// SPDX-License-Identifier: MPL-2.0
//! Source tokens for the portable compiler (sqlexer.cpp).
use super::*;
pub(super) fn tokens(mut s: &str) -> Result<Vec<String>> {
    ensure!(s.len() <= 4 << 20, "source size");
    s = s.trim_start_matches('\u{feff}');
    let mut out = vec![];
    while !s.is_empty() {
        ensure!(out.len() < 262144, "token limit");
        let b = s.as_bytes();
        match b[0] {
            b if b.is_ascii_whitespace() => s = s.trim_start(),
            _ if s.starts_with("//") || s.starts_with('#') => {
                s = s.split_once('\n').map_or("", |(_, tail)| tail)
            }
            _ if s.starts_with("/*") => s = s[2..].split_once("*/").context("unclosed comment")?.1,
            _ if s.starts_with("@\"") || matches!(b[0], b'"' | b'\'') => {
                let verb = b[0] == b'@';
                let end = b[verb as usize] as char;
                s = &s[1 + verb as usize..];
                let mut val = String::new();
                loop {
                    let ch = s.chars().next().context("unclosed literal")?;
                    s = &s[ch.len_utf8()..];
                    if ch == end {
                        if verb && s.starts_with('"') {
                            s = &s[1..];
                            val.push(ch);
                            continue;
                        }
                        break;
                    }
                    if ch == '\\' && !verb {
                        let escaped = s.chars().next().context("invalid escape")?;
                        s = &s[escaped.len_utf8()..];
                        val.push(match escaped {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            'a' => '\x07',
                            'b' => '\x08',
                            'v' => '\x0b',
                            'f' => '\x0c',
                            '0' => '\0',
                            'x' | 'u' | 'U' => {
                                let max = match escaped {
                                    'u' => 4,
                                    'U' => 8,
                                    _ => 2,
                                };
                                let count = s
                                    .bytes()
                                    .take(max)
                                    .take_while(u8::is_ascii_hexdigit)
                                    .count();
                                let u = u32::from_str_radix(&s[..count], 16)?;
                                s = &s[count..];
                                char::from_u32(u).context("invalid character")?
                            }
                            '\\' | '\'' | '"' => escaped,
                            _ => bail!("unknown escape"),
                        })
                    } else {
                        val.push(ch)
                    }
                }
                if end == '\'' {
                    ensure!(val.chars().count() == 1, "invalid character literal");
                    out.push((val.chars().next().unwrap() as u32).to_string())
                } else {
                    out.push(format!("\"{val}"))
                }
            }
            b'0' if s.starts_with("0x") || s.starts_with("0X") => {
                let n = s[2..].bytes().take_while(u8::is_ascii_hexdigit).count() + 2;
                let v = u64::from_str_radix(&s[2..n], 16)?;
                out.push(s[..n].to_string());
                s = &s[n..];
                let _ = v;
            }
            b'0'..=b'9' => {
                let mut n = s.bytes().take_while(u8::is_ascii_digit).count();
                if b.get(n) == Some(&b'.') {
                    n += 1;
                    n += s[n..].bytes().take_while(u8::is_ascii_digit).count()
                }
                if matches!(b.get(n), Some(b'e' | b'E')) {
                    n += 1;
                    if matches!(b.get(n), Some(b'+' | b'-')) {
                        n += 1
                    }
                    n += s[n..].bytes().take_while(u8::is_ascii_digit).count()
                }
                out.push(s[..n].to_owned());
                s = &s[n..];
            }
            b if b.is_ascii_alphabetic() || b == b'_' || b >= 128 => {
                let n = s
                    .bytes()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c >= 128)
                    .count();
                out.push(s[..n].into());
                s = &s[n..]
            }
            _ => {
                let op = [
                    "...", ">>>", "<=>", "<-", "::", "++", "--", "==", "!=", "<=", ">=", "+=",
                    "-=", "*=", "/=", "%=", "&&", "||", "<<", ">>",
                ]
                .into_iter()
                .find(|p| s.starts_with(p))
                .unwrap_or(&s[..1]);
                out.push(op.into());
                s = &s[op.len()..];
            }
        }
    }
    Ok(out)
}
