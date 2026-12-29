//! `S_MOD`: put one value in the place of the first matching field of a text.
//! The surrounding bytes keep their encoding. Behaviour follows xsystem4
//! `format.c` and libsys4 `string.c`.
use anyhow::{Result, ensure};

/// The original formats numbers in a buffer of this size.
const FIELD: usize = 510;
const TEXT: usize = 4_000_000;

#[derive(Clone, Copy, Debug)]
pub enum Value<'a> {
    Integer(i32),
    Float(f32),
    Bytes(&'a [u8]),
}

struct Field {
    code: u8,
    width: usize,
    precision: usize,
    zero: bool,
    end: usize,
}

fn number(text: &[u8], at: &mut usize) -> Result<usize> {
    let mut n = 0;
    while let Some(c @ b'0'..=b'9') = text.get(*at) {
        n = n * 10 + usize::from(c - b'0');
        ensure!(n <= FIELD, "System4 text field width");
        *at += 1;
    }
    Ok(n)
}

/// The field that begins at a percent sign, if it is one.
fn field(text: &[u8], start: usize) -> Result<Option<Field>> {
    let mut f = Field { code: 0, width: 0, precision: 6, zero: false, end: start + 1 };
    loop {
        match text.get(f.end) {
            Some(b'0') => {
                f.zero = true;
                f.end += 1;
            }
            Some(b'1'..=b'9') => f.width = number(text, &mut f.end)?,
            Some(b'.') => {
                f.end += 1;
                f.precision = number(text, &mut f.end)?;
            }
            Some(&c @ (b'd' | b'D' | b'f' | b'F' | b's' | b'c' | b'b')) => {
                f.code = c;
                f.end += 1;
                return Ok(Some(f));
            }
            _ => return Ok(None),
        }
    }
}

fn pad(text: &str, f: &Field) -> String {
    let missing = f.width.saturating_sub(text.len());
    match text.strip_prefix('-') {
        _ if missing == 0 => text.into(),
        Some(digits) if f.zero => format!("-{}{digits}", "0".repeat(missing)),
        _ if f.zero => format!("{}{text}", "0".repeat(missing)),
        _ => format!("{}{text}", " ".repeat(missing)),
    }
}

/// Digits and signs of Shift-JIS at double width.
fn wide(text: &str) -> Vec<u8> {
    text.bytes()
        .flat_map(|c| match c {
            b'0'..=b'9' => [0x82, 0x4f + (c - b'0')],
            b'-' => [0x81, 0x7c],
            b'.' => [0x81, 0x44],
            _ => [0x81, 0x40],
        })
        .collect()
}

/// `None` when no field takes the value.
pub fn format_one(text: &[u8], value: Value<'_>) -> Result<Option<Vec<u8>>> {
    let text = text.split(|b| *b == 0).next().unwrap_or(text);
    for start in (0..text.len()).filter(|&i| text[i] == b'%') {
        let Some(f) = field(text, start)? else { continue };
        let shown = match (f.code, value) {
            (b'd', Value::Integer(v)) => pad(&v.to_string(), &f).into_bytes(),
            (b'D', Value::Integer(v)) => wide(&pad(&v.to_string(), &f)),
            (b'c', Value::Integer(v)) if (v as u32) < 0x100 => vec![v as u8],
            (b'c', Value::Integer(v)) => vec![v as u8, (v >> 8) as u8],
            (b'b', Value::Integer(v)) => (if v != 0 { "true" } else { "false" }).into(),
            (b'f', Value::Float(v)) => pad(&format!("{v:.*}", f.precision), &f).into_bytes(),
            (b'F', Value::Float(v)) => {
                // The original leaves a stray letter behind.
                let mut out = wide(&pad(&format!("{v:.*}", f.precision), &f));
                out.push(b'F');
                out
            }
            (b's', Value::Bytes(v)) => {
                let mut out = vec![b' '; f.width.saturating_sub(v.len())];
                out.extend_from_slice(v);
                out
            }
            _ => continue,
        };
        ensure!(text.len() + shown.len() <= TEXT, "System4 formatted text budget");
        return Ok(Some([&text[..start], &shown, &text[f.end..]].concat()));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_field_of_the_right_type_is_filled() {
        let one = |t: &str, v| format_one(t.as_bytes(), v).unwrap().map(|b| String::from_utf8(b).unwrap());
        let filled = |t, v| one(t, v).unwrap();
        assert_eq!(filled("%s: %d/%d", Value::Integer(7)), "%s: 7/%d");
        assert_eq!(filled("[%5d]", Value::Integer(-42)), "[  -42]");
        assert_eq!(filled("[%05d]", Value::Integer(-42)), "[-0042]");
        assert_eq!(filled("%.2f", Value::Float(1.005)), "1.00");
        assert_eq!(filled("%f", Value::Float(0.5)), "0.500000");
        assert_eq!(filled("100% %4s!", Value::Bytes(b"ab")), "100%   ab!");
        assert_eq!(filled("%b", Value::Integer(2)), "true");
        assert_eq!(one("%d%%", Value::Bytes(b"x")), None);
        assert_eq!(format_one(b"%D", Value::Integer(-10)).unwrap().unwrap(), [0x81, 0x7c, 0x82, 0x50, 0x82, 0x4f]);
    }
}
