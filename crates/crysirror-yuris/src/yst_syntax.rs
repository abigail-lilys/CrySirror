// SPDX-License-Identifier: MPL-2.0
//! Syntax shared by the standalone loose YST loader and runtime.
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

pub(super) type Args = BTreeMap<String, String>;

/// String literal state. YU-RIS literals are delimited by `"`, `'` or a
/// backtick and end at the same delimiter: compiled scripts keep the
/// authored delimiter (`'"'` in the ERIS font library).
#[derive(Clone, Copy, Default)]
pub(crate) struct Quote(Option<char>);
impl Quote {
    /// Advance over `c`; true when `c` opens or closes a literal.
    pub(crate) fn step(&mut self, c: char) -> bool {
        match self.0 {
            None if matches!(c, '"' | '\'' | '`') => {
                self.0 = Some(c);
                true
            }
            Some(q) if q == c => {
                self.0 = None;
                true
            }
            _ => false,
        }
    }
    pub(crate) fn inside(self) -> bool {
        self.0.is_some()
    }
}

/// The body of a literal with any of the three delimiters.
pub(crate) fn unquote(raw: &str) -> Option<&str> {
    let first = raw.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
    (raw.len() >= 2).then(|| raw[1..].strip_suffix(first)).flatten()
}

/// Read space-separated KEY=VALUE arguments without cutting quoted strings
/// or expressions which contain spaces or parentheses.
pub(super) fn args(source: &str) -> Result<Args> {
    let key_name = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'#';
    let key_len = |text: &str| {
        let name = text.bytes().take_while(key_name).count();
        name + usize::from(
            name > 0
                && text
                    .as_bytes()
                    .get(name)
                    .is_some_and(|c| matches!(c, b'+' | b'-')),
        )
    };
    let mut fields = Args::new();
    let mut source = source.trim();
    while !source.is_empty() {
        let equal = source.find('=').context("YST expected a named argument")?;
        let key = source[..equal].trim();
        ensure!(
            !key.is_empty() && key_len(key) == key.len(),
            "invalid YST argument key {key}"
        );
        let rest = source[equal + 1..].trim_start();
        let mut parens = 0i16;
        let mut quoted = Quote::default();
        let mut end = rest.len();
        for (idx, c) in rest.char_indices() {
            if quoted.step(c) {
            } else if !quoted.inside() {
                match c {
                    '(' => parens += 1,
                    ')' => parens -= 1,
                    c if c.is_whitespace() && parens == 0 => {
                        let following = rest[idx..].trim_start();
                        let k = key_len(following);
                        if k > 0 && following[k..].trim_start().starts_with('=') {
                            end = idx;
                            break;
                        }
                    }
                    _ => {}
                }
                ensure!(
                    (0..=32).contains(&parens),
                    "unbalanced YST argument expression"
                );
            }
        }
        ensure!(!quoted.inside() && parens == 0 && end > 0, "incomplete YST argument");
        ensure!(
            fields
                .insert(key.to_ascii_uppercase(), rest[..end].trim().into())
                .is_none(),
            "duplicate YST argument {key}"
        );
        source = rest[end..].trim_start();
    }
    Ok(fields)
}

pub(super) fn value(raw: &str) -> &str {
    unquote(raw).unwrap_or(raw)
}

pub(super) fn command(line: &str) -> Result<Option<(&str, &str, &str)>> {
    let Some(open) = line.find('[') else {
        return Ok(None);
    };
    let opcode = &line[..open];
    // The authored prose interpolation _[expr] may start the line.
    if opcode.is_empty()
        || opcode == "_"
        || !opcode.as_bytes()[0].is_ascii_alphabetic()
        || !opcode.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
    {
        return Ok(None);
    }
    let mut quoted = Quote::default();
    for (i, ch) in line[open + 1..].char_indices() {
        if quoted.step(ch) {
        } else if ch == ']' && !quoted.inside() {
            let end = open + 1 + i;
            return Ok(Some((
                opcode,
                &line[open + 1..end],
                line[end + 1..].trim_start(),
            )));
        }
    }
    bail!("unterminated YST command {opcode}")
}

