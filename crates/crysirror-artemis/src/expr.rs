//! The `$` attribute-value language of the native tag dispatcher.
//!
//! The engine does not evaluate expressions inside tag handlers. Before a
//! handler runs, the dispatcher (RVA 0x155520..0x1555ed) counts the leading
//! `$` bytes of every attribute value and, when at least one is present,
//! strips them and hands the remainder to the variable manager's expression
//! reader (RVA 0x1e47e0 through the accessor RVA 0x13eaa0). The result is
//! written back into the attribute value, once per leading `$`: `$$name`
//! evaluates the text produced by the first evaluation again. This is why the
//! `if`/`elseif` handler (RVA 0x17d3f0) only `atoi`s its `estimate` value —
//! the substitution has already turned `$t.load != 0` into `1` or `0`.
//!
//! The retail corpus exercises four operators over operands:
//! - comparisons: `!=` (`system/first.iet:40`), `==` (`system/ui.asb:82,98,388,422,454`
//!   and `.ast` `cond=`), and `>=` (`.ast` `cond=`, e.g. `f.由乃フラグ>=6`);
//! - left-associative `+` at higher precedence than comparisons, used for both
//!   string concatenation (`$t.path+'02'`, `$':bgm/'+t.bgm`, `$t.sc_y+','+t.sc_m`)
//!   and numeric addition (`$0+1` from `exp="f.由乃フラグ=f.由乃フラグ+1"`).
//!
//! The tokenizer behind 0x1e47e0 also reads other operator tokens, but their
//! identities and precedence are not established, so they fail visibly by
//! token instead of being guessed.
//!
//! `estimate` is consumed with C `atoi` semantics: the leading integer of the
//! substituted text decides the branch, zero is false. A bare name evaluates
//! to the variable's stored text, which is what `[load file="$t.load"]` (the
//! same line of `first.iet`) needs from the same mechanism.

use anyhow::{bail, ensure, Result};
use std::collections::BTreeMap;

/// Evaluates one attribute value the way the dispatcher does.
///
/// `value` is the raw attribute text. Without a leading `$` the native
/// dispatcher leaves the value untouched, so this returns it unchanged.
pub fn substitute(value: &str, variables: &BTreeMap<String, Vec<u8>>) -> Result<String> {
    let dollars = value.bytes().take_while(|byte| *byte == b'$').count();
    if dollars == 0 {
        return Ok(value.to_string());
    }
    let mut current = eval(&value[dollars..], variables)?;
    // The dispatcher loops once per leading `$`: `$$name` re-evaluates the
    // text the first lookup produced.
    for _ in 1..dollars {
        current = eval(&current, variables)?;
    }
    Ok(current)
}

/// Evaluates one expression body (the text after its leading `$` bytes).
///
/// Grammar established by the retail corpus:
/// `additive [ ('!=' | '==' | '>=') additive ]`
/// where `additive := operand ('+' operand)*`.
/// * A bare operand is the variable's stored text (`0` when unset, the
///   established native default) or the number/string literal itself.
/// * `a + b` adds numerically when neither side is a quoted string and both
///   parse as finite numbers, and concatenates textually otherwise.
/// * `!=`, `==`, `>=` compare numerically when both sides parse as finite
///   numbers and textually/lexicographically otherwise, answering `1` or `0`.
pub fn eval(text: &str, variables: &BTreeMap<String, Vec<u8>>) -> Result<String> {
    let mut parser = Parser {
        text: text.as_bytes(),
        at: 0,
        variables,
    };
    let left = parser.additive()?;
    parser.skip_space();
    if parser.at == parser.text.len() {
        return Ok(left.text);
    }
    let operator = parser.operator()?;
    if !matches!(operator.as_str(), "!=" | "==" | ">=") {
        bail!(
            "expression operator `{operator}` is Open: only `!=`, `==`, `>=`, and `+` \
             are established by the retail corpus; the dispatcher tokenizer \
             (RVA 0x1e47e0) reads more operators but their set and precedence are not \
             established (estimate expression)"
        );
    }
    let right = parser.additive()?;
    parser.skip_space();
    ensure!(
        parser.at == parser.text.len(),
        "expression has trailing tokens after `{}` {operator} `{}`: `{}` \
         (the established language is at most one comparison over `+` expressions, \
         estimate expression)",
        left.text,
        right.text,
        String::from_utf8_lossy(&parser.text[parser.at..])
    );
    Ok(if compare(&operator, &left.text, &right.text) {
        "1".to_string()
    } else {
        "0".to_string()
    })
}

