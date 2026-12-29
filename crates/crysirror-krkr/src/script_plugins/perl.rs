// SPDX-License-Identifier: MPL-2.0
//! Scalar PerlScript expressions for the WSH dispatch object. This grammar
//! has no module loader, process functions or filesystem access.
use super::{Result, Rt, TjsError, V};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

const LIMIT: usize = 1024 * 1024;
type Vars = BTreeMap<String, V>;
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"\A(?:\s+|#[^\n]*|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'|"#,
        r"\$?[A-Za-z_][A-Za-z_0-9]*|[0-9]+(?:\.[0-9]+)?|",
        r"->|\+\+|--|[.+*/%-]=|[();{},.+*/%=-])",
    ))
    .unwrap()
});

fn error(message: &str) -> TjsError {
    TjsError::runtime(format!("PerlScript: {message}"))
}

fn scalar(value: V) -> Result<V> {
    match &value {
        V::Void | V::Null => Ok(V::Void),
        V::Real(_) | V::Integer(_) => Ok(value),
        V::String(s) if s.len() <= LIMIT => Ok(value),
        _ => Err(error("expected a scalar within the string limit")),
    }
}

struct Script<'a> {
    rt: &'a mut Rt,
    tokens: &'a [&'a str],
    locals: Vars,
    remaining: usize,
}

impl<'a> Script<'a> {
    fn peek(&self) -> &'a str {
        self.tokens.first().copied().unwrap_or("")
    }
    fn next(&mut self) -> Result<&'a str> {
        let (first, rest) = self
            .tokens
            .split_first()
            .ok_or_else(|| error("incomplete expression"))?;
        self.tokens = rest;
        Ok(first)
    }
    fn take(&mut self, token: &str) -> bool {
        if self.peek() != token {
            return false;
        }
        self.tokens = &self.tokens[1..];
        true
    }
    fn expect(&mut self, token: &str) -> Result<()> {
        if self.take(token) {
            Ok(())
        } else {
            Err(error("unexpected token"))
        }
    }
    fn string(&mut self, token: &str) -> Result<V> {
        let double = token.starts_with('"');
        let mut chars = token[1..token.len() - 1].chars().peekable();
        let mut out = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    let escaped = chars.next().ok_or_else(|| error("trailing escape"))?;
                    if !double && !matches!(escaped, '\\' | '\'') {
                        out.push('\\');
                    }
                    out.push(match (double, escaped) {
                        (true, 'n') => '\n',
                        (true, 'r') => '\r',
                        (true, 't') => '\t',
                        _ => escaped,
                    });
                }
                '$' if double => {
                    let mut key = String::from("$");
                    while chars
                        .peek()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
                    {
                        key.push(chars.next().unwrap());
                    }
                    if key.len() == 1 {
                        return Err(error("expected scalar name"));
                    }
                    out.push_str(&self.get(&key)?.to_tjs_string()?);
                }
                _ => out.push(c),
            }
            if out.len() > LIMIT {
                return Err(error("string limit"));
            }
        }
        Ok(V::String(out))
    }
    fn charge(&mut self, value: V) -> Result<V> {
        if let V::String(s) = &value {
            self.remaining = self
                .remaining
                .checked_sub(s.len())
                .ok_or_else(|| error("string work limit"))?;
        }
        Ok(value)
    }
    fn get(&mut self, name: &str) -> Result<V> {
        let value = if name.starts_with('$') {
            self.locals
                .get(name)
                .or_else(|| self.rt.host().scripts.perl.get(name))
                .cloned()
                .unwrap_or(V::Void)
        } else {
            scalar(
                self.rt
                    .resolve_object_member(self.rt.global_handle(), name)?,
            )?
        };
        self.charge(value)
    }
    fn set(&mut self, name: &str, v: V) -> Result<()> {
        if !name.starts_with('$') {
            return self.rt.put_object_member(self.rt.global_handle(), name, v);
        }
        let map = if self.locals.contains_key(name) {
            &mut self.locals
        } else {
            &mut self.rt.host_mut().scripts.perl
        };
        if name.len() > 256 {
            return Err(error("variable name limit"));
        }
        if map.len() >= 1024 && !map.contains_key(name) {
            return Err(error("variable limit"));
        }
        if let V::String(s) = &v {
            let used: usize = map
                .iter()
                .filter(|(k, _)| *k != name)
                .map(|(_, v)| if let V::String(s) = v { s.len() } else { 0 })
                .sum();
            if used + s.len() > LIMIT {
                return Err(error("variable storage limit"));
            }
        }
        map.insert(name.to_owned(), v);
        Ok(())
    }
    fn member(&mut self) -> Result<&'a str> {
        let token = self.next()?;
        if token != "$kirikiri" {
            return Ok(token);
        }
        self.expect("->")?;
        let braced = self.take("{");
        let name = self.next()?;
        let name = if braced {
            self.expect("}")?;
            name.trim_matches(['\'', '"'])
        } else {
            name
        };
        if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            return Err(error("invalid member"));
        }
        Ok(name)
    }
    fn expr(&mut self, prec: u8, depth: u8) -> Result<V> {
        if depth > 48 {
            return Err(error("expression depth"));
        }
        let mut lhs = match self.peek() {
            "(" => {
                self.next()?;
                let v = self.expr(0, depth + 1)?;
                self.expect(")")?;
                v
            }
            "-" => {
                self.next()?;
                self.expr(3, depth + 1)?.negate()?
            }
            "undef" => {
                self.next()?;
                V::Void
            }
            s if s.starts_with(['\'', '"']) => {
                self.next()?;
                self.string(s)?
            }
            s if s.starts_with(|c: char| c.is_ascii_digit()) => {
                self.next()?;
                V::String(s.into()).to_number_variant()?
            }
            s if s.starts_with('$') => {
                let key = self.member()?;
                if !key.starts_with('$') && self.take("(") {
                    let mut args = Vec::new();
                    if !self.take(")") {
                        loop {
                            if args.len() >= 128 {
                                return Err(error("argument limit"));
                            }
                            args.push(self.expr(0, depth + 1)?);
                            if self.take(")") {
                                break;
                            }
                            self.expect(",")?;
                        }
                    }
                    let value = self
                        .rt
                        .call_object_method(self.rt.global_handle(), key, args)?;
                    self.charge(scalar(value)?)?
                } else {
                    self.get(key)?
                }
            }
            _ => return Err(error("unsupported expression")),
        };
        loop {
            let op = self.peek();
            let p = match op {
                "+" | "-" | "." => 1,
                "*" | "/" | "%" => 2,
                _ => return Ok(lhs),
            };
            if p <= prec {
                return Ok(lhs);
            }
            self.next()?;
            let rhs = self.expr(p, depth + 1)?;
            lhs = self.apply(lhs, op, rhs)?;
        }
    }
    fn apply(&mut self, a: V, op: &str, b: V) -> Result<V> {
        if op == "." {
            let mut out = a.to_tjs_string()?;
            out.push_str(&b.to_tjs_string()?);
            return self.charge(scalar(V::String(out))?);
        }
        let a = a.to_number_variant()?;
        let b = b.to_number_variant()?;
        match op {
            "+" => a.add(&b),
            "-" => a.sub(&b),
            "*" => a.mul(&b),
            "/" | "%" if b.to_real()? == 0.0 => Err(error("division by zero")),
            "/" => a.div(&b),
            "%" => a.modulo(&b),
            _ => Err(error("unknown operator")),
        }
    }
    fn statement(&mut self) -> Result<V> {
        let local = self.take("my");
        let declared = local || self.take("our");
        if self.peek().starts_with('$') {
            let save = self.tokens;
            let key = self.member()?;
            if declared && !key.starts_with('$') {
                return Err(error("expected variable"));
            }
            if local {
                if self.locals.len() >= 1024 {
                    return Err(error("variable limit"));
                }
                self.locals.insert(key.to_owned(), V::Void);
            }
            let op = self.peek();
            if matches!(
                op,
                "=" | "+=" | "-=" | "*=" | "/=" | "%=" | ".=" | "++" | "--"
            ) {
                self.next()?;
                let post = matches!(op, "++" | "--");
                let old = if op == "=" { V::Void } else { self.get(key)? };
                let rhs = if post {
                    V::Integer(1)
                } else {
                    self.expr(0, 0)?
                };
                let value = if op == "=" {
                    rhs
                } else {
                    self.apply(old.clone(), &op[..1], rhs)?
                };
                self.set(key, value.clone())?;
                return Ok(if post { old } else { value });
            }
            if declared {
                return self.get(key);
            }
            self.tokens = save;
        } else if declared {
            return Err(error("expected variable"));
        }
        self.expr(0, 0)
    }
}