/// YST permits parenthesized index expressions, semicolon-delimited
/// assignments and native commands after an assignment on the same line.
pub(super) fn assignment(source: &str) -> Result<(&str, &str)> {
    ensure!(source.starts_with(['@', '$']), "expected a YST assignment");
    let mut nesting = 0u8;
    let mut quoted = Quote::default();
    for (i, c) in source.char_indices() {
        if quoted.step(c) {
            continue;
        }
        match c {
            _ if quoted.inside() => {}
            '(' => {
                ensure!(nesting < 32, "YST assignment nesting budget");
                nesting += 1;
            }
            ')' => {
                nesting = nesting
                    .checked_sub(1)
                    .context("unbalanced YST assignment")?
            }
            ';' if nesting == 0 => {
                return Ok((source[..i].trim_end(), source[i + 1..].trim_start()));
            }
            c if c.is_whitespace() && nesting == 0 => {
                let rest = source[i..].trim_start();
                let opcode_len = rest
                    .bytes()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == b'_')
                    .count();
                if opcode_len > 0 && rest.as_bytes()[0].is_ascii_alphabetic() && rest[opcode_len..].starts_with('[') {
                    return Ok((source[..i].trim_end(), rest));
                }
            }
            _ => {}
        }
    }
    ensure!(!quoted.inside() && nesting == 0, "unbalanced YST assignment");
    Ok((source, ""))
}

/// A YU-RIS number: `@` variables hold 64-bit integers or doubles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Value {
    Int(i64),
    Flt(f64),
}
impl Value {
    pub fn f64(self) -> f64 {
        match self {
            Self::Int(i) => i as f64,
            Self::Flt(f) => f,
        }
    }
    pub fn is_float(self) -> bool {
        matches!(self, Self::Flt(_))
    }
    /// Integer view; doubles truncate toward zero and saturate.
    pub fn int(self) -> i64 {
        match self {
            Self::Int(i) => i,
            // x87 `fistp` stores the integer-indefinite value for NaN,
            // infinities and out-of-range values.
            Self::Flt(f) if !f.is_finite() || f.abs() >= 9.223_372_036_854_776e18 => i64::MIN,
            Self::Flt(f) => f as i64,
        }
    }
    pub fn from_pair(v: f64, float: bool) -> Self {
        if float { Self::Flt(v) } else { Self::Int(v as i64) }
    }
    /// Coerce to a declared type.
    pub fn as_type(self, float: bool) -> Self {
        if float { Self::Flt(self.f64()) } else { Self::Int(self.int()) }
    }
    pub fn binary(self, other: Self, op: &str) -> Result<Self> {
        let truth = |b: bool| Self::Int(i64::from(b));
        if let (Self::Int(a), Self::Int(b)) = (self, other) {
            return Ok(match op {
                "+" => Self::Int(a.wrapping_add(b)),
                "-" => Self::Int(a.wrapping_sub(b)),
                "*" => Self::Int(a.wrapping_mul(b)),
                // The release expression VM (`0x422d28`) yields 0 for a zero
                // divisor instead of faulting.
                "/" if b == 0 => Self::Int(0),
                "/" => Self::Int(a.wrapping_div(b)),
                "%" if b == 0 => Self::Int(0),
                "%" => Self::Int(a.wrapping_rem(b)),
                "&" => Self::Int(a & b),
                "|" => Self::Int(a | b),
                "^" => Self::Int(a ^ b),
                "||" => truth(a != 0 || b != 0),
                "&&" => truth(a != 0 && b != 0),
                "==" => truth(a == b),
                "!=" => truth(a != b),
                "<=" => truth(a <= b),
                ">=" => truth(a >= b),
                "<" => truth(a < b),
                ">" => truth(a > b),
                _ => bail!("unsupported YST arithmetic operation"),
            });
        }
        let (a, b) = (self.f64(), other.f64());
        let n = match op {
            "+" => a + b,
            "-" => a - b,
            "*" => a * b,
            "/" if b == 0. => 0.,
            "/" => a / b,
            "%" if b == 0. => 0.,
            "%" => a % b,
            "&" | "|" | "^" => return Self::Int(self.int()).binary(Self::Int(other.int()), op),
            "||" => return Ok(truth(a != 0. || b != 0.)),
            "&&" => return Ok(truth(a != 0. && b != 0.)),
            "==" => return Ok(truth(a == b)),
            "!=" => return Ok(truth(a != b)),
            "<=" => return Ok(truth(a <= b)),
            ">=" => return Ok(truth(a >= b)),
            "<" => return Ok(truth(a < b)),
            ">" => return Ok(truth(a > b)),
            _ => bail!("unsupported YST arithmetic operation"),
        };
        // x87 arithmetic in the release engines keeps infinities and NaN
        // (MATH3D's pow() can overflow); integer conversion maps them to the
        // integer-indefinite value (see `int`).
        Ok(Self::Flt(n))
    }
}