/// C `atoi`: optional whitespace and sign, then digits; zero when none.
pub fn atoi(text: &str) -> i64 {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() && matches!(bytes[at], b' ' | b'\t' | b'\r' | b'\n') {
        at += 1;
    }
    let mut negative = false;
    if at < bytes.len() && (bytes[at] == b'+' || bytes[at] == b'-') {
        negative = bytes[at] == b'-';
        at += 1;
    }
    let mut value: i64 = 0;
    while at < bytes.len() && bytes[at].is_ascii_digit() {
        value = value
            .saturating_mul(10)
            .saturating_add((bytes[at] - b'0') as i64);
        at += 1;
    }
    if negative {
        -value
    } else {
        value
    }
}

struct Value {
    text: String,
    quoted: bool,
}

fn add_values(left: Value, right: Value) -> Value {
    if !left.quoted && !right.quoted {
        if let (Some(l), Some(r)) = (number(&left.text), number(&right.text)) {
            let sum = l + r;
            if sum.is_finite() {
                return Value {
                    text: format_number(sum),
                    quoted: false,
                };
            }
        }
    }
    Value {
        text: format!("{}{}", left.text, right.text),
        quoted: true,
    }
}

fn format_number(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    if value.fract() == 0.0 && value >= i64::MIN as f64 && value < (1u64 << 63) as f64 {
        return (value as i64).to_string();
    }
    value.to_string()
}

fn compare(operator: &str, left: &str, right: &str) -> bool {
    match operator {
        "==" => match (number(left), number(right)) {
            (Some(left), Some(right)) => left == right,
            _ => left == right,
        },
        "!=" => match (number(left), number(right)) {
            (Some(left), Some(right)) => left != right,
            _ => left != right,
        },
        ">=" => match (number(left), number(right)) {
            (Some(left), Some(right)) => left >= right,
            _ => left >= right,
        },
        _ => unreachable!("comparison operator checked before dispatch"),
    }
}

fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

struct Parser<'a> {
    text: &'a [u8],
    at: usize,
    variables: &'a BTreeMap<String, Vec<u8>>,
}

