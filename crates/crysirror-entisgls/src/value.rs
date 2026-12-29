// SPDX-License-Identifier: MPL-2.0
use crate::image::{STRING_LIMIT, Text};
use anyhow::{Result, bail, ensure};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Null,
    Int(i64),
    // Stored values retain the ABI mask. Operand reads expose a plain integer.
    Masked(i64, i64),
    Real(f64),
    Str(Text),
    StringCursor(Text, usize),
    Object(std::sync::Arc<u32>),
    Fields(&'static str, std::sync::Arc<[(&'static str, i32)]>),
    Message(std::sync::Arc<u32>),
    Ref(usize),
    Slot(usize),
    Table(usize),
}

impl Value {
    pub fn typed_integer(ty: u8, value: i64) -> Result<Self> {
        // ECSInteger stores the sign separately in bit 63. For example
        // signed Int8 keeps bit 63 and bits 6..0, not the low eight bits.
        let mask = match ty {
            10 => i64::MIN,
            11 => i64::MIN | 0x7f,
            12 => 0xff,
            13 => i64::MIN | 0x7fff,
            14 => 0xffff,
            15 => i64::MIN | 0x7fff_ffff,
            16 => 0xffff_ffff,
            _ => bail!("invalid Cotopha integer type {ty}"),
        };
        Ok(Self::Masked(value, mask))
    }
    pub fn operand(self) -> Self {
        if let Self::StringCursor(s, _) = self {
            Self::Str(s)
        } else if let Self::Masked(v, _) = self {
            Self::Int(v)
        } else {
            self
        }
    }
    pub fn handle(&self) -> Result<&std::sync::Arc<u32>> {
        match self {
            Self::Object(id) | Self::Message(id) => Ok(id),
            _ => bail!("expected Cotopha object"),
        }
    }
    pub fn boolean(value: bool) -> Self {
        Self::Int(-i64::from(value))
    }
    pub fn truth(&self) -> Result<bool> {
        Ok(match self {
            Self::Null => false,
            Self::Int(i) => *i != 0,
            Self::Real(x) => *x != 0.,
            Self::Str(s) => !s.is_empty(),
            _ => bail!("object has no scalar truth value"),
        })
    }
    pub fn integer(&self) -> Result<i64> {
        match self {
            Self::Int(i) => Ok(*i),
            Self::Real(x) => Ok(*x as i64),
            Self::Str(s) => Ok(parse_integer(s)),
            _ => bail!("expected number"),
        }
    }
    pub(crate) fn real(&self) -> Result<f64> {
        match self {
            Self::Int(i) => Ok(*i as f64),
            Self::Real(x) => Ok(*x),
            Self::Str(s) => Ok(s
                .trim_start()
                .split(|c: char| !c.is_ascii_digit() && !"+-.Ee".contains(c))
                .next()
                .unwrap_or("")
                .parse::<f64>()
                .unwrap_or(0.)),
            _ => bail!("expected number"),
        }
    }
    pub fn text(&self) -> Result<Text> {
        Ok(match self {
            Self::Str(s) => s.clone(),
            Self::Int(i) => i.to_string().into(),
            Self::Real(x) => x.to_string().into(),
            _ => bail!("expected printable scalar"),
        })
    }
    pub fn assign(&self, rhs: Self) -> Result<Self> {
        Ok(match self {
            Self::Null => rhs,
            Self::Int(_) => Self::Int(rhs.integer()?),
            Self::Masked(_, mask) => {
                let n = rhs.integer()? & mask;
                Self::Masked(n | ((n >> 63) & !mask), *mask)
            }
            Self::Real(_) => Self::Real(rhs.real()?),
            Self::Str(_) | Self::StringCursor(..) => Self::Str(rhs.text()?),
            _ => bail!("unsupported object assignment"),
        })
    }
    pub fn integer_call(n: i64, name: &str, args: &[Self]) -> Result<Self> {
        if name == "Char" && args.is_empty() {
            return Ok(Self::Str(String::from_utf16(&[n as u16])?.into()));
        }
        if let ("TestBit", [index]) = (name, args) {
            let i = index.integer()?;
            return Ok(Self::boolean((0..64).contains(&i) && ((n >> i) & 1) != 0));
        }
        ensure!(
            name == "Format" && args.len() <= 2,
            "unsupported Integer.{name}/{}",
            args.len()
        );
        let radix = args.first().map(Self::integer).transpose()?.unwrap_or(0) as i32;
        let width = args.get(1).map(Self::integer).transpose()?.unwrap_or(0);
        // Positive explicit bases display the unsigned bit pattern. A
        // negative base requests signed output, including the sign in width.
        let signed = radix <= 1 && n < 0;
        let base = if radix.unsigned_abs() < 2 {
            10
        } else {
            u64::from(radix.unsigned_abs())
        };
        let mut value = if signed { n.unsigned_abs() } else { n as u64 };
        let width = if (1..=256).contains(&width) {
            width as usize
        } else {
            value.checked_ilog(base).unwrap_or(0) as usize + 1 + usize::from(signed)
        };
        let mut chars = vec![b'0'; width];
        for c in chars.iter_mut().rev() {
            *c = b"0123456789ABCDEF"
                .get((value % base) as usize)
                .copied()
                .unwrap_or(b'?');
            value /= base;
        }
        if signed {
            chars[0] = b'-';
        }
        Ok(Self::Str(String::from_utf8(chars)?.into()))
    }
    pub fn string_call(text: &str, name: &str, args: &[Self]) -> Result<Self> {
        if args.is_empty() {
            let file = text.rsplit(['/', '\\', ':']).next().unwrap_or("");
            let (title, ext) = file.rsplit_once('.').unwrap_or((file, ""));
            match name {
                "ParseFileExtension" => return Ok(Self::Str(ext.into())),
                "ParseFileTitle" => return Ok(Self::Str(title.into())),
                "ParseFileName" => return Ok(Self::Str(file.into())),
                _ => {}
            }
        }
        let units: Vec<_> = text.encode_utf16().collect();
        Self::string_units(&units, name, args)
    }
    pub fn string_units(units: &[u16], name: &str, args: &[Self]) -> Result<Self> {
        let len = units.len();
        let count = |i: usize| -> Result<usize> { Ok(usize::try_from(args[i].integer()?)?) };
        let (start, end) = match (name, args.len()) {
            ("Find", 1 | 2) => {
                let key = args[0].text()?.encode_utf16().collect::<Vec<_>>();
                let from = args
                    .get(1)
                    .map(Value::integer)
                    .transpose()?
                    .unwrap_or(0)
                    .max(0) as usize;
                let found = units.get(from..).and_then(|tail| {
                    if key.is_empty() {
                        Some(0)
                    } else {
                        tail.windows(key.len()).position(|w| w == key)
                    }
                });
                return Ok(Self::Int(found.map_or(-1, |i| (i + from) as i64)));
            }
            ("GetLength", 0) => return Ok(Self::Int(len as i64)),
            ("Char", 0 | 1) => {
                let index = if args.is_empty() { 0 } else { count(0)? };
                return Ok(Self::Int(units.get(index).copied().unwrap_or(0).into()));
            }
            ("Left", 1) => (0, count(0)?.min(len)),
            ("Right", 1) => (len.saturating_sub(count(0)?), len),
            ("Middle", 1 | 2) => {
                let start = count(0)?.min(len);
                let end = if args.len() == 1 || args[1].integer()? == -1 {
                    len
                } else {
                    start.saturating_add(count(1)?).min(len)
                };
                (start, end)
            }
            _ => bail!("unsupported String.{name}/{}", args.len()),
        };
        Ok(Self::Str(String::from_utf16(&units[start..end])?.into()))
    }
    pub fn unary(self, op: u8) -> Result<Self> {
        Ok(match (op, self) {
            (0, x @ (Self::Int(_) | Self::Real(_))) => x,
            (1, Self::Int(i)) => Self::Int(i.wrapping_neg()),
            (1, Self::Real(x)) => Self::Real(-x),
            (2, Self::Int(i)) => Self::Int(!i),
            (3, x) => Self::boolean(!x.truth()?),
            _ => bail!("unsupported unary operator {op}"),
        })
    }
    pub fn binary(self, op: u8, rhs: Self) -> Result<Self> {
        if op == 8 || op == 9 {
            let (a, b) = (self.truth()?, rhs.truth()?);
            return Ok(Self::boolean(if op == 8 { a && b } else { a || b }));
        }
        if let Self::Str(a) = self {
            ensure!(op == 0, "unsupported string operator {op}");
            let b = rhs.text()?;
            ensure!(
                a.len() + b.len() <= STRING_LIMIT,
                "Cotopha concatenation limit"
            );
            return Ok(Self::Str(format!("{a}{b}").into()));
        }
        if matches!(self, Self::Real(_)) || matches!(rhs, Self::Real(_)) {
            let (a, b) = (self.real()?, rhs.real()?);
            return Ok(Self::Real(match op {
                0 => a + b,
                1 => a - b,
                2 => a * b,
                3 => a / b,
                _ => bail!("unsupported real operator {op}"),
            }));
        }
        let (a, b) = (self.integer()?, rhs.integer()?);
        Ok(Self::Int(match op {
            0 => a.wrapping_add(b),
            1 => a.wrapping_sub(b),
            2 => a.wrapping_mul(b),
            3 | 4 if b == 0 => bail!("integer division by zero"),
            3 => a.wrapping_div(b),
            4 => a.wrapping_rem(b),
            5 => a & b,
            6 => a | b,
            7 => a ^ b,
            10 => a.wrapping_shr(b as u32),
            11 => a.wrapping_shl(b as u32),
            _ => bail!("unsupported operator {op}"),
        }))
    }
    pub fn compare(self, op: u8, rhs: Self) -> Result<Self> {
        if matches!(op, 6 | 7) {
            let equal = match (&self, &rhs) {
                (Self::Null, Self::Null) => true,
                (Self::Object(a), Self::Object(b)) | (Self::Message(a), Self::Message(b)) => {
                    std::sync::Arc::ptr_eq(a, b)
                }
                (Self::Table(a), Self::Table(b)) => a == b,
                (Self::Null, _) | (_, Self::Null) => false,
                _ => bail!("unsupported reference comparison"),
            };
            return Ok(Self::boolean(equal == (op == 7)));
        }
        fn cmp<T: PartialOrd>(a: T, b: T, op: u8) -> Result<bool> {
            Ok(match op {
                0 => a != b,
                1 => a == b,
                2 => a < b,
                3 => a <= b,
                4 => a > b,
                5 => a >= b,
                _ => bail!("unsupported comparison {op}"),
            })
        }
        Ok(Self::boolean(match (&self, &rhs) {
            (Self::Str(a), Self::Str(b)) => cmp(
                a.encode_utf16().collect::<Vec<_>>(),
                b.encode_utf16().collect(),
                op,
            )?,
            (Self::Int(a), Self::Int(b)) => cmp(a, b, op)?,
            _ => cmp(self.real()?, rhs.real()?, op)?,
        }))
    }
}