/// A typed expression value: numbers, CP932 strings (YU-RIS strings are
/// byte strings; `$_CHR` bytes concatenate into double-byte characters).
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Term {
    Num(Value),
    Str(Vec<u8>),
}

/// Variable access for [`eval`].
pub(super) trait Scope {
    fn number(&self, name: &str, index: &[i64]) -> Result<Value>;
    fn string(&self, name: &str, index: &[i64]) -> Result<Vec<u8>>;
    /// `&@X` / `&$X(i)`: an integer handle naming the variable.
    fn reference(&self, sigil: char, name: &str, index: &[i64]) -> Result<i64>;
}

/// Numeric text of a value as YU-RIS converts it (`$@X`, `$(expr)`).
pub(super) fn number_text(v: Value) -> String {
    match v {
        Value::Int(i) => i.to_string(),
        Value::Flt(f) if f.fract() == 0. && f.abs() < 1e15 => format!("{f:.0}"),
        Value::Flt(f) => format!("{f}"),
    }
}

/// String to number (`@$S`, `@(expr)`): an integer or decimal, else 0.
pub(super) fn text_number(bytes: &[u8]) -> Value {
    let text = String::from_utf8_lossy(bytes);
    let t = text.trim();
    t.parse::<i64>().map(Value::Int).or_else(|_| t.parse::<f64>().map(Value::Flt)).unwrap_or(Value::Int(0))
}

pub(super) fn cp932(s: &str) -> Vec<u8> {
    super::source::encode_text(s)
}

/// Evaluate a YU-RIS expression with string operands.
pub(super) fn eval(source: &str, scope: &dyn Scope) -> Result<Term> {
    ensure!(source.len() <= 65_536, "YST expression budget");
    let mut p = Parser { rest: source, scope };
    let n = p.parse(0, 0, true)?;
    ensure!(p.rest.trim().is_empty(), "invalid YST expression: {source}");
    Ok(n)
}

/// Numeric-only evaluation (variables through `var`).
pub(super) fn expr(source: &str, var: impl Fn(&str, &[i64]) -> Result<Value>) -> Result<Value> {
    struct Numbers<F>(F);
    impl<F: Fn(&str, &[i64]) -> Result<Value>> Scope for Numbers<F> {
        fn number(&self, name: &str, index: &[i64]) -> Result<Value> {
            (self.0)(name, index)
        }
        fn string(&self, name: &str, _: &[i64]) -> Result<Vec<u8>> {
            bail!("string variable ${name} in a numeric expression")
        }
        fn reference(&self, _: char, name: &str, _: &[i64]) -> Result<i64> {
            bail!("reference to {name} in a numeric expression")
        }
    }
    match eval(source, &Numbers(var))? {
        Term::Num(v) => Ok(v),
        Term::Str(_) => bail!("string result in a numeric YST expression: {source}"),
    }
}

