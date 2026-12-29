// SPDX-License-Identifier: MPL-2.0
//! Harmonia Win64 0x1A9700 reads an expression, not an immediate word.
//! Both string encodings feed the same numeric grammar (0x19DDD0, 0x19FF00).
use super::*;

pub(super) fn read(
    data: &mut &[u8],
    strings: &strings::Strings,
    lookup: &mut dyn FnMut(u16) -> Result<i32>,
) -> Result<i32> {
    let text = string(data)?;
    evaluate(&text, strings, lookup)
}

pub(super) fn evaluate(
    text: &str,
    strings: &strings::Strings,
    lookup: &mut dyn FnMut(u16) -> Result<i32>,
) -> Result<i32> {
    if text.is_empty() {
        return Ok(0);
    }
    let mut parser = Parser {
        rest: text,
        strings,
        lookup,
    };
    let value = parser.expr(1, 0)?;
    ensure!(
        parser.rest.trim().is_empty(),
        "trailing LUCA expression tokens"
    );
    Ok(value)
}

struct Parser<'a> {
    rest: &'a str,
    strings: &'a strings::Strings,
    lookup: &'a mut dyn FnMut(u16) -> Result<i32>,
}

// 0x190F0, 0x4526D0. Comparisons share a tier, as do both logical operators.
// Check two-byte tokens first. Evaluation reads both operands.
const OPS: &[(&str, u8)] = &[
    ("<<", 4),
    (">>", 4),
    ("==", 3),
    ("!=", 3),
    (">=", 3),
    ("<=", 3),
    ("&&", 1),
    ("||", 1),
    ("*", 6),
    ("/", 6),
    ("%", 6),
    ("+", 5),
    ("-", 5),
    (">", 3),
    ("<", 3),
    ("&", 2),
    ("|", 2),
    ("^", 2),
];

impl Parser<'_> {
    fn eat(&mut self, prefix: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(tail) = self.rest.strip_prefix(prefix) {
            self.rest = tail;
            true
        } else {
            false
        }
    }

    fn digits(&mut self, radix: u32) -> Result<u32> {
        let len = self
            .rest
            .bytes()
            .take_while(|&b| (b as char).is_digit(radix))
            .count();
        let (s, tail) = self.rest.split_at(len);
        let n = u32::from_str_radix(s, radix).context("invalid LUCA integer")?;
        self.rest = tail;
        Ok(n)
    }

    fn string_operand(&mut self) -> Result<i32> {
        let id = u16::try_from(self.digits(10)?)?;
        let left = self.strings.get(id)?;
        if self.eat(".size") {
            return Ok(i32::try_from(left.encode_utf16().count())?);
        }
        let equal = self.eat("==");
        ensure!(equal || self.eat("!="), "invalid LUCA string operator");
        let right = if self.eat("$") {
            self.strings.get(u16::try_from(self.digits(10)?)?)?
        } else {
            ensure!(self.eat("\""), "expected LUCA string literal");
            let (text, tail) = self
                .rest
                .split_once('"')
                .context("unterminated LUCA expression string")?;
            self.rest = tail;
            text
        };
        Ok(i32::from(left.eq_ignore_ascii_case(right) == equal))
    }

    fn expr(&mut self, min: u8, depth: u8) -> Result<i32> {
        ensure!(depth < 32, "LUCA expression nesting limit");
        let mut negate = false;
        let mut invert = false;
        loop {
            if self.eat("!") {
                invert = true;
            } else if self.eat("-") {
                negate = true;
            } else if !self.eat("+") {
                break;
            }
        }
        let mut left = if self.eat("(") {
            let x = self.expr(1, depth + 1)?;
            ensure!(self.eat(")"), "missing LUCA closing parenthesis");
            x
        } else if self.eat("$") {
            self.string_operand()?
        } else if self.eat("#") {
            let base = i32::try_from(self.digits(10)?)?;
            let offset = if self.eat("[") {
                let n = self.expr(1, depth + 1)?;
                ensure!(self.eat("]"), "missing LUCA closing bracket");
                n
            } else {
                0
            };
            (self.lookup)(super::variable_id(i64::from(base) + i64::from(offset))?)?
        } else {
            let radix = if self.eat("0x") || self.eat("0X") {
                16
            } else if self.eat("0b") || self.eat("0B") {
                2
            } else {
                10
            };
            self.digits(radix)? as i32
        };
        if negate {
            left = left.wrapping_neg();
        }
        if invert {
            left = i32::from(left == 0);
        }

        loop {
            self.rest = self.rest.trim_start();
            let Some(&(op, priority)) = OPS.iter().find(|(op, _)| self.rest.starts_with(op)) else {
                break;
            };
            if priority < min {
                break;
            }
            self.rest = &self.rest[op.len()..];
            let right = self.expr(priority + 1, depth + 1)?;
            left = match op {
                "+" => left.wrapping_add(right),
                "-" => left.wrapping_sub(right),
                "*" => left.wrapping_mul(right),
                "/" => left
                    .checked_div(right)
                    .context("invalid LUCA expression division")?,
                "%" => left
                    .checked_rem(right)
                    .context("invalid LUCA expression remainder")?,
                // The two cases share a left shift at 0xBE640 in this build.
                "<<" | ">>" => left.wrapping_shl(right as u32),
                "==" => i32::from(left == right),
                "!=" => i32::from(left != right),
                ">" => i32::from(left > right),
                ">=" => i32::from(left >= right),
                "<" => i32::from(left < right),
                "<=" => i32::from(left <= right),
                "&" => left & right,
                "|" => left | right,
                "^" => left ^ right,
                "&&" => i32::from(left != 0 && right != 0),
                "||" => i32::from(left != 0 || right != 0),
                _ => unreachable!(),
            };
        }
        Ok(left)
    }
}