// Byte offsets stay on scalar boundaries. Scripts address UTF-16 units.
pub(crate) fn scan(s: &str, start: usize, name: &str, args: &[Value]) -> Result<(Value, usize)> {
    let mut rest = s
        .get(start..)
        .ok_or_else(|| anyhow::anyhow!("invalid string position"))?;
    let space = |c: char| c <= ' ';
    if matches!(
        name,
        "SeekNext" | "NextString" | "NextNeedChar" | "NextToken"
    ) {
        rest = rest.trim_start_matches(space);
    }
    let pos = s.len() - rest.len();
    let first = rest.chars().next();
    let (len, consumed) = match (name, args) {
        ("SeekNext", []) => return Ok((Value::boolean(rest.is_empty()), pos)),
        ("GetIndex", []) => return Ok((Value::Int(s[..pos].encode_utf16().count() as i64), pos)),
        ("SeekIndex", a) if a.len() <= 1 => {
            let mut n = a
                .first()
                .map(Value::integer)
                .transpose()?
                .unwrap_or(0)
                .max(0) as usize;
            let mut at = 0;
            for c in s.chars() {
                if n == 0 {
                    break;
                }
                ensure!(n >= c.len_utf16(), "string index splits surrogate pair");
                n -= c.len_utf16();
                at += c.len_utf8();
            }
            return Ok((Value::Int(s[..at].encode_utf16().count() as i64), at));
        }
        ("NextChar", []) => {
            let n = first.map_or(0, char::len_utf8);
            (n, n)
        }
        ("NextNeedChar", [Value::Str(set)]) => {
            let n = first.filter(|&c| set.contains(c)).map_or(0, char::len_utf8);
            (n, n)
        }
        ("NextEnclosedString", [Value::Str(close)]) if !close.is_empty() => {
            let c = close.chars().next().unwrap();
            let n = rest.find(c).unwrap_or(rest.len());
            (n, if n < rest.len() { n + c.len_utf8() } else { n })
        }
        ("NextString", []) | ("NextEnclosedString", [Value::Str(_)]) => {
            let n = rest.find(space).unwrap_or(rest.len());
            (n, n)
        }
        ("NextToken", [] | [_]) => {
            let kind = token_kind(rest);
            let n = if kind == 2 {
                1
            } else {
                rest.find(|v: char| space(v) || char_kind(v) != kind)
                    .unwrap_or(rest.len())
            };
            (n, n)
        }
        _ => bail!("unsupported String.{name}/{}", args.len()),
    };
    Ok((Value::Str(rest[..len].into()), pos + consumed))
}

