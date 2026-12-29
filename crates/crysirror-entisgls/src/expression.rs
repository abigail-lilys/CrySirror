// SPDX-License-Identifier: MPL-2.0
//! The expression boundary of ECSString::Execute. Global names shadow
//! shared data. Calculate uses the same precedence with a read-only resolver.
use super::{Value, literal};
use crate::image::{Text, Variables};
use anyhow::{Context, Result, bail, ensure};

impl Variables {
    pub fn execute_expression(&mut self, input: &str) -> Result<Value> {
        // A failed expression must also roll back implicit hash insertions,
        // increment operators and mutations from container methods.
        let mut staged = self.staged_arena();
        let value = evaluate(input, Some(&mut staged), &|_| bail!("unknown variable"))?;
        self.commit_arena(staged);
        Ok(value)
    }
}

pub(super) fn evaluate(
    input: &str,
    vars: Option<&mut Variables>,
    lookup: &dyn Fn(&str) -> Result<Value>,
) -> Result<Value> {
    ensure!(input.len() <= 4096, "expression length");
    let mut parser = Parser {
        rest: input,
        vars,
        lookup,
    };
    let value = parser.expr(0, 0, true)?;
    ensure!(
        parser.rest.trim().is_empty(),
        "unexpected expression suffix"
    );
    parser.get(value)
}