pub(crate) fn run(rt: &mut Rt, source: &str) -> Result<V> {
    if source.len() > LIMIT {
        return Err(error("source limit"));
    }
    let mut input = source;
    let mut tokens = Vec::new();
    while !input.is_empty() {
        let m = TOKEN
            .find(input)
            .ok_or_else(|| error("unsupported token"))?;
        let t = m.as_str();
        input = &input[m.end()..];
        if t.starts_with('#') || t.trim().is_empty() {
            continue;
        }
        if tokens.len() >= 32768 {
            return Err(error("token limit"));
        }
        tokens.push(t);
    }
    if rt.host().scripts.perl_running {
        return Err(error("recursive execution"));
    }
    rt.host_mut().scripts.perl_running = true;
    let suspend = std::mem::replace(&mut rt.host_mut().can_suspend, false);
    let result = (|| {
        let mut script = Script {
            rt,
            tokens: &tokens,
            locals: Vars::new(),
            remaining: 8 * LIMIT,
        };
        let mut result = V::Void;
        while !script.tokens.is_empty() {
            if script.take(";") {
                continue;
            }
            result = script.statement()?;
            if !script.tokens.is_empty() {
                script.expect(";")?
            }
        }
        Ok(result)
    })();
    rt.host_mut().can_suspend = suspend;
    rt.host_mut().scripts.perl_running = false;
    result
}