fn char_kind(c: char) -> i64 {
    if "(){}[],;<>\"'".contains(c) {
        2
    } else if c.is_ascii_control() || (c.is_ascii_punctuation() && !"_?@".contains(c)) {
        1
    } else {
        0
    }
}
pub(crate) fn token_kind(s: &str) -> i64 {
    s.chars().next().map_or(-1, char_kind)
}

fn parse_integer(text: &str) -> i64 {
    let s = text.trim_start();
    let neg = s.starts_with('-');
    let body = s.strip_prefix(['+', '-']).unwrap_or(s).trim_start();
    let token = body
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or("");
    if !token.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return 0;
    }
    let (base, digits) = if let Some(n) = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
    {
        (16, n)
    } else {
        match token.as_bytes().last().map(u8::to_ascii_uppercase) {
            Some(b'H') => (16, &token[..token.len() - 1]),
            Some(b'B') => (2, &token[..token.len() - 1]),
            Some(b'O') => (8, &token[..token.len() - 1]),
            _ => (10, token),
        }
    };
    let n = digits
        .chars()
        .map_while(|c| c.to_digit(base))
        .fold(0i64, |n, d| {
            n.wrapping_mul(base as i64).wrapping_add(d as i64)
        });
    if neg { n.wrapping_neg() } else { n }
}