struct Parser<'a> {
    rest: &'a str,
    vars: Option<&'a mut Variables>,
    lookup: &'a dyn Fn(&str) -> Result<Value>,
}
impl Parser<'_> {
    fn eat(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(after) = self.rest.strip_prefix(token) {
            self.rest = after;
            true
        } else {
            false
        }
    }
    fn name(&mut self) -> Result<Text> {
        self.rest = self.rest.trim_start();
        let n = self
            .rest
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(self.rest.len());
        ensure!(n > 0, "expected name");
        let name = self.rest[..n].into();
        self.rest = &self.rest[n..];
        Ok(name)
    }
    fn get(&self, mut v: Value) -> Result<Value> {
        for _ in 0..32 {
            let Value::Slot(i) = v else {
                return Ok(v.operand());
            };
            v = self
                .vars
                .as_ref()
                .and_then(|vars| vars.slots.get(i))
                .context("bad expression variable")?
                .clone();
        }
        bail!("cyclic expression reference")
    }
    fn put(&mut self, left: Value, rhs: Value) -> Result<Value> {
        let Value::Slot(i) = left else {
            bail!("expected writable expression")
        };
        let dest = self
            .vars
            .as_mut()
            .and_then(|vars| vars.slots.get_mut(i))
            .context("missing destination")?;
        *dest = dest.assign(rhs)?;
        Ok(dest.clone().operand())
    }
    fn access(&mut self, v: Value, key: Value) -> Result<Value> {
        match self.get(v)? {
            Value::Table(id) => Ok(Value::Slot(
                self.vars
                    .as_mut()
                    .context("table outside Execute")?
                    .lookup(id, key)?,
            )),
            Value::Str(s) => Value::string_call(&s, "Char", &[key]),
            _ => bail!("expression indexing on scalar"),
        }
    }
    fn method(&mut self, v: Value, name: &str, args: &[Value]) -> Result<Value> {
        match self.get(v)? {
            Value::Str(s) => Value::string_call(&s, name, args),
            Value::Int(i) => Value::integer_call(i, name, args),
            Value::Table(id) => {
                let vars = self.vars.as_mut().context("method outside Execute")?;
                match (name, args) {
                    ("GetLength", []) => Ok(Value::Int(vars.length(id)? as i64)),
                    ("IsEmpty", [k]) => Ok(Value::boolean(vars.missing(id, k)?)),
                    ("Remove", [Value::Str(k)]) => {
                        vars.remove_hash(id, k)?;
                        Ok(Value::Int(0))
                    }
                    _ => vars.array_call(id, name, args),
                }
            }
            _ => bail!("unsupported expression method {name}"),
        }
    }
    fn expr(&mut self, depth: u8, min: u8, run: bool) -> Result<Value> {
        ensure!(depth < 32, "expression nesting");
        let dynamic = self.vars.is_some();
        let mut left = if self.eat("(") {
            let v = self.expr(depth + 1, 0, run)?;
            ensure!(self.eat(")"), "expected closing parenthesis");
            v
        } else if let Some(op) = ["++", "--", "-", "+", "!", "~"]
            .into_iter()
            .find(|s| self.eat(s))
        {
            let v = self.expr(depth + 1, 13, run)?;
            if !run {
                Value::Null
            } else {
                let old = self.get(v.clone())?;
                match op {
                    "++" | "--" => self.put(v, old.binary(u8::from(op == "--"), Value::Int(1))?)?,
                    "-" => old.unary(1)?,
                    "!" => old.unary(3)?,
                    "~" => old.unary(2)?,
                    _ => old,
                }
            }
        } else if matches!(
            self.rest.as_bytes().first(),
            Some(b'0'..=b'9' | b'"' | b'\'')
        ) {
            literal(&mut self.rest)?
        } else {
            let key = self.name()?;
            if !run {
                Value::Null
            } else if let Some(vars) = &self.vars {
                match key.as_ref() {
                    "true" => Value::boolean(true),
                    "false" => Value::boolean(false),
                    "null" => Value::Null,
                    _ => Value::Slot(
                        *vars
                            .tables
                            .iter()
                            .take(2)
                            .find_map(|t| t.by_name.get(&key))
                            .with_context(|| format!("unknown variable {key}"))?,
                    ),
                }
            } else {
                (self.lookup)(&key)?
            }
        };
        loop {
            if dynamic && self.eat("[") {
                let k = self.expr(depth + 1, 0, run)?;
                ensure!(self.eat("]"), "expected closing bracket");
                if run {
                    left = self.access(left, self.get(k)?)?;
                }
                continue;
            }
            if dynamic && self.eat(".") {
                let name = self.name()?;
                if self.eat("(") {
                    let mut args = vec![];
                    if !self.eat(")") {
                        loop {
                            ensure!(args.len() < 256, "argument limit");
                            let v = self.expr(depth + 1, 0, run)?;
                            if run {
                                args.push(self.get(v)?);
                            }
                            if self.eat(")") {
                                break;
                            }
                            ensure!(self.eat(","), "expected comma")
                        }
                    }
                    if run {
                        left = self.method(left, &name, &args)?;
                    }
                } else if run {
                    left = self.access(left, Value::Str(name))?;
                }
                continue;
            }
            if dynamic && let Some(op) = ["++", "--"].into_iter().find(|s| self.eat(s)) {
                if run {
                    let old = self.get(left.clone())?;
                    self.put(
                        left,
                        old.clone().binary(u8::from(op == "--"), Value::Int(1))?,
                    )?;
                    left = old;
                }
                continue;
            }
            if dynamic && min <= 2 && self.eat("?") {
                let yes = run && self.get(left)?.truth()?;
                let a = self.expr(depth + 1, 0, yes)?;
                ensure!(self.eat(":"), "missing conditional alternative");
                let b = self.expr(depth + 1, 1, run && !yes)?;
                left = if yes { a } else { b };
                continue;
            }
            self.rest = self.rest.trim_start();
            let Some((op, prec, code)) = [
                (">>=", 1, 10),
                ("<<=", 1, 11),
                ("+=", 1, 0),
                ("-=", 1, 1),
                ("*=", 1, 2),
                ("/=", 1, 3),
                ("%=", 1, 4),
                ("&=", 1, 5),
                ("|=", 1, 6),
                ("^=", 1, 7),
                ("||", 3, 9),
                ("&&", 4, 8),
                ("|", 5, 6),
                ("^", 6, 7),
                ("&", 7, 5),
                ("==", 8, 21),
                ("!=", 8, 20),
                ("=", 1, 255),
                ("<<", 10, 11),
                (">>", 10, 10),
                ("<=", 9, 23),
                (">=", 9, 25),
                ("<", 9, 22),
                (">", 9, 24),
                ("+", 11, 0),
                ("-", 11, 1),
                ("*", 12, 2),
                ("/", 12, 3),
                ("%", 12, 4),
            ]
            .into_iter()
            .find(|(op, _, _)| self.rest.starts_with(op)) else {
                break;
            };
            if prec < min {
                break;
            }
            ensure!(dynamic || prec != 1, "assignment in Calculate");
            self.rest = &self.rest[op.len()..];
            let prev = if run {
                self.get(left.clone())?
            } else {
                Value::Null
            };
            let skip = run && ((code == 8 && !prev.truth()?) || (code == 9 && prev.truth()?));
            let rhs = self.expr(depth + 1, prec + u8::from(prec != 1), run && !skip)?;
            if !run {
                continue;
            }
            if skip {
                left = Value::boolean(code == 9);
                continue;
            }
            let rhs = self.get(rhs)?;
            let result = match code {
                255 => rhs,
                20 | 21
                    if matches!(prev, Value::Null | Value::Table(_))
                        || matches!(rhs, Value::Null | Value::Table(_)) =>
                {
                    prev.compare(code - 14, rhs)?
                }
                20..=25 => prev.compare(code - 20, rhs)?,
                _ => prev.binary(code, rhs)?,
            };
            left = if prec == 1 {
                self.put(left, result)?
            } else {
                result
            };
        }
        Ok(left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_array_members_short_circuit_and_rollback() -> Result<()> {
        let mut v = Variables::default();
        v.allocate()?;
        v.allocate()?;
        let Value::Table(hash) = v.new_hash()? else {
            unreachable!()
        };
        let Value::Table(nums) = v.new_array()? else {
            unreachable!()
        };
        v.add(0, Some("obj".into()), Value::Table(hash))?;
        v.add(hash, Some("list".into()), Value::Table(nums))?;
        v.add(1, Some("index".into()), Value::Int(0))?;
        v.execute_expression("obj.list.Push(6)")?;
        assert_eq!(
            v.execute_expression("obj.list[index++] <<= 1")?,
            Value::Int(12)
        );
        assert_eq!(
            v.execute_expression("index == 1 ? obj[\"list\"][0] : missing")?,
            Value::Int(12)
        );
        assert_eq!(
            v.execute_expression("true || (++index / 0)")?,
            Value::boolean(true)
        );
        assert!(v.execute_expression("obj.list[0] = (++index / 0)").is_err());
        assert_eq!(v.execute_expression("index")?, Value::Int(1));
        assert_eq!(v.execute_expression("obj.list.GetLength()")?, Value::Int(1));
        assert_eq!(v.execute_expression("obj.list[0]")?, Value::Int(12));
        Ok(())
    }
}