impl Parser<'_> {
    fn skip_space(&mut self) {
        while self.at < self.text.len() && matches!(self.text[self.at], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.at += 1;
        }
    }

    fn additive(&mut self) -> Result<Value> {
        let mut value = self.operand()?;
        loop {
            self.skip_space();
            if self.at >= self.text.len() {
                break;
            }
            if self.operator_len() == 1 && self.text[self.at] == b'+' {
                self.at += 1;
                let right = self.operand()?;
                value = add_values(value, right);
            } else {
                break;
            }
        }
        Ok(value)
    }

    fn operand(&mut self) -> Result<Value> {
        self.skip_space();
        let Some(&first) = self.text.get(self.at) else {
            bail!("expression ends where an operand is required");
        };
        if first == b'\'' || first == b'"' {
            return Ok(Value {
                text: self.string(first)?,
                quoted: true,
            });
        }
        if first.is_ascii_digit() || matches!(first, b'+' | b'-') {
            if let Some(number) = self.number() {
                return Ok(Value {
                    text: number,
                    quoted: false,
                });
            }
        }
        if first == b'$' || first.is_ascii_alphabetic() || first == b'_' {
            return Ok(Value {
                text: self.identifier()?,
                quoted: false,
            });
        }
        bail!(
            "expression token `{}` is Open: the established operands are numbers, quoted \
             strings and variable names (estimate expression)",
            String::from_utf8_lossy(&self.text[self.at..])
        )
    }

    fn string(&mut self, quote: u8) -> Result<String> {
        let start = self.at;
        self.at += 1;
        let mut value = Vec::new();
        while self.at < self.text.len() {
            let byte = self.text[self.at];
            if byte == quote {
                self.at += 1;
                return Ok(String::from_utf8_lossy(&value).into_owned());
            }
            if byte == b'\\' && self.at + 1 < self.text.len() {
                // `.iet` keeps escapes byte-for-byte; the quoted literal keeps
                // the escaped byte itself.
                value.push(self.text[self.at + 1]);
                self.at += 2;
                continue;
            }
            value.push(byte);
            self.at += 1;
        }
        bail!(
            "expression string starting at byte {start} is not closed by its quote"
        )
    }

    fn number(&mut self) -> Option<String> {
        let start = self.at;
        if matches!(self.text[self.at], b'+' | b'-') {
            self.at += 1;
        }
        let digits_start = self.at;
        while self.at < self.text.len() && self.text[self.at].is_ascii_digit() {
            self.at += 1;
        }
        if self.at < self.text.len() && self.text[self.at] == b'.' {
            self.at += 1;
            while self.at < self.text.len() && self.text[self.at].is_ascii_digit() {
                self.at += 1;
            }
        }
        if self.at == digits_start
            || (self.at == digits_start + 1 && self.text[digits_start] == b'.')
        {
            self.at = start;
            return None;
        }
        let literal = String::from_utf8_lossy(&self.text[start..self.at]).into_owned();
        Some(literal)
    }

    fn identifier(&mut self) -> Result<String> {
        let mut at = self.at;
        if self.text[at] == b'$' {
            at += 1;
        }
        let start = at;
        while at < self.text.len()
            && (self.text[at].is_ascii_alphanumeric() || matches!(self.text[at], b'_' | b'.'))
        {
            at += 1;
        }
        ensure!(
            at > start,
            "`$` is not followed by a variable name at byte {}",
            self.at
        );
        let name = std::str::from_utf8(&self.text[start..at])
            .expect("variable names are ASCII")
            .to_string();
        self.at = at;
        let value = self.variables.get(&name).cloned().unwrap_or_else(|| b"0".to_vec());
        String::from_utf8(value).with_context_variable(&name)
    }

    fn operator_len(&self) -> usize {
        let rest = &self.text[self.at..];
        if rest.len() >= 2
            && matches!(&rest[..2], b"!=" | b"==" | b">=" | b"<=" | b"&&" | b"||")
        {
            return 2;
        }
        if let Some(&byte) = rest.first()
            && matches!(
                byte,
                b'!' | b'=' | b'<' | b'>' | b'&' | b'|' | b'+' | b'-' | b'*' | b'/' | b'%' | b'(' | b')'
            )
        {
            return 1;
        }
        0
    }

    fn operator(&mut self) -> Result<String> {
        let len = self.operator_len();
        ensure!(
            len > 0,
            "expression has text where an operator is required: `{}`",
            String::from_utf8_lossy(&self.text[self.at..])
        );
        let start = self.at;
        self.at += len;
        Ok(String::from_utf8_lossy(&self.text[start..self.at]).into_owned())
    }
}

trait VariableResult {
    fn with_context_variable(self, name: &str) -> Result<String>;
}

impl VariableResult for Result<String, std::string::FromUtf8Error> {
    fn with_context_variable(self, name: &str) -> Result<String> {
        self.map_err(|_| {
            anyhow::anyhow!(
                "variable `{name}` does not hold UTF-8 text; the expression surface is \
                 text-only"
            )
        })
    }
}