#[path = "expression.rs"]
mod expression;
pub(crate) fn calculate(input: &str, lookup: impl Fn(&str) -> Result<Value>) -> Result<Value> {
    expression::evaluate(input, None, &lookup)
}

pub(super) fn literal(rest: &mut &str) -> Result<Value> {
    Ok(match rest.as_bytes().first().copied() {
        Some(c @ (b'"' | b'\'')) => {
            let mut text = String::new();
            let mut chars = rest[1..].chars();
            loop {
                let ch = chars
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("unclosed string"))?;
                if ch == char::from(c) {
                    break;
                }
                text.push(if ch == '\\' {
                    match chars.next() {
                        Some('n') => '\n',
                        Some('r') => '\r',
                        Some('t') => '\t',
                        Some('\\') => '\\',
                        Some('"') => '"',
                        Some('\'') => '\'',
                        _ => bail!("invalid escape"),
                    }
                } else {
                    ch
                });
            }
            *rest = chars.as_str();
            Value::Str(text.into())
        }
        Some(b'0'..=b'9') => {
            let n = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '.')
                .unwrap_or(rest.len());
            let word = &rest[..n];
            *rest = &rest[n..];
            if let Ok(v) = word.parse::<i64>() {
                Value::Int(v)
            } else if let Some(v) = word.strip_prefix("0x") {
                Value::Int(i64::from_str_radix(v, 16)?)
            } else {
                let v = word.parse::<f64>()?;
                ensure!(v.is_finite(), "invalid real");
                Value::Real(v)
            }
        }
        _ => bail!("expected literal"),
    })
}

// Chapter parsers repeatedly seek and slice the same large UTF-16 document.
// Retain just the last large immutable string. For a surrogate pair both
// units point to the same scalar, so a split position can be rejected.
#[derive(Default)]
pub(crate) struct TextIndex {
    text: Option<Text>,
    offsets: Vec<u32>,
    pub units: Vec<u16>,
}
impl TextIndex {
    pub fn use_text(&mut self, text: &Text) {
        if self
            .text
            .as_ref()
            .is_some_and(|t| std::sync::Arc::ptr_eq(t, text))
        {
            return;
        }
        self.text = Some(text.clone());
        self.units.clear();
        self.offsets.clear();
        for (i, ch) in text.char_indices() {
            self.units.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
            self.offsets.resize(self.units.len(), i as u32);
        }
        self.offsets.push(text.len() as u32);
    }
    pub fn index(&self, byte: usize) -> usize {
        self.offsets
            .partition_point(|&offset| (offset as usize) < byte)
    }
    pub fn seek(&self, unit: usize) -> Result<(Value, usize)> {
        let i = unit.min(self.units.len());
        ensure!(
            i == 0 || self.offsets[i] != self.offsets[i - 1],
            "string index splits surrogate pair"
        );
        Ok((Value::Int(i as i64), self.offsets[i] as usize))
    }
}
