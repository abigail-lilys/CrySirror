// SPDX-License-Identifier: MPL-2.0
//! wsh/main.cpp at krkr2 dec49af9. Persistent, per-client VBScript environment.
//! Host dispatch goes through the same TJS properties and local OLE facades as JScript.
mod calendar;
mod intrinsics;
use super::{H, Result, Rt, TjsError, V};
use std::{collections::BTreeMap, rc::Rc};
use vbscript::parser::{Parser, ast::*};

#[derive(Default)]
pub(crate) struct State {
    globals: Option<H>,
    classes: BTreeMap<String, Rc<Class>>,
    procedures: BTreeMap<String, Rc<Stmt>>,
    frames: Vec<H>,
    explicit: bool,
    running: bool,
}
impl State {
    pub(super) fn roots(&self, out: &mut Vec<H>) {
        out.extend(self.globals);
        out.extend(&self.frames);
    }
}
fn error(msg: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(format!("VBScript: {msg}"))
}
fn boolean(b: bool) -> V {
    V::Integer(-(b as i64))
}
fn literal(l: &Lit) -> Result<V> {
    Ok(match l {
        Lit::Int(s) => {
            let lower = s.to_ascii_lowercase();
            let n = lower.trim_end_matches('&');
            V::Integer(
                if let Some(h) = n.strip_prefix("&h") {
                    i64::from_str_radix(h, 16)
                } else if let Some(o) = n.strip_prefix("&o") {
                    i64::from_str_radix(o, 8)
                } else {
                    n.parse()
                }
                .map_err(error)?,
            )
        }
        Lit::Float(f) => V::Real(*f),
        Lit::Str(s) => V::String(s.clone()),
        Lit::DateTime(s) => calendar::literal_date(s)?,
        Lit::Bool(b) => boolean(*b),
        Lit::Empty => V::Void,
        Lit::Null | Lit::Nothing => V::Null,
    })
}
fn binary(op: &str, a: V, b: V) -> Result<V> {
    match op {
        "&" => {
            let mut s = a.to_tjs_string()?;
            let r = b.to_tjs_string()?;
            if s.len() + r.len() > 16 * 1024 * 1024 {
                return Err(error("string too long"));
            }
            s.push_str(&r);
            Ok(V::String(s))
        }
        "+" if matches!((&a, &b), (V::String(_), V::String(_))) => binary("&", a, b),
        "+" => a.to_number_variant()?.add(&b.to_number_variant()?),
        "-" => a.sub(&b),
        "*" => a.mul(&b),
        "/" if b.to_real()? == 0. => Err(error("division by zero")),
        "/" => a.div(&b),
        "\\" => a.idiv(&b),
        "mod" => a.modulo(&b),
        "^" => Ok(V::Real(a.to_real()?.powf(b.to_real()?))),
        "and" => a.binary_int(&b, |x, y| x & y),
        "or" => a.binary_int(&b, |x, y| x | y),
        "xor" => a.binary_int(&b, |x, y| x ^ y),
        "eqv" => a.binary_int(&b, |x, y| !(x ^ y)),
        "imp" => a.binary_int(&b, |x, y| !x | y),
        "=" => Ok(boolean(a.normal_eq(&b))),
        "is" => Ok(boolean(a.discern_eq(&b))),
        "<>" => Ok(boolean(!a.normal_eq(&b))),
        "<" => Ok(boolean(a.less_than(&b)?)),
        ">" => Ok(boolean(a.greater_than(&b)?)),
        "<=" => Ok(boolean(!a.greater_than(&b)?)),
        ">=" => Ok(boolean(!a.less_than(&b)?)),
        _ => Err(error(format!("unknown operator {op}"))),
    }
}
#[derive(PartialEq)]
enum Flow {
    Next,
    Return,
    BreakFor,
    BreakDo,
}
struct Vm<'a> {
    rt: &'a mut Rt,
    global: H,
    local: H,
    receiver: Option<H>,
    with: Option<H>,
    remaining: usize,
    resume: bool,
    depth: usize,
}
fn obj(v: V) -> Result<H> {
    v.object_handle().ok_or_else(|| error("expected object"))
}
#[derive(Default)]
struct Class {
    default: Option<String>,
    fields: Vec<VarDecl>,
    methods: BTreeMap<String, Rc<Stmt>>,
    setters: BTreeMap<String, Rc<Stmt>>,
    object_setters: BTreeMap<String, Rc<Stmt>>,
}
impl Vm<'_> {
    fn class(&self, h: H) -> Option<Rc<Class>> {
        let V::String(k) = self.rt.object_member(h, "__vbs_class") else {
            return None;
        };
        self.rt.host().scripts.vb.classes.get(&k).cloned()
    }
    fn new_instance(&mut self, name: &str) -> Result<V> {
        let k = name.to_lowercase();
        let class = self
            .rt
            .host()
            .scripts
            .vb
            .classes
            .get(&k)
            .cloned()
            .ok_or_else(|| error(format!("class {name} not found")))?;
        let h = self.rt.alloc_ordinary_object();
        self.rt.add_object_class_info(h, name);
        self.rt.set_object_member(h, "__vbs_class", V::String(k));
        let old = std::mem::replace(&mut self.local, h);
        let r = self.declare(&class.fields);
        self.local = old;
        r?;
        if let Some(p) = class.methods.get("class_initialize") {
            self.invoke(Some(h), "class_initialize", p, &[], vec![])?;
        }
        Ok(V::Object(h))
    }

    fn step(&mut self) -> Result<()> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or_else(|| error("execution limit"))?;
        Ok(())
    }
    fn name(&self, h: H, k: &str) -> String {
        if self.class(h).is_some() {
            return k.to_lowercase();
        }
        if self.rt.has_object_member(h, k) {
            return k.to_owned();
        }
        self.rt
            .object_members(h)
            .into_iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(n, _)| n)
            .unwrap_or_else(|| k.to_owned())
    }
    fn scope(&self, k: &str) -> Result<H> {
        if self.rt.has_object_member(self.local, k) {
            Ok(self.local)
        } else if let Some(owner) = self.receiver
            && (self.rt.has_object_member(owner, k)
                || self.class(owner).is_some_and(|c| {
                    c.methods.contains_key(k)
                        || c.setters.contains_key(k)
                        || c.object_setters.contains_key(k)
                }))
        {
            Ok(owner)
        } else if self.rt.has_object_member(self.global, k) {
            Ok(self.global)
        } else if self.rt.host().scripts.vb.explicit {
            Err(error(format!("undeclared {k}")))
        } else {
            Ok(self.local)
        }
    }
    fn target(&mut self, e: &Expr) -> Result<(H, String)> {
        match &e.node {
            ExprKind::Ident(n) => {
                let k = n.to_lowercase();
                Ok((self.scope(&k)?, k))
            }
            ExprKind::MemberExpression { base, property } => {
                let o = obj(self.eval(base)?)?;
                Ok((o, self.name(o, property)))
            }
            ExprKind::FnApplication { callee, args } => {
                let h = obj(self.eval(callee)?)?;
                let indexes = self.args(args)?;
                self.index(h, &indexes)
            }
            _ => Err(error("invalid assignment")),
        }
    }
    fn index(&mut self, mut h: H, args: &[V]) -> Result<(H, String)> {
        let Some((last, rest)) = args.split_last() else {
            return Err(error("index required"));
        };
        for n in rest {
            h = obj(self.rt.resolve_object_member(h, &n.to_tjs_string()?)?)?;
        }
        if let Some(v) = self.rt.array_elements(h) {
            let i = usize::try_from(last.to_integer()?).map_err(error)?;
            if i >= v.len() {
                return Err(error("subscript out of range"));
            }
            return Ok((h, i.to_string()));
        }
        Ok((h, last.to_tjs_string()?))
    }
    fn assign(&mut self, e: &Expr, v: V, object: bool) -> Result<()> {
        if let ExprKind::FnApplication { callee, args } = &e.node {
            let (h, key) = if let ExprKind::MemberExpression { base, property } = &callee.node {
                let owner = obj(self.eval(base)?)?;
                let name = self.name(owner, property);
                if self.rt.has_object_member(owner, "__ole_entries")
                    || self.class(owner).is_some_and(|c| {
                        c.setters.contains_key(&name) || c.object_setters.contains_key(&name)
                    })
                {
                    (owner, name.to_lowercase())
                } else {
                    (
                        obj(self.rt.resolve_object_member(owner, &name)?)?,
                        "item".into(),
                    )
                }
            } else {
                let h = obj(self.eval(callee)?)?;
                let name = self
                    .class(h)
                    .and_then(|c| c.default.clone())
                    .unwrap_or_else(|| "item".into());
                (h, name)
            };
            let mut values = self.args(args)?;
            if self.rt.has_object_member(h, "__ole_entries") {
                values.insert(0, V::String(key));
                values.push(v);
                self.rt.call_object_method(h, "set", values)?;
                return Ok(());
            }
            if let Some(c) = self.class(h) {
                let setters = if object {
                    &c.object_setters
                } else {
                    &c.setters
                };
                if let Some(proc) = setters.get(&key) {
                    let mut params = args.clone();
                    params.push(None);
                    values.push(v);
                    self.invoke(Some(h), &key, proc, &params, values)?;
                    return Ok(());
                }
            }
            let (o, k) = self.index(h, &values)?;
            return self.rt.put_object_member(o, &k, v);
        }
        let (o, k) = self.target(e)?;
        if let Some(c) = self.class(o) {
            let setters = if object {
                &c.object_setters
            } else {
                &c.setters
            };
            if let Some(p) = setters.get(&k) {
                self.invoke(Some(o), &k, p, &[None], vec![v])?;
                return Ok(());
            }
            if c.methods.contains_key(&k) {
                return Err(error(format!("cannot assign {k}")));
            }
        }
        self.rt.put_object_member(o, &k, v)
    }
    fn args(&mut self, args: &[Option<Expr>]) -> Result<Vec<V>> {
        args.iter()
            .map(|e| e.as_ref().map_or(Ok(V::Void), |e| self.eval(e)))
            .collect()
    }
    fn eval(&mut self, e: &Expr) -> Result<V> {
        self.step()?;
        self.depth += 1;
        if self.depth > 128 {
            self.depth -= 1;
            return Err(error("expression nesting limit"));
        }
        let result = self.expr(e);
        self.depth -= 1;
        result
    }
    fn expr(&mut self, e: &Expr) -> Result<V> {
        use ExprKind::*;
        match &e.node {
            Literal(l) => literal(l),
            Ident(n) => {
                let k = n.to_lowercase();
                Ok(match k.as_str() {
                    "date" | "time" | "now" | "timer" => calendar::builtin(&k, &[])?,
                    "vbdate" => V::Integer(7),
                    "vbsunday" | "vbmonday" | "vbtuesday" | "vbwednesday" | "vbthursday"
                    | "vbfriday" | "vbsaturday" => V::Integer(
                        1 + [
                            "vbsunday",
                            "vbmonday",
                            "vbtuesday",
                            "vbwednesday",
                            "vbthursday",
                            "vbfriday",
                            "vbsaturday",
                        ]
                        .iter()
                        .position(|&d| d == k)
                        .unwrap() as i64,
                    ),
                    "vbshortdate" => V::Integer(2),
                    "vblongdate" => V::Integer(1),
                    "vbshorttime" => V::Integer(4),
                    "vblongtime" => V::Integer(3),
                    "vbgeneraldate" => V::Integer(0),
                    "err" => V::Object(intrinsics::err_object(self.rt, self.global)),
                    "vbnullchar" => V::String("\0".into()),
                    "vbback" => V::String("\x08".into()),
                    "vbformfeed" => V::String("\x0c".into()),
                    "vbverticaltab" => V::String("\x0b".into()),
                    "vbtrue" => V::Integer(-1),
                    "vbfalse" | "vbempty" => V::Integer(0),
                    "vbnull" => V::Integer(1),
                    "vbinteger" => V::Integer(2),
                    "vblong" => V::Integer(3),
                    "vbsingle" => V::Integer(4),
                    "vbdouble" => V::Integer(5),
                    "vbstring" => V::Integer(8),
                    "vbobject" => V::Integer(9),
                    "vbboolean" => V::Integer(11),
                    "vbarray" => V::Integer(8192),
                    "me" => V::Object(self.receiver.ok_or_else(|| error("Me outside a method"))?),
                    "kirikiri" => V::Object(self.rt.global_handle()),
                    "vbcrlf" | "vbnewline" => V::String("\r\n".into()),
                    "vbtab" => V::String("\t".into()),
                    "vbcr" => V::String("\r".into()),
                    "vblf" => V::String("\n".into()),
                    "vbnullstring" => V::String(String::new()),
                    "vbtextcompare" => V::Integer(1),
                    "vbbinarycompare" => V::Integer(0),
                    _ if !self.rt.has_object_member(self.local, &k)
                        && (self.rt.host().scripts.vb.procedures.contains_key(&k)
                            || self
                                .receiver
                                .and_then(|h| self.class(h))
                                .is_some_and(|c| c.methods.contains_key(&k))) =>
                    {
                        return self.call(e, &[]);
                    }
                    _ => self.rt.object_member(self.scope(&k)?, &k),
                })
            }
            PrefixOp { op, expr } => {
                let a = self.eval(expr)?;
                match op.to_string().to_lowercase().as_str() {
                    "-" => a.negate(),
                    "+" => a.to_number_variant(),
                    "not" => a.bit_not(),
                    _ => Err(error(op)),
                }
            }
            InfixOp { op, lhs, rhs } => binary(
                &op.to_string().to_lowercase(),
                self.eval(lhs)?,
                self.eval(rhs)?,
            ),
            Paren(e) => self.eval(e),
            FnApplication { callee, args } => self.call(callee, args),
            WithScoped => self
                .with
                .map(V::Object)
                .ok_or_else(|| error("missing With")),
            MemberExpression { .. } => {
                let (h, k) = self.target(e)?;
                if let Some(c) = self.class(h)
                    && let Some(p) = c.methods.get(&k)
                {
                    return self.invoke(Some(h), &k, p, &[], vec![]);
                }
                self.rt.resolve_object_member(h, &k)
            }
            New(n) => self.new_instance(n),
        }
    }
    fn call(&mut self, e: &Expr, args: &[Option<Expr>]) -> Result<V> {
        if let ExprKind::FnApplication {
            callee,
            args: inner,
        } = &e.node
            && args.is_empty()
        {
            return self.call(callee, inner);
        }
        if let ExprKind::MemberExpression { .. } = &e.node {
            let (o, k) = self.target(e)?;
            let values = self.args(args)?;
            if let Some(c) = self.class(o)
                && let Some(p) = c.methods.get(&k)
            {
                return self.invoke(Some(o), &k, p, args, values);
            }
            if let Some(h) = self.rt.object_member(o, &k).object_handle()
                && self.rt.array_elements(h).is_some()
            {
                let (h, i) = self.index(h, &values)?;
                return self.rt.resolve_object_member(h, &i);
            }
            return self.rt.call_object_method(o, &k, values);
        }
        let ExprKind::Ident(name) = &e.node else {
            return Err(error("invalid call target"));
        };
        let key = name.to_lowercase();
        let values = self.args(args)?;
        if let Some(o) = self.receiver
            && let Some(c) = self.class(o)
            && let Some(p) = c.methods.get(&key)
        {
            return self.invoke(Some(o), &key, p, args, values);
        }
        if let Some(p) = self.rt.host().scripts.vb.procedures.get(&key).cloned() {
            return self.invoke(None, &key, &p, args, values);
        }
        if let Ok(owner) = self.scope(&key)
            && let Some(h) = self.rt.object_member(owner, &key).object_handle()
        {
            if let Some(class) = self.class(h)
                && let Some(name) = &class.default
                && let Some(proc) = class.methods.get(name)
            {
                return self.invoke(Some(h), name, proc, args, values);
            }
            if values.is_empty() {
                return Ok(V::Object(h));
            }
            if self.rt.has_object_member(h, "__ole_entries") {
                return self.rt.call_object_method(h, "Item", values);
            }
            let (h, k) = self.index(h, &values)?;
            return self.rt.resolve_object_member(h, &k);
        }
        self.builtin(&key, values)
    }

    fn invoke(
        &mut self,
        receiver: Option<H>,
        key: &str,
        p: &Stmt,
        args: &[Option<Expr>],
        values: Vec<V>,
    ) -> Result<V> {
        let (params, body) = match &p.node {
            StmtKind::Function {
                parameters, body, ..
            }
            | StmtKind::Sub {
                parameters, body, ..
            } => (parameters, body),
            _ => return Err(error("invalid procedure")),
        };
        if params.len() != args.len() {
            return Err(error(format!("wrong argument count for {key}")));
        }
        if self.rt.host().scripts.vb.frames.len() >= 48 {
            return Err(error("call depth limit"));
        }
        let h = self.rt.alloc_ordinary_object();
        self.rt.set_object_member(h, key, V::Void);
        let mut refs = Vec::new();
        for ((param, v), expr) in params.iter().zip(values).zip(args) {
            let k = param.name().to_lowercase();
            self.rt.set_object_member(h, &k, v);
            if matches!(param, Argument::ByRef(_))
                && let Some(arg) = expr
                && matches!(arg.node, ExprKind::Ident(_))
            {
                refs.push((k, self.target(arg)?));
            }
        }
        let saved = (self.local, self.with, self.resume, self.receiver);
        self.receiver = receiver;
        self.rt.host_mut().scripts.vb.frames.push(h);
        if let Some(o) = receiver {
            self.rt.set_object_member(h, "me", V::Object(o));
        }
        self.local = h;
        self.with = None;
        self.resume = false;
        let flow = self.block(body);
        (self.local, self.with, self.resume, self.receiver) = saved;
        self.rt.host_mut().scripts.vb.frames.pop();
        flow?;
        for (k, (o, n)) in refs {
            let val = self.rt.object_member(h, &k);
            self.rt.put_object_member(o, &n, val)?
        }
        Ok(self.rt.object_member(h, key))
    }
    fn builtin(&mut self, k: &str, a: Vec<V>) -> Result<V> {
        let get = |i: usize| {
            a.get(i)
                .ok_or_else(|| error(format!("missing argument in {k}")))
        };
        let strval = |i| get(i)?.to_tjs_string();
        let int = |i| get(i)?.to_integer();
        let count = |i| usize::try_from(int(i)?).map_err(error);
        Ok(match k {
            "date" | "time" | "now" | "timer" | "datevalue" | "timevalue" | "cdate" | "isdate"
            | "timeserial" | "dateserial" | "dateadd" | "datediff" | "datepart"
            | "formatdatetime" | "year" | "month" | "day" | "hour" | "minute" | "second"
            | "weekday" => calendar::builtin(k, &a)?,
            "len" => V::Integer(strval(0)?.encode_utf16().count() as i64),
            "cstr" => V::String(strval(0)?),
            "cint" | "clng" => V::Integer(get(0)?.to_real()?.round_ties_even() as i64),
            "cdbl" | "csng" => V::Real(get(0)?.to_real()?),
            "cbool" => boolean(get(0)?.is_truthy()),
            "int" => V::Integer(get(0)?.to_real()?.floor() as i64),
            "fix" => V::Integer(int(0)?),
            "abs" => V::Real(get(0)?.to_real()?.abs()),
            "sqr" => V::Real(get(0)?.to_real()?.sqrt()),
            "hex" => V::String(format!("{:X}", int(0)?)),
            "asc" | "ascw" => get(0)?.char_code_of()?,
            "chr" | "chrw" => get(0)?.char_from_code()?,
            "lcase" => V::String(strval(0)?.to_lowercase()),
            "ucase" => V::String(strval(0)?.to_uppercase()),
            "trim" => V::String(strval(0)?.trim().to_owned()),
            "ltrim" => V::String(strval(0)?.trim_start().to_owned()),
            "rtrim" => V::String(strval(0)?.trim_end().to_owned()),
            "left" | "right" | "mid" => {
                let s: Vec<_> = strval(0)?.encode_utf16().collect();
                let n = count(1)?;
                let (start, size) = match k {
                    "left" => (0, n),
                    "right" => (s.len().saturating_sub(n), n),
                    _ => (
                        n.checked_sub(1).ok_or_else(|| error("invalid start"))?,
                        if a.len() >= 3 { count(2)? } else { s.len() },
                    ),
                };
                V::String(String::from_utf16_lossy(
                    &s[start.min(s.len())..start.saturating_add(size).min(s.len())],
                ))
            }
            "instr" => {
                let (start, i) = if a.len() >= 3 {
                    (count(0)?.saturating_sub(1), 1)
                } else {
                    (0, 0)
                };
                let mut s = String::from_utf16_lossy(
                    &strval(i)?.encode_utf16().skip(start).collect::<Vec<_>>(),
                );
                let mut pat = strval(i + 1)?;
                if a.len() > 3 && int(3)? == 1 {
                    s = s.to_lowercase();
                    pat = pat.to_lowercase()
                }
                V::Integer(
                    s.find(&pat)
                        .map_or(0, |n| (start + s[..n].encode_utf16().count() + 1) as i64),
                )
            }
            "array" => V::Object(self.rt.alloc_array_object(a)),
            "lbound" | "ubound" | "join" => {
                let items = self
                    .rt
                    .array_elements(obj(get(0)?.clone())?)
                    .ok_or_else(|| error("expected array"))?;
                match k {
                    "ubound" => V::Integer(items.len() as i64 - 1),
                    "lbound" => V::Integer(0),
                    _ => {
                        let sep = if a.len() > 1 { strval(1)? } else { " ".into() };
                        let mut out = String::new();
                        for (i, v) in items.iter().enumerate() {
                            if i != 0 {
                                out.push_str(&sep)
                            }
                            out.push_str(&v.to_tjs_string()?);
                            if out.len() > 16 << 20 {
                                return Err(error("string too long"));
                            }
                        }
                        V::String(out)
                    }
                }
            }
            "isarray" => boolean(
                get(0)?
                    .object_handle()
                    .is_some_and(|h| self.rt.array_elements(h).is_some()),
            ),
            "isobject" => boolean(get(0)?.object_handle().is_some()),
            "isempty" => boolean(matches!(get(0)?, V::Void)),
            "isnull" => boolean(matches!(get(0)?, V::Null)),

            "createobject" => {
                let h = self.rt.alloc_ordinary_object();
                let prog = strval(0)?;
                if !crate::ole::bind(self.rt, h, &prog)? {
                    return Err(error(format!("unsupported ProgID {prog}")));
                }
                V::Object(h)
            }
            "msgbox" => {
                let h = obj(self.rt.global_member("System"))?;
                self.rt
                    .call_object_method(h, "inform", vec![get(0)?.clone()])?;
                V::Integer(1)
            }
            _ => return intrinsics::builtin(self.rt, k, a),
        })
    }
    fn array(&mut self, bounds: &[usize], old: Option<H>) -> Result<V> {
        let mut elements = Vec::new();
        if let Some((first, rest)) = bounds.split_first() {
            if bounds.len() > 8 || *first >= 65536 {
                return Err(error("array size limit"));
            }
            self.remaining = self
                .remaining
                .checked_sub(first + 1)
                .ok_or_else(|| error("allocation limit"))?;
            for i in 0..=*first {
                let prev = old
                    .and_then(|h| self.rt.array_elements(h))
                    .and_then(|a| a.get(i))
                    .cloned()
                    .unwrap_or_default();
                elements.push(if rest.is_empty() {
                    prev
                } else {
                    self.array(rest, prev.object_handle())?
                });
            }
        }
        Ok(V::Object(self.rt.alloc_array_object(elements)))
    }
    fn declare(&mut self, vars: &[VarDecl]) -> Result<()> {
        for d in vars {
            let v = if let Some(b) = &d.bounds {
                self.array(b, None)?
            } else {
                V::Void
            };
            self.rt
                .set_object_member(self.local, d.name.to_lowercase(), v);
        }
        Ok(())
    }
    fn constants(&mut self, vars: &[(Name, Lit)]) -> Result<()> {
        for (k, v) in vars {
            self.rt
                .set_object_member(self.local, k.to_lowercase(), literal(v)?);
        }
        Ok(())
    }
    fn check(&mut self, c: &DoLoopCondition) -> Result<bool> {
        match c {
            DoLoopCondition::While(e) => Ok(self.eval(e)?.is_truthy()),
            DoLoopCondition::Until(e) => Ok(!self.eval(e)?.is_truthy()),
        }
    }
    fn block(&mut self, body: &[Stmt]) -> Result<Flow> {
        self.step()?;
        for s in body {
            match self.statement(s) {
                Ok(Flow::Next) => (),
                Err(e) if self.resume && self.remaining > 0 => {
                    intrinsics::record(self.rt, self.global, e)
                }
                other => return other,
            }
        }
        Ok(Flow::Next)
    }
    fn statement(&mut self, s: &Stmt) -> Result<Flow> {
        use StmtKind::*;
        self.step()?;
        match &s.node {
            Dim { vars } => self.declare(vars)?,
            Const(v) => self.constants(v)?,
            ReDim { preserve, vars } => {
                for d in vars {
                    let k = d.name.to_lowercase();
                    let h = self.scope(&k)?;
                    let old = if *preserve {
                        self.rt.object_member(h, &k).object_handle()
                    } else {
                        None
                    };
                    let dims = d
                        .bounds
                        .iter()
                        .map(|e| usize::try_from(self.eval(e)?.to_integer()?).map_err(error))
                        .collect::<Result<Vec<_>>>()?;
                    let a = self.array(&dims, old)?;
                    self.rt.set_object_member(h, k, a);
                }
            }
            Set { var, rhs } => {
                let val = match rhs {
                    SetRhs::Nothing => V::Null,
                    SetRhs::Expr(e) => self.eval(e)?,
                };
                self.assign(&var.0, val, true)?;
            }
            Assignment { full_ident, value } => {
                let v = self.eval(value)?;
                self.assign(&full_ident.0, v, false)?;
            }
            IfStmt {
                condition,
                body,
                elseif_statements,
                else_stmt,
            } => {
                if self.eval(condition)?.is_truthy() {
                    return self.block(body);
                }
                for (cond, then) in elseif_statements {
                    if self.eval(cond)?.is_truthy() {
                        return self.block(then);
                    }
                }
                if let Some(no) = else_stmt {
                    return self.block(no);
                }
            }
            SelectCase {
                test_expr,
                cases,
                else_stmt,
            } => {
                let value = self.eval(test_expr)?;
                for c in cases {
                    for t in &c.tests {
                        if value.normal_eq(&self.eval(t)?) {
                            return self.block(&c.body);
                        }
                    }
                }
                if let Some(no) = else_stmt {
                    return self.block(no);
                }
            }
            With { object, body } => {
                let h = obj(self.eval(&object.0)?)?;
                let old = self.with.replace(h);
                let r = self.block(body);
                self.with = old;
                return r;
            }
            ForStmt {
                counter,
                start,
                end,
                step,
                body,
            } => {
                let mut n = self.eval(start)?;
                let limit = self.eval(end)?.to_real()?;
                let delta = if let Some(e) = step {
                    self.eval(e)?
                } else {
                    V::Integer(1)
                };
                let k = counter.to_lowercase();
                let h = self.scope(&k)?;
                loop {
                    self.rt.set_object_member(h, &k, n.clone());
                    if if delta.to_real()? < 0. {
                        n.to_real()? < limit
                    } else {
                        n.to_real()? > limit
                    } {
                        break;
                    }
                    match self.block(body)? {
                        Flow::Next => (),
                        Flow::BreakFor => break,
                        f => return Ok(f),
                    }
                    n = self.rt.object_member(h, &k).add(&delta)?;
                }
            }
            ForEachStmt {
                element,
                group,
                body,
            } => {
                let h = obj(self.eval(group)?)?;
                let h = if self.rt.has_object_member(h, "__ole_entries") {
                    obj(self.rt.call_object_method(h, "Keys", vec![])?)?
                } else {
                    h
                };
                let vars = self
                    .rt
                    .array_elements(h)
                    .map(|a| a.to_vec())
                    .unwrap_or_else(|| {
                        self.rt
                            .object_members(h)
                            .into_iter()
                            .map(|(k, _)| V::String(k))
                            .collect()
                    });
                let key = element.to_lowercase();
                let owner = self.scope(&key)?;
                for v in vars {
                    self.rt.set_object_member(owner, &key, v);
                    match self.block(body)? {
                        Flow::Next => (),
                        Flow::BreakFor => break,
                        f => return Ok(f),
                    }
                }
            }
            WhileStmt { condition, body } => {
                while self.eval(condition)?.is_truthy() {
                    match self.block(body)? {
                        Flow::Next => (),
                        Flow::BreakDo => break,
                        f => return Ok(f),
                    }
                }
            }
            DoLoop { check, body } => loop {
                if let DoLoopCheck::Pre(c) = check
                    && !self.check(c)?
                {
                    break;
                }
                match self.block(body)? {
                    Flow::Next => (),
                    Flow::BreakDo => break,
                    f => return Ok(f),
                }
                if let DoLoopCheck::Post(c) = check
                    && !self.check(c)?
                {
                    break;
                }
            },
            SubCall { fn_name, args } => {
                self.call(&fn_name.0, args)?;
            }
            Call(f) => {
                self.call(&f.0, &[])?;
            }
            OnError { error_clause } => {
                self.resume = matches!(error_clause, ErrorClause::ResumeNext);
                let h = intrinsics::err_object(self.rt, self.global);
                self.rt.call_object_method(h, "Clear", vec![])?;
            }
            ExitFunction | ExitProperty | ExitSub | Stop => return Ok(Flow::Return),
            ExitFor => return Ok(Flow::BreakFor),
            ExitDo => return Ok(Flow::BreakDo),
            Sub { .. } | Function { .. } => (),
        }
        Ok(Flow::Next)
    }
    fn execute(&mut self, src: &str) -> Result<V> {
        let items = match Parser::new(src).file() {
            Ok(items) => items,
            Err(original) => {
                let input = format!("vbsretval = {src}");
                if let Ok(items) = Parser::new(&input).file()
                    && let [item] = items.as_slice()
                    && let ItemKind::Statement(s) = &item.node
                    && let StmtKind::Assignment { value, .. } = &s.node
                {
                    return self.eval(value);
                }
                return Err(error(original));
            }
        };
        for i in &items {
            match &i.node {
                ItemKind::Statement(s) => {
                    if let StmtKind::Sub { name, .. } | StmtKind::Function { name, .. } = &s.node {
                        self.rt
                            .host_mut()
                            .scripts
                            .vb
                            .procedures
                            .insert(name.to_lowercase(), Rc::new(s.clone()));
                    }
                }
                ItemKind::OptionExplicit => self.rt.host_mut().scripts.vb.explicit = true,
                ItemKind::Class {
                    name,
                    members,
                    dims,
                    member_accessors,
                    methods,
                } => {
                    let mut c = Class::default();
                    for fields in dims {
                        c.fields.extend(fields.iter().cloned())
                    }
                    for fields in members {
                        c.fields.extend(fields.properties.iter().cloned())
                    }
                    for s in methods {
                        if let StmtKind::Sub { name, .. } | StmtKind::Function { name, .. } =
                            &s.node
                        {
                            if matches!(&s.node, StmtKind::Function { default: true, .. }) {
                                c.default = Some(name.to_lowercase());
                            }
                            c.methods.insert(name.to_lowercase(), Rc::new(s.clone()));
                        }
                    }
                    for a in member_accessors {
                        if matches!(a.visibility, PropertyVisibility::Public { default: true }) {
                            c.default = Some(a.name.to_lowercase());
                        }
                        let parameters = a
                            .args
                            .iter()
                            .map(|(n, ty)| match ty {
                                ArgumentType::ByVal => Argument::ByVal(n.clone()),
                                ArgumentType::ByRef => Argument::ByRef(n.clone()),
                            })
                            .collect();
                        let proc = StmtKind::Function {
                            visibility: Visibility::Default,
                            default: false,
                            name: a.name.clone(),
                            parameters,
                            body: a.body.clone(),
                        };
                        let table = match a.property_type {
                            PropertyType::Get => &mut c.methods,
                            PropertyType::Let => &mut c.setters,
                            PropertyType::Set => &mut c.object_setters,
                        };
                        table.insert(a.name.to_lowercase(), Rc::new(proc.into()));
                    }
                    self.rt
                        .host_mut()
                        .scripts
                        .vb
                        .classes
                        .insert(name.to_lowercase(), Rc::new(c));
                }
                _ => (),
            }
        }
        for i in items {
            match i.node {
                ItemKind::Statement(s) => {
                    if self.block(std::slice::from_ref(&s))? != Flow::Next {
                        break;
                    }
                }
                ItemKind::Const { values, .. } => self.constants(&values)?,
                ItemKind::Variable { vars, .. } => self.declare(&vars)?,
                _ => (),
            }
        }
        Ok(V::Void)
    }
}
pub(crate) fn run(rt: &mut Rt, src: &str) -> Result<V> {
    if rt.host().scripts.vb.running || src.len() > 1024 * 1024 {
        return Err(error("script size or reentry limit"));
    }
    let global = if let Some(h) = rt.host().scripts.vb.globals {
        h
    } else {
        let h = rt.alloc_ordinary_object();
        rt.host_mut().scripts.vb.globals = Some(h);
        h
    };
    rt.host_mut().scripts.vb.running = true;
    let result = Vm {
        rt,
        local: global,
        receiver: None,
        global,
        with: None,
        remaining: 1_000_000,
        resume: false,
        depth: 0,
    }
    .execute(src);
    rt.host_mut().scripts.vb.running = false;
    result
}
