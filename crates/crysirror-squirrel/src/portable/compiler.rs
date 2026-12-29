// SPDX-License-Identifier: MPL-2.0
//! Squirrel 3 register compiler. L-values stay unevaluated until we know
//! whether to read, prepare a method call, assign a slot or capture a local.
use super::*;
#[derive(Copy, Clone)]
enum Place {
    Reg(i32),
    Local(i32),
    Outer(i32),
    Slot(i32, i32),
}
use Place::*;
#[derive(Default)]
struct FnState {
    code: Code,
    locals: Vec<(String, i32)>,
    next: i32,
    high: i32,
    loops: Vec<(Vec<usize>, Vec<usize>)>,
}
struct Parser {
    tokens: Vec<String>,
    at: usize,
    depth: usize,
    f: FnState,
    parents: Vec<FnState>,
}
impl FnState {
    fn lookup(&self, k: &str) -> Option<Place> {
        self.locals
            .iter()
            .rev()
            .find(|(name, _)| name == k)
            .map(|(_, r)| Local(*r))
            .or_else(|| {
                self.code
                    .outer
                    .iter()
                    .position(|(_, _, name)| name == k)
                    .map(|n| Outer(n as i32))
            })
    }
    fn capture(&mut self, name: &str, p: Place) -> Result<Place> {
        let (outer, i) = match p {
            Local(i) => (false, i),
            Outer(i) => (true, i),
            _ => bail!("invalid capture"),
        };
        let n = self.code.outer.len();
        ensure!(n < 255, "capture limit");
        self.code.outer.push((outer, i, name.into()));
        Ok(Outer(n as i32))
    }
}
pub(super) fn compile(s: &str) -> Result<Code> {
    let mut parser = Parser {
        tokens: lex::tokens(s)?,
        at: 0,
        depth: 0,
        f: Default::default(),
        parents: vec![],
    };
    parser.f.code.name = "main".into();
    parser.f.code.variadic = true;
    parser.param("this".into())?;
    parser.param("vargv".into())?;
    while parser.peek() != "" {
        parser
            .stmt()
            .with_context(|| format!("at token {} ({})", parser.at, parser.peek()))?
    }
    Ok(parser.finish())
}
impl Parser {
    fn peek(&self) -> &str {
        self.tokens.get(self.at).map_or("", String::as_str)
    }
    fn take(&mut self) -> Result<String> {
        let t = self.tokens.get(self.at).context("unexpected end")?.clone();
        self.at += 1;
        Ok(t)
    }
    fn eat(&mut self, t: &str) -> bool {
        if self.peek() == t {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn need(&mut self, t: &str) -> Result<()> {
        ensure!(self.eat(t), "expected {t}, got {}", self.peek());
        Ok(())
    }
    fn ident(&mut self) -> Result<String> {
        let k = self.take()?;
        ensure!(
            k.starts_with(|c: char| c == '_' || c.is_alphabetic()),
            "identifier required: {k}"
        );
        Ok(k)
    }
    fn pos(&self) -> usize {
        self.f.code.ops.len()
    }
    fn op(&mut self, op: u8, a: i32, b: i32, c: i32, d: i32) -> usize {
        let at = self.pos();
        self.f.code.ops.push(Op(op, a, b, c, d));
        at
    }
    fn patch(&mut self, at: usize, dest: usize) {
        self.f.code.ops[at].2 = dest as i32 - at as i32 - 1
    }
    fn here(&mut self, at: usize) {
        self.patch(at, self.pos())
    }
    fn alloc(&mut self) -> Result<i32> {
        let r = self.f.next;
        ensure!(r < 255, "function register limit");
        self.f.next += 1;
        self.f.high = self.f.high.max(r + 1);
        Ok(r)
    }
    fn local(&mut self, k: String) -> Result<i32> {
        let r = self.alloc()?;
        self.f.locals.push((k, r));
        Ok(r)
    }
    fn param(&mut self, k: String) -> Result<()> {
        self.local(k.clone())?;
        self.f.code.params.push(k);
        Ok(())
    }
    fn emit(&mut self, op: u8, b: i32, c: i32, d: i32) -> Result<i32> {
        let r = self.alloc()?;
        self.op(op, r, b, c, d);
        Ok(r)
    }
    fn lit(&mut self, v: V) -> Result<i32> {
        let n = self.f.code.pool.len() as i32;
        self.f.code.pool.push(v);
        self.emit(1, n, 0, 0)
    }
    fn key(&mut self, k: &str) -> Result<i32> {
        self.lit(string(k))
    }
    fn lookup(&mut self, k: &str) -> Result<Place> {
        if let Some(v) = self.f.lookup(k) {
            return Ok(v);
        }
        for i in (0..self.parents.len()).rev() {
            if let Some(mut v) = self.parents[i].lookup(k) {
                for f in &mut self.parents[i + 1..] {
                    v = f.capture(k, v)?
                }
                return self.f.capture(k, v);
            }
        }
        Ok(Slot(0, self.key(k)?))
    }
    fn read(&mut self, p: Place) -> Result<i32> {
        match p {
            Local(i) | Reg(i) => Ok(i),
            Outer(i) => self.emit(0x20, i, 0, 0),
            Slot(o, k) => self.emit(14, o, k, 0),
        }
    }
    fn store(&mut self, p: Place, r: i32, new: bool) -> Result<()> {
        match p {
            Local(i) => self.op(10, i, r, 0, 0),
            Outer(i) => self.op(31, 255, i, r, 0),
            Slot(o, k) => self.op(if new { 11 } else { 13 }, 255, o, k, r),
            Reg(_) => bail!("assignment requires a variable"),
        };
        Ok(())
    }
    fn finish(&mut self) -> Code {
        self.op(23, 255, 0, 0, 0);
        self.f.code.slots = self.f.high;
        std::mem::take(&mut self.f.code)
    }
    fn function(&mut self, name: String, short: bool) -> Result<i32> {
        ensure!(self.parents.len() < 48, "function depth");
        self.need("(")?;
        let mut defaults = vec![];
        let mut params = vec![];
        let mut variadic = false;
        while !self.eat(")") {
            if self.eat("...") {
                variadic = true;
                params.push("vargv".to_owned());
                self.need(")")?;
                break;
            }
            params.push(self.ident()?);
            if self.eat("=") {
                defaults.push(self.value(0)?)
            } else {
                ensure!(defaults.is_empty(), "missing parameter default")
            }
            if !self.eat(",") {
                self.need(")")?;
                break;
            }
        }
        self.parents.push(std::mem::take(&mut self.f));
        self.f.code.name = name;
        self.f.code.variadic = variadic;
        self.f.code.defaults = defaults;
        self.param("this".into())?;
        for k in params {
            self.param(k)?
        }
        if short {
            let r = self.value(0)?;
            self.op(23, 1, r, 0, 0);
        } else {
            self.stmt()?
        }
        let child = self.finish();
        self.f = self.parents.pop().unwrap();
        let n = self.f.code.children.len() as i32;
        self.f.code.children.push(Rc::new(child));
        self.emit(0x30, n, 255, 0)
    }
    fn object(&mut self, class: bool) -> Result<i32> {
        let base = if class && self.eat("extends") {
            self.value(0)?
        } else {
            -1
        };
        if class {
            self.need("{")?
        }
        let obj = self.emit(
            33,
            if class { base } else { 0 },
            255,
            if class { 2 } else { 0 },
        )?;
        while !self.eat("}") {
            let flags = if class && self.eat("static") { 2 } else { 0 };
            let (k, r) = if self.eat("function") || (class && self.peek() == "constructor") {
                let name = self.ident()?;
                let k = self.key(&name)?;
                (k, self.function(name, false)?)
            } else {
                let k = if self.eat("[") {
                    let r = self.value(0)?;
                    self.need("]")?;
                    r
                } else {
                    let name = self.take()?;
                    self.key(name.trim_start_matches('"'))?
                };
                if !self.eat(":") {
                    self.need("=")?
                }
                (k, self.value(0)?)
            };
            self.op(
                if class { 0x3a } else { 11 },
                if class { flags } else { 255 },
                obj,
                k,
                r,
            );
            self.f.next = obj + 1;
            self.eat(",");
            self.eat(";");
        }
        Ok(obj)
    }
    fn value(&mut self, min: u8) -> Result<i32> {
        let p = self.expr(min)?;
        self.read(p)
    }
    fn inc(&mut self, p: Place, plus: bool, post: bool) -> Result<Place> {
        let i = self.read(p)?;
        let old = if post { self.emit(10, i, 0, 0)? } else { i };
        let one = self.emit(2, 1, 0, 0)?;
        let v = self.emit(if plus { 17 } else { 18 }, one, i, 0)?;
        self.store(p, v, false)?;
        Ok(Reg(if post { old } else { v }))
    }
    fn expr(&mut self, min: u8) -> Result<Place> {
        ensure!(self.depth < 80, "expression depth");
        self.depth += 1;
        let t = self.take()?;
        let mut base_call = t == "base";
        let mut p = match t.as_str() {
            "vargc" if self.f.code.variadic => {
                let slot = self.f.code.params.len() as i32 - 1;
                let k = self.key("len")?;
                let f = self.alloc()?;
                let recv = self.alloc()?;
                self.op(7, f, k, slot, recv);
                self.op(6, f, f, recv, 1);
                Reg(f)
            }
            "null" => Reg(self.emit(24, 1, 0, 0)?),
            "true" | "false" => Reg(self.emit(26, (t == "true").into(), 0, 0)?),
            "::" => {
                let root = self.emit(25, 0, 0, 0)?;
                let k = self.ident()?;
                Slot(root, self.key(&k)?)
            }
            "(" => {
                let v = self.expr(0)?;
                self.need(")")?;
                v
            }
            "{" => Reg(self.object(false)?),
            "class" => Reg(self.object(true)?),
            "[" => {
                let r = self.emit(33, 0, 0, 1)?;
                while !self.eat("]") {
                    let v = self.value(0)?;
                    self.op(34, r, v, 0, 0);
                    self.f.next = r + 1;
                    self.eat(",");
                }
                Reg(r)
            }
            "function" | "@" => Reg(self.function(String::new(), t == "@")?),
            "++" | "--" => {
                let l = self.expr(15)?;
                self.inc(l, t == "++", false)?
            }
            "delete" => {
                let Slot(o, k) = self.expr(15)? else {
                    bail!("delete requires slot")
                };
                Reg(self.emit(12, o, k, 0)?)
            }
            "base" => Reg(self.emit(59, 0, 0, 0)?),
            "!" | "~" | "-" | "typeof" | "clone" | "resume" => {
                let x = self.value(15)?;
                Reg(self.emit(
                    match t.as_str() {
                        "!" => 46,
                        "~" => 47,
                        "-" => 45,
                        "typeof" => 54,
                        "clone" => 53,
                        _ => 50,
                    },
                    x,
                    0,
                    0,
                )?)
            }
            _ if t.starts_with('"') => Reg(self.key(&t[1..])?),
            _ if t.starts_with("0x") || t.starts_with("0X") => {
                Reg(self.lit(I(u64::from_str_radix(&t[2..], 16)? as i64))?)
            }
            _ if t.as_bytes()[0].is_ascii_digit() => {
                Reg(self.lit(if t.contains(['.', 'e', 'E']) {
                    F(t.parse::<f32>()?.into())
                } else if t.len() > 1 && t.starts_with('0') {
                    I(i64::from_str_radix(&t, 8)?)
                } else {
                    I(t.parse()?)
                })?)
            }
            _ if t.starts_with(|c: char| c == '_' || c.is_alphabetic()) => self.lookup(&t)?,
            _ => bail!("unexpected expression {t}"),
        };
        loop {
            if self.eat(".") {
                let name = self.ident()?;
                p = Slot(self.read(p)?, self.key(&name)?);
                continue;
            }
            if self.eat("[") {
                p = Slot(self.read(p)?, self.value(0)?);
                self.need("]")?;
                continue;
            }
            if self.eat("(") {
                let f = self.alloc()?;
                let base = self.alloc()?;
                if let Slot(o, k) = p {
                    self.op(7, f, k, o, base);
                    if base_call {
                        self.op(10, base, 0, 0, 0);
                        base_call = false;
                    }
                } else {
                    let src = self.read(p)?;
                    self.op(10, f, src, 0, 0);
                    self.op(10, base, 0, 0, 0);
                }
                let mut count = 1;
                while !self.eat(")") {
                    self.f.next = base + count;
                    let v = self.value(0)?;
                    self.op(10, base + count, v, 0, 0);
                    count += 1;
                    if !self.eat(",") {
                        self.need(")")?;
                        break;
                    }
                }
                ensure!(base + count <= 255, "call register limit");
                self.f.high = self.f.high.max(base + count);
                self.op(6, f, f, base, count);
                self.f.next = f + 1;
                p = Reg(f);
                continue;
            }
            if matches!(self.peek(), "++" | "--") {
                let plus = self.take()? == "++";
                p = self.inc(p, plus, true)?;
                continue;
            }
            let (prec, op, mode) = match self.peek() {
                "=" | "<-" | "+=" | "-=" | "*=" | "/=" | "%=" => (1, 0, 0),
                "?" => (2, 0, 0),
                "||" => (3, 44, 0),
                "&&" => (4, 43, 0),
                "|" => (5, 22, 2),
                "^" => (6, 22, 3),
                "&" => (7, 22, 0),
                "==" => (8, 15, 0),
                "!=" => (8, 16, 0),
                "<=>" => (8, 40, 5),
                ">" => (9, 40, 0),
                ">=" => (9, 40, 2),
                "<" => (9, 40, 3),
                "<=" => (9, 40, 4),
                "in" => (9, 41, 0),
                "instanceof" => (9, 42, 0),
                "<<" => (10, 22, 4),
                ">>" => (10, 22, 5),
                ">>>" => (10, 22, 6),
                "+" => (11, 17, 0),
                "-" => (11, 18, 0),
                "*" => (12, 19, 0),
                "/" => (12, 20, 0),
                "%" => (12, 21, 0),
                _ => break,
            };
            if prec < min {
                break;
            }
            let operator = self.take()?;
            if prec == 1 {
                let value = if matches!(operator.as_str(), "=" | "<-") {
                    self.value(1)?
                } else {
                    let left = self.read(p)?;
                    let right = self.value(1)?;
                    self.emit(
                        match operator.as_str() {
                            "+=" => 17,
                            "-=" => 18,
                            "*=" => 19,
                            "/=" => 20,
                            _ => 21,
                        },
                        right,
                        left,
                        0,
                    )?
                };
                self.store(p, value, operator == "<-")?;
                p = Reg(value);
                continue;
            }
            let left = self.read(p)?;
            if prec == 2 {
                let dst = self.alloc()?;
                let jump = self.op(30, left, 0, 0, 0);
                let yes = self.value(0)?;
                self.op(10, dst, yes, 0, 0);
                self.need(":")?;
                let end = self.op(28, 0, 0, 0, 0);
                self.here(jump);
                let no = self.value(1)?;
                self.op(10, dst, no, 0, 0);
                self.here(end);
                p = Reg(dst)
            } else if prec <= 4 {
                let dst = self.alloc()?;
                let jump = self.op(op, dst, 0, left, 0);
                let right = self.value(prec + 1)?;
                self.op(10, dst, right, 0, 0);
                self.here(jump);
                p = Reg(dst)
            } else {
                let right = self.value(prec + 1)?;
                p = Reg(self.emit(op, right, left, mode)?)
            }
        }
        self.depth -= 1;
        Ok(p)
    }
    fn close_scope(&mut self, n: usize, r: i32) {
        if self.f.locals.len() > n {
            self.op(60, 0, r, 0, 0);
        }
        self.f.locals.truncate(n);
        self.f.next = r;
    }
    fn loop_body(&mut self, again: usize, exit: usize) -> Result<()> {
        self.f.loops.push(Default::default());
        self.stmt()?;
        let jump = self.op(28, 0, 0, 0, 0);
        self.patch(jump, again);
        self.here(exit);
        let (breaks, continues) = self.f.loops.pop().unwrap();
        for i in breaks {
            self.here(i)
        }
        for i in continues {
            self.patch(i, again)
        }
        Ok(())
    }
    fn stmt(&mut self) -> Result<()> {
        ensure!(self.depth < 80, "statement depth");
        self.depth += 1;
        let n = self.f.locals.len();
        let base = self.f.next;
        let mut keep = false;
        match self.peek() {
            ";" => {
                self.at += 1;
            }
            "{" => {
                self.at += 1;
                while !self.eat("}") {
                    self.stmt()?
                }
            }
            "local" | "const" => {
                self.at += 1;
                if self.eat("function") {
                    let name = self.ident()?;
                    let dst = self.local(name.clone())?;
                    let r = self.function(name, false)?;
                    self.op(10, dst, r, 0, 0);
                    self.f.next = dst + 1;
                } else {
                    loop {
                        let name = self.ident()?;
                        let dst = self.alloc()?;
                        if self.eat("=") {
                            let v = self.value(0)?;
                            self.op(10, dst, v, 0, 0);
                        } else {
                            self.op(24, dst, 1, 0, 0);
                        }
                        self.f.next = dst + 1;
                        self.f.locals.push((name, dst));
                        if !self.eat(",") {
                            break;
                        }
                    }
                }
                keep = true;
            }
            "function" | "class" => {
                let kind = self.take()?;
                let mut name = self.ident()?;
                let mut slot = Slot(0, self.key(&name)?);
                while self.eat("::") {
                    let parent = self.read(slot)?;
                    name = self.ident()?;
                    slot = Slot(parent, self.key(&name)?)
                }
                let value = if kind == "class" {
                    self.object(true)?
                } else {
                    self.function(name, false)?
                };
                self.store(slot, value, true)?;
            }
            "return" | "yield" => {
                let yield_op = self.take()? == "yield";
                self.f.code.generator |= yield_op;
                let (a, b) = if matches!(self.peek(), ";" | "}" | "") {
                    (255, 0)
                } else {
                    (1, self.value(0)?)
                };
                self.op(if yield_op { 49 } else { 23 }, a, b, self.f.next, 0);
            }
            "throw" => {
                self.at += 1;
                let r = self.value(0)?;
                self.op(57, r, 0, 0, 0);
            }
            "try" => {
                self.at += 1;
                let dst = self.alloc()?;
                let catch = self.op(55, dst, 0, 0, 0);
                self.stmt()?;
                self.op(56, 1, 0, 0, 0);
                let end = self.op(28, 0, 0, 0, 0);
                self.here(catch);
                self.need("catch")?;
                self.need("(")?;
                let name = self.ident()?;
                self.need(")")?;
                self.f.locals.push((name, dst));
                self.stmt()?;
                self.here(end)
            }
            "if" => {
                self.at += 1;
                self.need("(")?;
                let cond = self.value(0)?;
                self.need(")")?;
                let no = self.op(30, cond, 0, 0, 0);
                self.stmt()?;
                if self.eat("else") {
                    let end = self.op(28, 0, 0, 0, 0);
                    self.here(no);
                    self.stmt()?;
                    self.here(end)
                } else {
                    self.here(no)
                }
            }
            "break" | "continue" => {
                let is_break = self.take()? == "break";
                let jump = self.op(28, 0, 0, 0, 0);
                let (br, cont) = self.f.loops.last_mut().context("outside loop")?;
                if is_break {
                    br.push(jump)
                } else {
                    cont.push(jump)
                }
            }
            "do" => {
                self.at += 1;
                let start = self.pos();
                self.f.loops.push(Default::default());
                self.stmt()?;
                self.need("while")?;
                self.need("(")?;
                let again = self.pos();
                let cond = self.value(0)?;
                self.need(")")?;
                let exit = self.op(30, cond, 0, 0, 0);
                let back = self.op(28, 0, 0, 0, 0);
                self.patch(back, start);
                self.here(exit);
                let (br, cont) = self.f.loops.pop().unwrap();
                for i in br {
                    self.here(i)
                }
                for i in cont {
                    self.patch(i, again)
                }
            }
            "switch" => {
                self.at += 1;
                self.need("(")?;
                let test = self.value(0)?;
                self.need(")")?;
                self.need("{")?;
                self.f.loops.push(Default::default());
                let mut miss = None;
                while self.eat("case") {
                    let fall = miss.map(|prev| {
                        let jump = self.op(28, 0, 0, 0, 0);
                        self.here(prev);
                        jump
                    });
                    let entry = self.f.next;
                    let rhs = self.value(0)?;
                    self.need(":")?;
                    let cond = self.emit(15, rhs, test, 0)?;
                    miss = Some(self.op(30, cond, 0, 0, 0));
                    if let Some(i) = fall {
                        self.here(i);
                    }
                    while !matches!(self.peek(), "case" | "default" | "}") {
                        self.stmt()?
                    }
                    self.close_scope(n, entry);
                }
                if let Some(i) = miss {
                    self.here(i);
                }
                if self.eat("default") {
                    self.need(":")?;
                    while self.peek() != "}" {
                        self.stmt()?;
                    }
                }
                self.need("}")?;
                let (br, cont) = self.f.loops.pop().unwrap();
                for i in br {
                    self.here(i)
                }
                if !cont.is_empty() {
                    self.f
                        .loops
                        .last_mut()
                        .context("continue outside loop")?
                        .1
                        .extend(cont);
                }
            }
            "while" | "for" => {
                let init = self.take()? == "for";
                self.need("(")?;
                if init {
                    self.stmt()?
                }
                let start = self.pos();
                let cond = if self.peek() == ";" {
                    self.emit(26, 1, 0, 0)?
                } else {
                    self.value(0)?
                };
                let exit = self.op(30, cond, 0, 0, 0);
                let mut again = start;
                if init {
                    self.need(";")?;
                    let skip = self.op(28, 0, 0, 0, 0);
                    again = self.pos();
                    if self.peek() != ")" {
                        self.value(0)?;
                    }
                    let jump = self.op(28, 0, 0, 0, 0);
                    self.patch(jump, start);
                    self.here(skip);
                }
                self.need(")")?;
                self.loop_body(again, exit)?;
            }
            "foreach" => {
                self.at += 1;
                self.need("(")?;
                let mut k = String::new();
                let mut name = self.ident()?;
                if self.eat(",") {
                    k = name;
                    name = self.ident()?
                }
                self.need("in")?;
                let v = self.value(0)?;
                self.need(")")?;
                let i = self.local(k)?;
                self.local(name)?;
                self.alloc()?;
                self.op(24, i, 3, 0, 0);
                let start = self.op(51, v, 0, i, 0);
                self.op(52, v, 0, i, 0);
                self.loop_body(start, start)?;
                self.patch(start + 1, self.pos() + 1);
            }
            _ => {
                self.value(0)?;
            }
        }
        if !keep {
            self.close_scope(n, base)
        }
        self.eat(";");
        self.depth -= 1;
        Ok(())
    }
}