impl Term {
    fn num(self) -> Result<Value> {
        match self {
            Term::Num(v) => Ok(v),
            Term::Str(_) => bail!("string operand where YST expects a number"),
        }
    }
    fn truth(&self) -> bool {
        matches!(self, Term::Num(v) if v.f64() != 0.)
    }
    fn binary(self, other: Self, op: &str) -> Result<Self> {
        Ok(match (self, other) {
            (Term::Str(a), Term::Str(b)) => {
                let truth = |b: bool| Term::Num(Value::Int(i64::from(b)));
                match op {
                    "+" => {
                        ensure!(a.len() + b.len() <= 1 << 20, "YST string budget");
                        Term::Str([a, b].concat())
                    }
                    "==" => truth(a == b),
                    "!=" => truth(a != b),
                    "<" => truth(a < b),
                    ">" => truth(a > b),
                    "<=" => truth(a <= b),
                    ">=" => truth(a >= b),
                    _ => bail!("unsupported YST string operation {op}"),
                }
            }
            (Term::Num(a), Term::Num(b)) => Term::Num(a.binary(b, op)?),
            _ => bail!("YST {op} between a string and a number"),
        })
    }
}

struct Parser<'a> {
    rest: &'a str,
    scope: &'a dyn Scope,
}
impl Parser<'_> {
    fn take(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(r) = self.rest.strip_prefix(token) {
            self.rest = r;
            true
        } else {
            false
        }
    }
    fn name(&mut self) -> Result<String> {
        let len = self.rest.bytes().take_while(|c| c.is_ascii_alphanumeric() || matches!(*c, b'_' | b'.')).count();
        ensure!(len > 0, "missing YST variable name");
        let name = self.rest[..len].to_ascii_uppercase();
        self.rest = &self.rest[len..];
        Ok(name)
    }
    fn indices(&mut self, depth: u8, evaluate: bool) -> Result<Vec<i64>> {
        let mut out = Vec::new();
        if self.rest.starts_with('(') {
            self.take("(");
            if self.take(")") {
                return Ok(out);
            }
            loop {
                ensure!(out.len() < 8, "YST variable selector budget");
                out.push(if evaluate { self.parse(0, depth + 1, true)?.num()?.int() } else { self.parse(0, depth + 1, false).map(|_| 0)? });
                if !self.take(",") {
                    break;
                }
            }
            ensure!(self.take(")"), "unclosed YST variable index");
        }
        Ok(out)
    }
    fn primary(&mut self, depth: u8, evaluate: bool) -> Result<Term> {
        self.rest = self.rest.trim_start();
        if self.take("(") {
            let n = self.parse(0, depth + 1, evaluate)?;
            ensure!(self.take(")"), "unclosed YST parenthesis");
            return Ok(n);
        }
        if self.take("-") {
            return Ok(match self.parse(10, depth + 1, evaluate)?.num()? {
                Value::Int(i) => Term::Num(Value::Int(i.wrapping_neg())),
                Value::Flt(f) => Term::Num(Value::Flt(-f)),
            });
        }
        if self.take("+") {
            return self.parse(10, depth + 1, evaluate);
        }
        if let Some(q) = self.rest.chars().next().filter(|c| matches!(c, '"' | '\'' | '`')) {
            let body = &self.rest[1..];
            let end = body.find(q).context("unterminated YST string literal")?;
            let bytes = cp932(&body[..end]);
            self.rest = &body[end + 1..];
            return Ok(Term::Str(bytes));
        }
        if self.take("&") {
            // `&` of a non-variable operand (ERIS passes `&0` for "no
            // variable") is the null handle 0.
            if !self.rest.starts_with(['@', '$']) {
                let _ = self.parse(10, depth + 1, evaluate)?;
                return Ok(Term::Num(Value::Int(0)));
            }
            let sigil = if self.take("@") { '@' } else if self.take("$") { '$' } else { bail!("YST reference needs @ or $") };
            let name = self.name()?;
            let index = self.indices(depth, evaluate)?;
            return Ok(Term::Num(Value::Int(if evaluate { self.scope.reference(sigil, &name, &index)? } else { 0 })));
        }
        if self.take("@") {
            // `@(expr)` / `@$S`: string to number.
            if self.rest.starts_with('(') || self.rest.starts_with('$') {
                let inner = if self.take("(") {
                    let t = self.parse(0, depth + 1, evaluate)?;
                    ensure!(self.take(")"), "unclosed YST conversion");
                    t
                } else {
                    self.primary(depth + 1, evaluate)?
                };
                return Ok(Term::Num(match inner {
                    Term::Str(b) => text_number(&b),
                    Term::Num(v) => v,
                }));
            }
            let name = self.name()?;
            let index = self.indices(depth, evaluate)?;
            return Ok(Term::Num(if evaluate { self.scope.number(&name, &index)? } else { Value::Int(0) }));
        }
        if self.take("$") {
            // `$(expr)` / `$@X`: number to string.
            if self.rest.starts_with('(') || self.rest.starts_with('@') {
                let inner = if self.take("(") {
                    let t = self.parse(0, depth + 1, evaluate)?;
                    ensure!(self.take(")"), "unclosed YST conversion");
                    t
                } else {
                    self.primary(depth + 1, evaluate)?
                };
                return Ok(Term::Str(match inner {
                    Term::Num(v) => number_text(v).into_bytes(),
                    s @ Term::Str(_) => return Ok(s),
                }));
            }
            let name = self.name()?;
            let index = self.indices(depth, evaluate)?;
            return Ok(Term::Str(if evaluate { self.scope.string(&name, &index)? } else { Vec::new() }));
        }
        if self.take("0x") || self.take("0X") {
            let len = self.rest.bytes().take_while(u8::is_ascii_hexdigit).count();
            let value = u64::from_str_radix(&self.rest[..len], 16).context("YST hex literal")?;
            self.rest = &self.rest[len..];
            return Ok(Term::Num(Value::Int(value as i64)));
        }
        let len = self.rest.bytes().take_while(|c| c.is_ascii_digit() || *c == b'.' || *c == b'e').count();
        let literal = &self.rest[..len];
        ensure!(len > 0, "invalid YST expression near {:?}", self.rest.chars().take(24).collect::<String>());
        let value = if literal.contains(['.', 'e']) {
            let f = literal.parse::<f64>().context("YST decimal literal")?;
            ensure!(f.is_finite(), "YST literal range");
            Value::Flt(f)
        } else {
            // Lowered i64::MIN is written as its negation's magnitude.
            Value::Int(match literal.parse::<i64>() {
                Ok(i) => i,
                Err(_) if literal == "9223372036854775808" => i64::MIN,
                Err(_) => bail!("YST integer literal {literal}"),
            })
        };
        self.rest = &self.rest[len..];
        Ok(Term::Num(value))
    }
    fn parse(&mut self, minimum: u8, depth: u8, evaluate: bool) -> Result<Term> {
        ensure!(depth <= 64, "YST expression nesting budget");
        let mut lhs = self.primary(depth, evaluate)?;
        loop {
            self.rest = self.rest.trim_start();
            let Some((op, prec)) = [
                ("||", 1),
                ("&&", 2),
                ("==", 6),
                ("!=", 6),
                ("<=", 7),
                (">=", 7),
                ("<", 7),
                (">", 7),
                ("|", 3),
                ("^", 4),
                ("&", 5),
                ("+", 8),
                ("-", 8),
                ("*", 9),
                ("/", 9),
                ("%", 9),
            ]
            .into_iter()
            .find(|(op, _)| self.rest.starts_with(op)) else {
                break;
            };
            if prec < minimum {
                break;
            }
            self.take(op);
            let short_circuit = (op == "||" && lhs.truth()) || (op == "&&" && !lhs.truth());
            let rhs = self.parse(prec + 1, depth + 1, evaluate && !short_circuit)?;
            if evaluate {
                lhs = if matches!(op, "||" | "&&") {
                    let truth = if op == "||" { lhs.truth() || rhs.truth() } else { lhs.truth() && rhs.truth() };
                    Term::Num(Value::Int(i64::from(truth)))
                } else {
                    lhs.binary(rhs, op)?
                };
            } else {
                lhs = Term::Num(Value::Int(0));
            }
        }
        Ok(lhs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chained_assignments_and_inline_native_block_ends() {
        let (int, tail) =
            assignment(r#"@V((@J-1)*4+@I) = 3; $S(@I)="a;b IFEND[]" IFEND[]"#).unwrap();
        assert_eq!(int, "@V((@J-1)*4+@I) = 3");
        let (text, tail) = assignment(tail).unwrap();
        assert_eq!(text, r#"$S(@I)="a;b IFEND[]""#);
        assert_eq!(tail, "IFEND[]");
        assert_eq!(assignment("@A=1 IFEND[]").unwrap(), ("@A=1", "IFEND[]"));
        assert!(assignment("@A=(1").is_err());
    }

    #[test]
    fn argument_boundaries_keep_spaces_and_quotes() {
        let fields = args(r#"NO=@COUNT+1 X=(640 - @ZX) / 2 FILE="cg/cg 2" Z=2"#).unwrap();
        assert_eq!(fields["X"], "(640 - @ZX) / 2");
        assert_eq!(value(&fields["FILE"]), "cg/cg 2");
        assert!(args("NO=1 NO=2").is_err());
        assert!(args("NO=(1").is_err());
    }
    #[test]
    fn authored_macros_preserve_quoted_arguments_defaults_and_inline_controls() {
        let mut macros = Macros::default();
        macros
            .read(
                r#"MACRO[NAME=r STR="TEXT[RETURN=1]"]
MACRO[NAME=CG STR="GOSUB[#=FADE PSTR=$_M PINT2=$_M2]" DEF="''" DEF2="0"]"#,
            )
            .unwrap();
        assert_eq!(
            macros
                .expand(r#"\CG("cg/a,b.jpg", (2+3))"#)
                .unwrap()
                .as_deref(),
            Some(r#"GOSUB[#=FADE PSTR="cg/a,b.jpg" PINT2=(2+3)]"#)
        );
        assert_eq!(
            macros.expand(r#"\CG()"#).unwrap().as_deref(),
            Some(r#"GOSUB[#=FADE PSTR="" PINT2=0]"#)
        );
        assert!(macros.expand(r"\rOriginal line text").unwrap().is_none());
    }

    #[test]
    fn integer_promotion_comparison_and_index() {
        let resolve = |name: &str, index: &[i64]| match (name, index) {
            ("REAL", []) => Ok(Value::Flt(0.51)),
            ("INDEXED", [2]) => Ok(Value::Int(2)),
            _ => bail!("unknown test variable"),
        };
        assert_eq!(expr("7/3*4 == 8", resolve).unwrap(), Value::Int(1));
        assert_eq!(expr("2*(1.0+@REAL)", resolve).unwrap(), Value::Flt(3.02));
        assert_eq!(expr("@INDEXED(1+1) - 0x4", resolve).unwrap(), Value::Int(-2));
        // Release expression VM: a zero divisor yields 0.
        assert_eq!(expr("1/0", resolve).unwrap(), Value::Int(0));
        assert_eq!(expr("1.5/0", resolve).unwrap(), Value::Flt(0.));
        assert!(expr("2 .. 3", resolve).is_err());
        assert_eq!(
            expr("1 || 0 && @SKIPPED(0,2)", resolve).unwrap(),
            Value::Int(1)
        );
        assert_eq!(
            expr("1 + 2 > 2 && 0 || @INDEXED(2) == 2", resolve).unwrap(),
            Value::Int(1)
        );
        assert_eq!(expr("0 && 1/0", resolve).unwrap(), Value::Int(0));
        // 64-bit integers stay exact; bitwise operators bind below comparison.
        assert_eq!(expr("9223372036854775807 - 1", resolve).unwrap(), Value::Int(i64::MAX - 1));
        assert_eq!(expr("6 & 3 | 8 ^ 1", resolve).unwrap(), Value::Int(11));
        assert_eq!(expr("-7 / 2", resolve).unwrap(), Value::Int(-3));
    }
}

#[derive(Default)]
pub(super) struct Macros(BTreeMap<String, (String, [Option<String>; 8])>);

impl Macros {
    pub fn read(&mut self, text: &str) -> Result<()> {
        for line in text.lines().map(super::source::line_code).map(str::trim) {
            let Ok(Some((name, args, tail))) = command(line) else {
                continue;
            };
            if !name.eq_ignore_ascii_case("MACRO") || !tail.is_empty() {
                continue;
            }
            let Ok(a) = self::args(args) else { continue };
            let Some(key) = a.get("NAME").map(|v| value(v)) else {
                continue;
            };
            let Some(body) = a.get("STR").map(|v| value(v)) else {
                continue;
            };
            if key.is_empty() || key.len() > 64 || body.len() > 4096 || self.0.len() >= 128 {
                continue;
            }
            let defaults = std::array::from_fn(|i| {
                let field = if i == 0 {
                    "DEF".into()
                } else {
                    format!("DEF{}", i + 1)
                };
                a.get(&field).map(|v| {
                    let raw = value(v);
                    if raw == "''" {
                        "\"\"".into()
                    } else {
                        raw.into()
                    }
                })
            });
            if let Some(alias) = a.get("NAME2").map(|v| value(v)).filter(|v| {
                !v.is_empty()
                    && v.len() < 64
                    && v.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.'))
            }) {
                self.0
                    .insert(format!("_{alias}"), (body.to_owned(), defaults.clone()));
            }
            self.0.insert(key.to_owned(), (body.to_owned(), defaults));
        }
        Ok(())
    }

    pub fn is_click(&self) -> bool {
        self.0.get("c").is_some_and(|(body, defaults)| {
            body.eq_ignore_ascii_case("TEXT[CLICK=1]") && defaults.iter().all(Option::is_none)
        })
    }

    /// Bounded whole-line source macro expansion. Parameters retain their
    /// original YST quoting and expression syntax; no raw runtime data or
    /// shell execution enters this preprocessor.
    pub fn expand(&self, line: &str) -> Result<Option<String>> {
        let Some(src) = line.strip_prefix('\\') else {
            return Ok(None);
        };
        let size = src
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(*c, b'_' | b'.'))
            .count();
        let Some((body, defaults)) = self.0.get(&src[..size]) else {
            return Ok(None);
        };
        let tail = src[size..].trim_start();
        let mut suffix = "";
        let mut args = Vec::new();
        if let Some(inner) = tail.strip_prefix('(') {
            let mut depth = 0;
            let mut quote = Quote::default();
            let mut start = 0;
            let mut end = None;
            for (i, c) in inner.char_indices() {
                if quote.step(c) || quote.inside() {
                    continue;
                }
                match c {
                    '(' => depth += 1,
                    ')' if depth > 0 => depth -= 1,
                    ',' | ')' if depth == 0 => {
                        let arg = inner[start..i].trim();
                        if !arg.is_empty() || !args.is_empty() || c == ',' {
                            args.push(arg);
                        }
                        ensure!(args.len() <= 8, "YST macro argument budget");
                        if c == ')' {
                            end = Some(i);
                            break;
                        }
                        start = i + 1;
                    }
                    _ => {}
                }
                ensure!(depth <= 32, "YST macro nesting budget");
            }
            let end = end.context("unclosed YST macro invocation")?;
            let after = inner[end + 1..].trim();
            if !after.is_empty() {
                if let Some(separated) = after.strip_prefix(';') {
                    suffix = separated.trim_start();
                } else {
                    ensure!(
                        command(after)?.is_some(),
                        "unsupported YST trailing macro source"
                    );
                    suffix = after;
                }
            }
        } else if !tail.is_empty() {
            // As in the original tutorial's "\r<text>", a single
            // character text-control macro can be the first token of a
            // display line. Leave that line to the runtime text scanner.
            return Ok(None);
        }
        let mut out = String::new();
        let mut rest = body.as_str();
        while let Some(i) = rest.find("$_M") {
            out.push_str(&rest[..i]);
            rest = &rest[i + 3..];
            let n = match rest.as_bytes().first() {
                Some(b'2'..=b'8') => {
                    let n = usize::from(rest.as_bytes()[0] - b'1');
                    rest = &rest[1..];
                    n
                }
                _ => 0,
            };
            let replacement = args
                .get(n)
                .copied()
                .filter(|v| !v.is_empty())
                .or(defaults[n].as_deref())
                .context("missing YST macro argument")?;
            out.push_str(replacement);
            ensure!(out.len() <= 8192, "YST expanded macro budget");
        }
        out.push_str(rest);
        if !suffix.is_empty() {
            out.push(';');
            out.push_str(suffix);
        }
        ensure!(out.len() <= 8192, "YST expanded macro budget");
        Ok(Some(out))
    }
}
