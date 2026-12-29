// SPDX-License-Identifier: MPL-2.0
//! Code generator from the parser's AST to mruby 4.1 instructions. Register discipline,
//! call layouts, catch tables and loop handling follow mruby-compiler's `codegen.c`
//! (4.1.0-rc, MIT); the peephole optimizations are left out. Ruby 1.8/1.9 differences
//! are decided here from [`Dialect`].

use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

use lib_ruby_parser::nodes::*;
use lib_ruby_parser::Node;

use super::dump::IrepOut;
use super::scope::{collect, flip_flop_name, Collector, Local};
use super::CompileError;
use crate::opcode::Op;
use crate::rite::{CatchType, Pool};
use crate::vm::Dialect;

type R<T> = Result<T, CompileError>;

const CALL_MAXARGS: i32 = 15;
const GEN_LIT_ARY_MAX: i32 = 64;
const GEN_VAL_STACK_MAX: usize = 99;
const NO_JUMP: usize = usize::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Top,
    Class,
    Def,
    Block,
    For,
}

impl Kind {
    fn hard(self) -> bool {
        matches!(self, Kind::Top | Kind::Class | Kind::Def)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LoopKind {
    Normal,
    Block,
    For,
    Begin,
    Rescue,
}

struct LoopInfo {
    kind: LoopKind,
    /// `next` (and `retry`) destination.
    pc0: usize,
    /// `redo` destination.
    pc1: usize,
    /// Pending `break` jumps.
    breaks: Vec<usize>,
    /// Register that receives a `break` value, or `None` when the value is unused.
    reg: Option<usize>,
}

struct Scope {
    kind: Kind,
    lv: Vec<Local>,
    start: usize,
    iseq: Vec<u8>,
    lines: Vec<u16>,
    pool: Vec<Pool>,
    syms: Vec<Vec<u8>>,
    reps: Vec<IrepOut>,
    catch: Vec<(CatchType, u32, u32, u32)>,
    sp: usize,
    nregs: usize,
    nlocals: usize,
    ainfo: u16,
    mscope: bool,
    loops: Vec<LoopInfo>,
}

enum Var {
    Local(usize),
    Up(usize, usize),
}

/// The block of a call: a literal `{ }`/`do end` or `&expr`.
#[derive(Clone, Copy)]
enum BlockArg<'a> {
    Literal(&'a Node),
    Pass(&'a BlockPass),
}

pub(super) struct Gen<'s> {
    pub src: &'s [u8],
    pub line_starts: Vec<usize>,
    pub base_line: u32,
    pub filename: Vec<u8>,
    pub dialect: Dialect,
    pub eval_scopes: &'s [Vec<Vec<u8>>],
    scopes: Vec<Scope>,
    lineno: u16,
    finished: Option<IrepOut>,
}

fn err<T>(line: u32, message: impl Into<String>) -> R<T> {
    Err(CompileError { line, message: message.into() })
}

fn is_setter(name: &str) -> bool {
    name.ends_with('=') && !matches!(name, "==" | "!=" | "<=" | ">=" | "===" | "=~") && name != "[]="
}

impl<'s> Gen<'s> {
    pub fn new(src: &'s [u8], filename: &[u8], base_line: u32, dialect: Dialect, eval_scopes: &'s [Vec<Vec<u8>>]) -> Self {
        let mut line_starts = vec![0];
        for (i, b) in src.iter().enumerate() {
            if *b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Gen { src, line_starts, base_line, filename: filename.to_vec(), dialect, eval_scopes, scopes: Vec::new(), lineno: 1, finished: None }
    }

    fn line_of(&self, offset: usize) -> u32 {
        let l = self.line_starts.partition_point(|s| *s <= offset) as u32;
        l + self.base_line.saturating_sub(1)
    }

    fn err<T>(&self, message: impl Into<String>) -> R<T> {
        err(self.lineno as u32, message)
    }

    // ---- scope state -------------------------------------------------------------------

    fn s(&mut self) -> &mut Scope {
        self.scopes.last_mut().expect("scope")
    }
    fn sr(&self) -> &Scope {
        self.scopes.last().expect("scope")
    }
    fn pc(&self) -> usize {
        self.sr().iseq.len()
    }
    fn cursp(&self) -> usize {
        self.sr().sp
    }
    fn push(&mut self) -> R<()> {
        self.push_n(1)
    }
    fn push_n(&mut self, n: usize) -> R<()> {
        let s = self.s();
        s.sp += n;
        if s.sp >= 0xffff {
            return err(0, "too complex expression");
        }
        if s.sp > s.nregs {
            s.nregs = s.sp;
        }
        Ok(())
    }
    fn pop(&mut self) {
        self.pop_n(1)
    }
    fn pop_n(&mut self, n: usize) {
        let s = self.s();
        s.sp = s.sp.saturating_sub(n);
    }
    /// Makes room for `n` registers above the stack top without claiming them.
    fn touch(&mut self, n: usize) -> R<()> {
        self.push_n(n)?;
        self.pop_n(n);
        Ok(())
    }
    fn set_sp(&mut self, sp: usize) {
        self.s().sp = sp;
    }

    // ---- emission ----------------------------------------------------------------------

    fn b(&mut self, v: u8) {
        let line = self.lineno;
        let s = self.s();
        s.iseq.push(v);
        s.lines.push(line);
    }
    fn w16(&mut self, v: u16) {
        self.b((v >> 8) as u8);
        self.b(v as u8);
    }
    fn op0(&mut self, op: Op) {
        self.b(op as u8);
    }
    fn op1(&mut self, op: Op, a: usize) {
        if a > 0xff {
            self.b(Op::Ext1 as u8);
            self.b(op as u8);
            self.w16(a as u16);
        } else {
            self.b(op as u8);
            self.b(a as u8);
        }
    }
    fn op2(&mut self, op: Op, a: usize, b: usize) {
        match (a > 0xff, b > 0xff) {
            (true, true) => {
                self.b(Op::Ext3 as u8);
                self.b(op as u8);
                self.w16(a as u16);
                self.w16(b as u16);
            }
            (false, true) => {
                self.b(Op::Ext2 as u8);
                self.b(op as u8);
                self.b(a as u8);
                self.w16(b as u16);
            }
            (true, false) => {
                self.b(Op::Ext1 as u8);
                self.b(op as u8);
                self.w16(a as u16);
                self.b(b as u8);
            }
            (false, false) => {
                self.b(op as u8);
                self.b(a as u8);
                self.b(b as u8);
            }
        }
    }
    fn op3(&mut self, op: Op, a: usize, b: usize, c: usize) -> R<()> {
        if c > 0xff {
            return self.err("operand out of range");
        }
        self.op2(op, a, b);
        self.b(c as u8);
        Ok(())
    }
    fn op2s(&mut self, op: Op, a: usize, b: u16) {
        self.op1(op, a);
        self.w16(b);
    }
    fn op2ss(&mut self, op: Op, a: usize, b: u32) {
        self.op1(op, a);
        self.w16((b >> 16) as u16);
        self.w16(b as u16);
    }
    fn opw(&mut self, op: Op, a: u32) {
        self.b(op as u8);
        self.b((a >> 16) as u8);
        self.b((a >> 8) as u8);
        self.b(a as u8);
    }

    /// Unconditional jump with its offset left to [`Gen::dispatch`]; returns the patch site.
    fn jmp(&mut self, op: Op) -> usize {
        self.op0(op);
        let pos = self.pc();
        self.w16(0);
        pos
    }
    fn jmp2(&mut self, op: Op, a: usize) -> usize {
        self.op1(op, a);
        let pos = self.pc();
        self.w16(0);
        pos
    }
    fn jmp_to(&mut self, op: Op, target: usize) -> R<()> {
        self.op0(op);
        let pos = self.pc();
        self.w16(self.offset(pos, target)?);
        Ok(())
    }
    fn offset(&self, pos: usize, target: usize) -> R<u16> {
        let off = target as i64 - (pos as i64 + 2);
        if off > i16::MAX as i64 || off < i16::MIN as i64 {
            return self.err("too big jump offset");
        }
        Ok(off as i16 as u16)
    }
    fn dispatch(&mut self, pos: usize) -> R<()> {
        if pos == NO_JUMP {
            return Ok(());
        }
        let target = self.pc();
        let off = self.offset(pos, target)?;
        let s = self.s();
        s.iseq[pos] = (off >> 8) as u8;
        s.iseq[pos + 1] = off as u8;
        Ok(())
    }
    fn dispatch_all(&mut self, list: Vec<usize>) -> R<()> {
        for p in list {
            self.dispatch(p)?;
        }
        Ok(())
    }

    fn gen_int(&mut self, dst: usize, i: i64) {
        if i < 0 {
            if i == -1 {
                self.op1(Op::LoadiM1, dst);
            } else if i >= -0xff {
                self.op2(Op::Loadineg, dst, (-i) as usize);
            } else if i >= i16::MIN as i64 {
                self.op2s(Op::Loadi16, dst, i as i16 as u16);
            } else if i >= i32::MIN as i64 {
                self.op2ss(Op::Loadi32, dst, i as i32 as u32);
            } else {
                let idx = self.lit(Pool::Int(i));
                self.op2(Op::Loadl, dst, idx);
            }
        } else if i < 8 {
            let op = Op::from_u8(Op::Loadi0 as u8 + i as u8).expect("loadi");
            self.op1(op, dst);
        } else if i <= 0xff {
            self.op2(Op::Loadi8, dst, i as usize);
        } else if i <= i16::MAX as i64 {
            self.op2s(Op::Loadi16, dst, i as u16);
        } else if i <= i32::MAX as i64 {
            self.op2ss(Op::Loadi32, dst, i as u32);
        } else {
            let idx = self.lit(Pool::Int(i));
            self.op2(Op::Loadl, dst, idx);
        }
    }

    fn mov(&mut self, dst: usize, src: usize) {
        if dst != src {
            self.op2(Op::Move, dst, src);
        }
    }

    fn lit(&mut self, p: Pool) -> usize {
        let s = self.s();
        if let Some(i) = s.pool.iter().position(|q| match (q, &p) {
            (Pool::Float(a), Pool::Float(b)) => a.to_bits() == b.to_bits(),
            _ => *q == p,
        }) {
            return i;
        }
        s.pool.push(p);
        s.pool.len() - 1
    }
    fn str_lit(&mut self, b: &[u8]) -> usize {
        self.lit(Pool::Str(b.to_vec()))
    }
    fn sym(&mut self, name: &[u8]) -> usize {
        let s = self.s();
        if let Some(i) = s.syms.iter().position(|q| q == name) {
            return i;
        }
        s.syms.push(name.to_vec());
        s.syms.len() - 1
    }
    fn raise_error(&mut self, msg: &str) {
        let idx = self.str_lit(msg.as_bytes());
        self.op1(Op::Err, idx);
    }
    fn catch_new(&mut self) -> usize {
        let s = self.s();
        s.catch.push((CatchType::Rescue, 0, 0, 0));
        s.catch.len() - 1
    }
    fn catch_set(&mut self, ent: usize, kind: CatchType, begin: usize, end: usize, target: usize) {
        self.s().catch[ent] = (kind, begin as u32, end as u32, target as u32);
    }

    // ---- variables ---------------------------------------------------------------------

    fn lv_idx(&self, name: &[u8]) -> Option<usize> {
        self.sr().lv.iter().position(|l| l.name == name).map(|i| i + 1)
    }

    /// Whether `name` is reachable from a scope being created at depth `self.scopes.len()`
    /// that starts at `start` (used while collecting that scope's own locals).
    fn visible_from_new(&self, name: &[u8], start: usize, kind: Kind) -> bool {
        if kind.hard() {
            return self.scopes.is_empty() && self.eval_scopes.iter().any(|s| s.iter().any(|n| n == name));
        }
        self.search_up(name, self.scopes.len(), start).is_some()
    }

    /// Searches the scopes below index `from` (exclusive), as seen from a child scope that
    /// starts at `filter`. Returns `(register, depth)` with depth 0 for `scopes[from - 1]`.
    fn search_up(&self, name: &[u8], from: usize, mut filter: usize) -> Option<(usize, usize)> {
        let mut depth = 0;
        let mut k = from;
        while k > 0 {
            k -= 1;
            let sc = &self.scopes[k];
            if let Some(i) = sc.lv.iter().position(|l| l.name == name && l.at < filter) {
                return Some((i + 1, depth));
            }
            depth += 1;
            if sc.kind != Kind::For {
                filter = sc.start;
            }
            if sc.kind.hard() {
                if k == 0 && sc.kind == Kind::Top {
                    break;
                }
                return None;
            }
        }
        // Past the outermost scope: the frames an `eval` string was compiled for.
        for (si, scope) in self.eval_scopes.iter().enumerate() {
            if let Some(i) = scope.iter().position(|n| n == name) {
                return Some((i + 1, depth + si));
            }
        }
        None
    }

    fn resolve(&self, name: &[u8]) -> R<Var> {
        if let Some(i) = self.lv_idx(name) {
            return Ok(Var::Local(i));
        }
        let cur = self.sr();
        if cur.kind.hard() && !(cur.kind == Kind::Top && self.scopes.len() == 1) {
            return self.err(format!("can't find local variable {}", String::from_utf8_lossy(name)));
        }
        let filter = if cur.kind == Kind::For { usize::MAX } else { cur.start };
        let n = self.scopes.len() - 1;
        let found = if cur.kind.hard() {
            // the top-level scope of an eval string: only the caller's frames remain
            self.eval_scopes.iter().enumerate().find_map(|(si, s)| s.iter().position(|x| x == name).map(|i| (i + 1, si)))
        } else {
            self.search_up(name, n, filter)
        };
        match found {
            Some((idx, depth)) => Ok(Var::Up(idx, depth)),
            None => self.err(format!("can't find local variable {}", String::from_utf8_lossy(name))),
        }
    }

    fn gen_lvar(&mut self, name: &[u8]) -> R<()> {
        let sp = self.cursp();
        match self.resolve(name)? {
            Var::Local(i) => self.mov(sp, i),
            Var::Up(i, d) => self.op3(Op::Getupvar, sp, i, d)?,
        }
        self.push()
    }

    fn assign_lvar(&mut self, name: &[u8], sp: usize) -> R<()> {
        match self.resolve(name)? {
            Var::Local(i) => self.mov(i, sp),
            Var::Up(i, d) => self.op3(Op::Setupvar, sp, i, d)?,
        }
        Ok(())
    }

    // ---- scopes ------------------------------------------------------------------------

    fn open(&mut self, kind: Kind, lv: Vec<Local>, start: usize) {
        let nlocals = lv.len() + 1;
        self.scopes.push(Scope {
            kind,
            lv,
            start,
            iseq: Vec::new(),
            lines: Vec::new(),
            pool: Vec::new(),
            syms: Vec::new(),
            reps: Vec::new(),
            catch: Vec::new(),
            sp: nlocals,
            nregs: nlocals,
            nlocals,
            ainfo: 0,
            mscope: false,
            loops: Vec::new(),
        });
    }

    /// Closes the current scope and returns its irep, or adds it to the parent and returns
    /// the child index.
    fn close(&mut self) -> R<Option<usize>> {
        let s = self.scopes.pop().expect("scope");
        if s.nlocals > 0xff {
            return err(self.lineno as u32, "too many local variables");
        }
        let mut lines = Vec::new();
        for (pc, l) in s.lines.iter().enumerate() {
            if lines.last().map(|(_, x)| x) != Some(l) {
                lines.push((pc as u32, *l));
            }
        }
        let irep = IrepOut {
            nlocals: s.nlocals as u16,
            nregs: s.nregs.max(s.nlocals) as u16,
            iseq: s.iseq,
            catch: s.catch,
            pool: s.pool,
            syms: s.syms,
            reps: s.reps,
            lv: s.lv.into_iter().map(|l| if l.name.starts_with(b"\0") { Vec::new() } else { l.name }).collect(),
            lines,
        };
        match self.scopes.last_mut() {
            Some(p) => {
                p.reps.push(irep);
                Ok(Some(p.reps.len() - 1))
            }
            None => {
                self.finished = Some(irep);
                Ok(None)
            }
        }
    }

    fn collect_locals(&self, body: Option<&Node>, start: usize, kind: Kind, mut lv: Vec<Local>) -> Vec<Local> {
        let visible = |n: &[u8]| self.visible_from_new(n, start, kind);
        let mut c = Collector { out: core::mem::take(&mut lv), hard: kind.hard(), start, visible: &visible };
        collect(body, &mut c);
        c.out
    }

    pub fn program(&mut self, ast: Option<&Node>) -> R<IrepOut> {
        let lv = self.collect_locals(ast, 0, Kind::Top, Vec::new());
        self.open(Kind::Top, lv, 0);
        self.gen_opt(ast, true)?;
        let sp = self.cursp() - 1;
        self.gen_return(Op::Return, sp);
        self.op0(Op::Stop);
        self.close()?;
        Ok(self.finished.take().expect("program"))
    }

    fn gen_return(&mut self, op: Op, src: usize) {
        self.op1(op, src);
    }

    fn loop_push(&mut self, kind: LoopKind) -> &mut LoopInfo {
        let reg = Some(self.cursp());
        let s = self.s();
        s.loops.push(LoopInfo { kind, pc0: 0, pc1: 0, breaks: Vec::new(), reg });
        s.loops.last_mut().expect("loop")
    }
    fn loop_top(&mut self) -> &mut LoopInfo {
        self.s().loops.last_mut().expect("loop")
    }
    fn loop_pop(&mut self, val: bool) -> R<()> {
        if val {
            let sp = self.cursp();
            self.op1(Op::Loadnil, sp);
        }
        let l = self.s().loops.pop().expect("loop");
        self.dispatch_all(l.breaks)?;
        if val {
            self.push()?;
        }
        Ok(())
    }

    // ---- statements --------------------------------------------------------------------

    fn gen_opt(&mut self, node: Option<&Node>, val: bool) -> R<()> {
        match node {
            Some(n) => self.expr(n, val),
            None => {
                if val {
                    let sp = self.cursp();
                    self.op1(Op::Loadnil, sp);
                    self.push()?;
                }
                Ok(())
            }
        }
    }

    fn gen_stmts(&mut self, list: &[Node], val: bool) -> R<()> {
        if list.is_empty() {
            return self.gen_opt(None, val);
        }
        let last = list.len() - 1;
        for (i, n) in list.iter().enumerate() {
            self.expr(n, i == last && val)?;
        }
        Ok(())
    }

    fn nil_value(&mut self, val: bool) -> R<()> {
        self.gen_opt(None, val)
    }

    pub(super) fn expr(&mut self, node: &Node, val: bool) -> R<()> {
        let line = self.line_of(node.expression().begin);
        self.lineno = line.min(u16::MAX as u32) as u16;
        match node {
            Node::Begin(n) => self.gen_stmts(&n.statements, val),
            Node::KwBegin(n) => self.gen_stmts(&n.statements, val),
            Node::Nil(_) | Node::EmptyElse(_) => self.nil_value(val),
            Node::True(_) => self.simple(Op::Loadtrue, val),
            Node::False(_) => self.simple(Op::Loadfalse, val),
            Node::Self_(_) => self.simple(Op::Loadself, val),
            Node::Int(n) => {
                if val {
                    self.gen_int_lit(&n.value)?;
                }
                Ok(())
            }
            Node::Float(n) => {
                if val {
                    let v: f64 = n.value.replace('_', "").parse().map_err(|_| CompileError { line: line, message: "bad float literal".into() })?;
                    let idx = self.lit(Pool::Float(v));
                    let sp = self.cursp();
                    self.op2(Op::Loadl, sp, idx);
                    self.push()?;
                }
                Ok(())
            }
            Node::Rational(n) => self.gen_numeric_ctor(b"Rational", &n.value, val),
            Node::Complex(n) => self.gen_numeric_ctor(b"Complex", &n.value, val),
            Node::Str(n) => self.gen_str(n, val),
            Node::Dstr(n) => self.gen_dstr(&n.parts, val),
            Node::Heredoc(n) => self.gen_dstr(&n.parts, val),
            Node::Xstr(n) => self.gen_xstr(&n.parts, val),
            Node::XHeredoc(n) => self.gen_xstr(&n.parts, val),
            Node::Sym(n) => {
                if val {
                    let idx = self.sym(n.name.as_raw());
                    let sp = self.cursp();
                    self.op2(Op::Loadsym, sp, idx);
                    self.push()?;
                }
                Ok(())
            }
            Node::Dsym(n) => {
                self.gen_dstr(&n.parts, val)?;
                if val {
                    self.pop();
                    let sp = self.cursp();
                    self.op1(Op::Intern, sp);
                    self.push()?;
                }
                Ok(())
            }
            Node::Regexp(n) => self.gen_regexp(n, val),
            Node::Array(n) => {
                let count = self.gen_values(&n.elements, val, 0)?;
                if val {
                    if count >= 0 {
                        self.pop_n(count as usize);
                        let sp = self.cursp();
                        self.op2(Op::Array, sp, count as usize);
                    }
                    self.push()?;
                }
                Ok(())
            }
            Node::Hash(n) => self.gen_hash_lit(&n.pairs, val),
            Node::Kwargs(n) => self.gen_hash_lit(&n.pairs, val),
            Node::Splat(n) => self.gen_opt(n.value.as_deref(), val),
            Node::Irange(n) => self.gen_range(n.left.as_deref(), n.right.as_deref(), Op::RangeInc, val),
            Node::Erange(n) => self.gen_range(n.left.as_deref(), n.right.as_deref(), Op::RangeExc, val),
            Node::Lvar(n) => {
                if val {
                    self.gen_lvar(n.name.as_bytes())?;
                }
                Ok(())
            }
            Node::Ivar(n) => self.getxv(Op::Getiv, n.name.as_bytes(), val),
            Node::Gvar(n) => self.getxv(Op::Getgv, n.name.as_bytes(), val),
            Node::Cvar(n) => self.getxv(Op::Getcv, n.name.as_bytes(), val),
            Node::BackRef(n) => {
                if val {
                    match n.name.as_str() {
                        "$&" => self.gen_match_ref(b"__group", 0)?,
                        "$`" => self.gen_match_ref(b"__pre_match", -1)?,
                        "$'" => self.gen_match_ref(b"__post_match", -1)?,
                        _ => self.gen_match_ref(b"__last_group", -1)?,
                    }
                }
                Ok(())
            }
            Node::NthRef(n) => {
                if val {
                    let num: i64 = n.name.trim_start_matches('$').parse().unwrap_or(0);
                    if num <= 0 {
                        self.simple(Op::Loadnil, true)?;
                    } else {
                        self.gen_match_ref(b"__group", num)?;
                    }
                }
                Ok(())
            }
            Node::Const(n) => {
                let idx = self.sym(n.name.as_bytes());
                match n.scope.as_deref() {
                    None => {
                        let sp = self.cursp();
                        self.op2(Op::Getconst, sp, idx);
                    }
                    Some(Node::Cbase(_)) => {
                        let sp = self.cursp();
                        self.op1(Op::Oclass, sp);
                        self.op2(Op::Getmcnst, sp, idx);
                    }
                    Some(scope) => {
                        self.expr(scope, true)?;
                        self.pop();
                        let sp = self.cursp();
                        self.op2(Op::Getmcnst, sp, idx);
                    }
                }
                if val {
                    self.push()?;
                }
                Ok(())
            }
            Node::Cbase(_) => {
                if val {
                    let sp = self.cursp();
                    self.op1(Op::Oclass, sp);
                    self.push()?;
                }
                Ok(())
            }
            Node::Lvasgn(_) | Node::Ivasgn(_) | Node::Gvasgn(_) | Node::Cvasgn(_) | Node::Casgn(_) => {
                self.gen_assign(node, None, val)
            }
            Node::Masgn(n) => self.gen_masgn(n, val),
            Node::OpAsgn(n) => self.gen_op_asgn(&n.recv, OpKind::Op(&n.operator), &n.value, val),
            Node::OrAsgn(n) => self.gen_op_asgn(&n.recv, OpKind::Or, &n.value, val),
            Node::AndAsgn(n) => self.gen_op_asgn(&n.recv, OpKind::And, &n.value, val),
            Node::And(n) => self.gen_andor(&n.lhs, &n.rhs, Op::Jmpnot, val),
            Node::Or(n) => self.gen_andor(&n.lhs, &n.rhs, Op::Jmpif, val),
            Node::If(n) => self.gen_if(&n.cond, n.if_true.as_deref(), n.if_false.as_deref(), val),
            Node::IfMod(n) => self.gen_if(&n.cond, n.if_true.as_deref(), n.if_false.as_deref(), val),
            Node::IfTernary(n) => self.gen_if(&n.cond, Some(&n.if_true), Some(&n.if_false), val),
            Node::While(n) => self.gen_while(&n.cond, n.body.as_deref(), false, false, val),
            Node::Until(n) => self.gen_while(&n.cond, n.body.as_deref(), true, false, val),
            Node::WhilePost(n) => self.gen_while(&n.cond, Some(&n.body), false, true, val),
            Node::UntilPost(n) => self.gen_while(&n.cond, Some(&n.body), true, true, val),
            Node::For(n) => self.gen_for(n, val),
            Node::Case(n) => self.gen_case(n, val),
            Node::Send(n) => {
                let recv = n.recv.as_deref();
                self.gen_call(recv, n.method_name.as_bytes(), &n.args, None, val, false)
            }
            Node::CSend(n) => self.gen_call(Some(&n.recv), n.method_name.as_bytes(), &n.args, None, val, true),
            Node::Index(n) => self.gen_call(Some(&n.recv), b"[]", &n.indexes, None, val, false),
            Node::IndexAsgn(n) => {
                let mut args: Vec<Node> = n.indexes.clone();
                if let Some(v) = &n.value {
                    args.push((**v).clone());
                }
                self.gen_call(Some(&n.recv), b"[]=", &args, None, val, false)
            }
            Node::Block(n) => self.gen_block_call(n.call.as_ref(), node, val),
            Node::Numblock(n) => self.gen_block_call(n.call.as_ref(), node, val),
            Node::Super(n) => self.gen_super(Some(&n.args), None, val),
            Node::ZSuper(_) => self.gen_super(None, None, val),
            Node::Yield(n) => self.gen_yield(&n.args, val),
            Node::Return(n) => {
                if n.args.is_empty() {
                    let sp = self.cursp();
                    self.op1(Op::Loadnil, sp);
                } else {
                    self.gen_retval(&n.args)?;
                }
                let sp = self.cursp();
                if self.sr().loops.is_empty() {
                    self.gen_return(Op::Return, sp);
                } else {
                    self.gen_return(Op::ReturnBlk, sp);
                }
                if val {
                    self.push()?;
                }
                Ok(())
            }
            Node::Break(n) => {
                self.gen_break(&n.args)?;
                if val {
                    self.push()?;
                }
                Ok(())
            }
            Node::Next(n) => {
                self.gen_next(&n.args)?;
                if val {
                    self.push()?;
                }
                Ok(())
            }
            Node::Redo(_) => {
                match self.sr().loops.iter().rev().find(|l| !matches!(l.kind, LoopKind::Begin | LoopKind::Rescue)).map(|l| l.pc1) {
                    Some(pc1) => self.jmp_to(Op::Jmpuw, pc1)?,
                    None => self.raise_error("unexpected redo"),
                }
                if val {
                    self.push()?;
                }
                Ok(())
            }
            Node::Retry(_) => {
                match self.sr().loops.iter().rev().find(|l| l.kind == LoopKind::Rescue).map(|l| l.pc0) {
                    Some(pc0) => self.jmp_to(Op::Jmpuw, pc0)?,
                    None => self.raise_error("unexpected retry"),
                }
                if val {
                    self.push()?;
                }
                Ok(())
            }
            Node::Rescue(n) => self.gen_rescue(n, val),
            Node::Ensure(n) => self.gen_ensure(n.body.as_deref(), n.ensure.as_deref(), val),
            Node::Def(n) => self.gen_def(None, &n.name, n.args.as_deref(), n.body.as_deref(), node.expression().begin, val),
            Node::Defs(n) => self.gen_def(Some(&n.definee), &n.name, n.args.as_deref(), n.body.as_deref(), node.expression().begin, val),
            Node::Class(n) => self.gen_class(n, val),
            Node::Module(n) => self.gen_module(n, val),
            Node::SClass(n) => {
                self.expr(&n.expr, true)?;
                self.pop();
                let sp = self.cursp();
                self.op1(Op::Sclass, sp);
                match n.body.as_deref() {
                    None => self.op1(Op::Loadnil, sp),
                    Some(body) => {
                        let idx = self.scope_body(Some(body), node.expression().begin)?;
                        self.op2(Op::Exec, sp, idx);
                    }
                }
                if val {
                    self.push()?;
                }
                Ok(())
            }
            Node::Alias(n) => {
                match (&*n.to, &*n.from) {
                    (Node::Gvar(_), _) | (_, Node::Gvar(_)) | (Node::BackRef(_), _) | (_, Node::BackRef(_)) | (_, Node::NthRef(_)) => {
                        self.raise_error("global variable aliases are not supported");
                    }
                    (to, from) => {
                        let a = self.alias_sym(to)?;
                        let b = self.alias_sym(from)?;
                        self.op2(Op::Alias, a, b);
                    }
                }
                self.nil_value(val)
            }
            Node::Undef(n) => {
                for name in &n.names {
                    let s = self.alias_sym(name)?;
                    self.op1(Op::Undef, s);
                }
                self.nil_value(val)
            }
            Node::Defined(n) => self.gen_defined(&n.value, val),
            Node::File(_) => {
                if val {
                    let f = self.filename.clone();
                    let idx = self.str_lit(&f);
                    let sp = self.cursp();
                    self.op2(Op::String, sp, idx);
                    self.push()?;
                }
                Ok(())
            }
            Node::Line(n) => {
                if val {
                    let l = self.line_of(n.expression_l.begin);
                    let sp = self.cursp();
                    self.gen_int(sp, l as i64);
                    self.push()?;
                }
                Ok(())
            }
            Node::Encoding(_) => {
                let sp = self.cursp();
                let s = self.sym(b"__ENCODING__");
                self.op3(Op::Ssend, sp, s, 0)?;
                self.push()?;
                self.touch(1)?;
                if !val {
                    self.pop();
                }
                Ok(())
            }
            Node::MatchWithLvasgn(n) => self.gen_call(Some(&n.re), b"=~", core::slice::from_ref(&*n.value), None, val, false),
            Node::MatchCurrentLine(n) => {
                let gv = Node::Gvar(Gvar { name: "$_".into(), expression_l: n.expression_l });
                self.gen_call(Some(&n.re), b"=~", core::slice::from_ref(&gv), None, val, false)
            }
            Node::IFlipFlop(n) => self.gen_flip_flop(n.left.as_deref(), n.right.as_deref(), true, n.expression_l.begin, val),
            Node::EFlipFlop(n) => self.gen_flip_flop(n.left.as_deref(), n.right.as_deref(), false, n.expression_l.begin, val),
            Node::Preexe(n) => self.gen_opt(n.body.as_deref(), val),
            Node::Postexe(n) => {
                // `END { }` registers its body to run at exit.
                let call = Node::Send(Send {
                    recv: None,
                    method_name: "at_exit".into(),
                    args: Vec::new(),
                    dot_l: None,
                    selector_l: None,
                    begin_l: None,
                    end_l: None,
                    operator_l: None,
                    expression_l: n.expression_l,
                });
                let blk = Node::Block(Block {
                    call: Box::new(call.clone()),
                    args: None,
                    body: n.body.clone(),
                    begin_l: n.expression_l,
                    end_l: n.expression_l,
                    expression_l: n.expression_l,
                });
                self.gen_block_call(&call, &blk, val)
            }
            Node::BlockPass(n) => self.gen_opt(n.value.as_deref(), val),
            Node::Lambda(_) => self.err("lambda without a body"),
            other => self.err(format!("unsupported syntax: {}", node_name(other))),
        }
    }

    fn simple(&mut self, op: Op, val: bool) -> R<()> {
        if val {
            let sp = self.cursp();
            self.op1(op, sp);
            self.push()?;
        }
        Ok(())
    }

    fn getxv(&mut self, op: Op, name: &[u8], val: bool) -> R<()> {
        let idx = self.sym(name);
        let sp = self.cursp();
        self.op2(op, sp, idx);
        if val {
            self.push()?;
        }
        Ok(())
    }

    fn gen_int_lit(&mut self, text: &str) -> R<()> {
        let mut t: String = text.chars().filter(|c| *c != '_').collect();
        let neg = t.starts_with('-');
        if neg || t.starts_with('+') {
            t.remove(0);
        }
        let (base, digits) = if let Some(d) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
            (16, d.to_owned())
        } else if let Some(d) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
            (2, d.to_owned())
        } else if let Some(d) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
            (8, d.to_owned())
        } else if let Some(d) = t.strip_prefix("0d").or_else(|| t.strip_prefix("0D")) {
            (10, d.to_owned())
        } else if t.len() > 1 && t.starts_with('0') {
            (8, t[1..].to_owned())
        } else {
            (10, t.clone())
        };
        let sp = self.cursp();
        match i64::from_str_radix(&digits, base) {
            Ok(v) => self.gen_int(sp, if neg { -v } else { v }),
            Err(_) => {
                let idx = self.lit(Pool::BigInt { base: if neg { -(base as i8) } else { base as i8 }, digits: digits.to_ascii_lowercase().into_bytes() });
                self.op2(Op::Loadl, sp, idx);
            }
        }
        self.push()
    }

    fn gen_numeric_ctor(&mut self, ctor: &[u8], text: &str, val: bool) -> R<()> {
        // `3r` / `2i`: built at run time through Kernel#Rational / Kernel#Complex.
        let body = text.trim_end_matches(['r', 'i']);
        let recv = self.cursp();
        self.push()?;
        if ctor == b"Complex" {
            let sp = self.cursp();
            self.gen_int(sp, 0);
            self.push()?;
        }
        if body.contains('.') || body.contains('e') {
            let v: f64 = body.replace('_', "").parse().unwrap_or(0.0);
            let idx = self.lit(Pool::Float(v));
            let sp = self.cursp();
            self.op2(Op::Loadl, sp, idx);
            self.push()?;
        } else {
            self.gen_int_lit(body)?;
        }
        let argc = if ctor == b"Complex" { 2 } else { 1 };
        self.touch(1)?;
        self.set_sp(recv);
        let s = self.sym(ctor);
        self.op3(Op::Ssend, recv, s, argc)?;
        if val {
            self.push()?;
        }
        Ok(())
    }

    fn gen_str(&mut self, n: &Str, val: bool) -> R<()> {
        if !val {
            return Ok(());
        }
        let sp = self.cursp();
        // Ruby 1.8 reads `?a` as the character's byte value.
        if self.dialect == Dialect::Ruby18 && n.begin_l.map(|l| self.src.get(l.begin) == Some(&b'?')).unwrap_or(false) {
            let begin = n.begin_l.map(|l| l.begin).unwrap_or(0);
            let v = match self.src.get(begin + 1) {
                Some(&b) if b >= 0x80 => b,
                _ => n.value.as_raw().first().copied().unwrap_or(0),
            };
            self.gen_int(sp, v as i64);
            return self.push();
        }
        let idx = self.str_lit(n.value.as_raw());
        self.op2(Op::String, sp, idx);
        self.push()
    }

    /// Concatenates the parts into one new string on the stack.
    fn gen_dstr(&mut self, parts: &[Node], val: bool) -> R<()> {
        if !val {
            for p in parts {
                if !matches!(p, Node::Str(_)) {
                    self.expr(p, false)?;
                }
            }
            return Ok(());
        }
        let mut begun = false;
        if !matches!(parts.first(), Some(Node::Str(_))) {
            let sp = self.cursp();
            let idx = self.str_lit(b"");
            self.op2(Op::String, sp, idx);
            self.push()?;
            begun = true;
        }
        for (i, p) in parts.iter().enumerate() {
            match p {
                Node::Str(s) => {
                    let sp = self.cursp();
                    let idx = self.str_lit(s.value.as_raw());
                    self.op2(Op::String, sp, idx);
                    self.push()?;
                }
                other => self.expr(other, true)?,
            }
            self.pop();
            if begun || i > 0 {
                self.pop();
                let sp = self.cursp();
                self.op1(Op::Strcat, sp);
            }
            self.push()?;
        }
        Ok(())
    }

    fn gen_xstr(&mut self, parts: &[Node], val: bool) -> R<()> {
        let sp = self.cursp();
        self.op1(Op::Loadself, sp);
        self.push()?;
        self.gen_dstr(parts, true)?;
        self.touch(1)?;
        self.set_sp(sp);
        let s = self.sym(b"`");
        self.op3(Op::Ssend, sp, s, 1)?;
        if val {
            self.push()?;
        }
        Ok(())
    }

    fn gen_regexp(&mut self, n: &Regexp, val: bool) -> R<()> {
        if !val {
            for p in &n.parts {
                if !matches!(p, Node::Str(_)) {
                    self.expr(p, false)?;
                }
            }
            return Ok(());
        }
        let opts = match n.options.as_deref() {
            Some(Node::RegOpt(o)) => o.options.clone().unwrap_or_default(),
            _ => String::new(),
        };
        let mut p2 = String::new();
        for (c, f) in [('i', 'i'), ('x', 'x'), ('m', 'm')] {
            if opts.contains(c) {
                p2.push(f);
            }
        }
        let p3 = ['e', 'n', 's', 'u'].into_iter().find(|c| opts.contains(*c));
        let base = self.cursp();
        let rsym = self.sym(b"Regexp");
        self.op1(Op::Oclass, base);
        self.op2(Op::Getmcnst, base, rsym);
        self.push()?;
        if n.parts.is_empty() {
            let sp = self.cursp();
            let idx = self.str_lit(b"");
            self.op2(Op::String, sp, idx);
            self.push()?;
        } else {
            self.gen_dstr(&n.parts, true)?;
        }
        let mut argc = 1;
        if !p2.is_empty() || p3.is_some() {
            let sp = self.cursp();
            if p2.is_empty() {
                self.op1(Op::Loadnil, sp);
            } else {
                let idx = self.str_lit(p2.as_bytes());
                self.op2(Op::String, sp, idx);
            }
            self.push()?;
            argc += 1;
            if let Some(e) = p3 {
                let sp = self.cursp();
                let idx = self.str_lit(e.to_string().as_bytes());
                self.op2(Op::String, sp, idx);
                self.push()?;
                argc += 1;
            }
        }
        self.touch(1)?;
        self.set_sp(base);
        let s = self.sym(b"compile");
        self.op3(Op::Send, base, s, argc)?;
        self.push()
    }

    fn gen_match_ref(&mut self, meth: &[u8], n: i64) -> R<()> {
        let sp = self.cursp();
        let gv = self.sym(b"$~");
        self.op2(Op::Getgv, sp, gv);
        let skip = self.jmp2(Op::Jmpnil, sp);
        self.push()?;
        if n >= 0 {
            let at = self.cursp();
            self.gen_int(at, n);
            self.push()?;
        }
        self.touch(1)?;
        self.set_sp(sp);
        let m = self.sym(meth);
        if n >= 0 {
            self.op3(Op::Send, sp, m, 1)?;
        } else {
            self.op2(Op::Send0, sp, m);
        }
        self.dispatch(skip)?;
        self.push()
    }

    fn gen_range(&mut self, left: Option<&Node>, right: Option<&Node>, op: Op, val: bool) -> R<()> {
        self.gen_opt(left, val)?;
        self.gen_opt(right, val)?;
        if val {
            self.pop_n(2);
            let sp = self.cursp();
            self.op1(op, sp);
            self.push()?;
        }
        Ok(())
    }

    fn alias_sym(&mut self, n: &Node) -> R<usize> {
        match n {
            Node::Sym(s) => Ok(self.sym(s.name.as_raw())),
            _ => self.err("dynamic symbol is not supported by alias/undef"),
        }
    }

    // ---- values and calls --------------------------------------------------------------

    fn kwargs_are_hash(&self) -> bool {
        self.dialect != Dialect::Mruby
    }

    /// Generates positional values. Returns their count, or -1 when they were collected into
    /// one array (a splat or too many values); in that case nothing is left pushed.
    fn gen_values(&mut self, list: &[Node], val: bool, limit: i32) -> R<i32> {
        let mut limit = if limit == 0 { GEN_LIT_ARY_MAX } else { limit };
        if !val {
            let mut n = 0;
            for t in list {
                if matches!(t, Node::BlockPass(_)) {
                    continue;
                }
                self.expr(t, false)?;
                n += 1;
            }
            return Ok(n);
        }
        let slimit = if self.cursp() >= GEN_VAL_STACK_MAX { usize::from(u16::MAX) } else { GEN_VAL_STACK_MAX };
        let mut n: i32 = 0;
        let mut first = true;
        for t in list {
            if matches!(t, Node::BlockPass(_)) {
                continue;
            }
            if matches!(t, Node::Kwargs(_)) && !self.kwargs_are_hash() {
                break;
            }
            let is_splat = matches!(t, Node::Splat(_));
            if is_splat || self.cursp() >= slimit {
                self.pop_n(n as usize);
                if first {
                    let sp = self.cursp();
                    if n == 0 {
                        self.op1(Op::Loadnil, sp);
                    } else {
                        self.op2(Op::Array, sp, n as usize);
                    }
                    self.push()?;
                    first = false;
                    limit = GEN_LIT_ARY_MAX;
                } else if n > 0 {
                    self.pop();
                    let sp = self.cursp();
                    self.op2(Op::Arypush, sp, n as usize);
                    self.push()?;
                }
                n = 0;
            }
            if let Node::Splat(sp_node) = t {
                self.gen_opt(sp_node.value.as_deref(), true)?;
                self.pop_n(2);
                let sp = self.cursp();
                self.op1(Op::Arycat, sp);
                self.push()?;
            } else {
                self.expr(t, true)?;
                n += 1;
            }
        }
        if !first {
            self.pop();
            if n > 0 {
                self.pop_n(n as usize);
                let sp = self.cursp();
                self.op2(Op::Arypush, sp, n as usize);
            }
            return Ok(-1);
        }
        if n > limit {
            self.pop_n(n as usize);
            let sp = self.cursp();
            self.op2(Op::Array, sp, n as usize);
            return Ok(-1);
        }
        Ok(n)
    }

    /// Hash elements; returns the pair count or -1 when merged into one hash value.
    fn gen_hash(&mut self, pairs: &[Node], val: bool, limit: i32) -> R<i32> {
        let slimit = if self.cursp() >= GEN_LIT_ARY_MAX as usize { usize::from(u16::MAX) } else { GEN_VAL_STACK_MAX };
        let mut len: usize = 0;
        let mut update = false;
        let mut first = true;
        for p in pairs {
            match p {
                Node::Kwsplat(k) => {
                    if val && first {
                        let sp = self.cursp();
                        self.op2(Op::Hash, sp, 0);
                        self.push()?;
                        update = true;
                    } else if val && len > 0 {
                        self.pop_n(len * 2);
                        if !update {
                            let sp = self.cursp();
                            self.op2(Op::Hash, sp, len);
                        } else {
                            self.pop();
                            let sp = self.cursp();
                            self.op2(Op::Hashadd, sp, len);
                        }
                        self.push()?;
                    }
                    self.expr(&k.value, val)?;
                    if val && (len > 0 || update) {
                        self.pop_n(2);
                        let sp = self.cursp();
                        self.op1(Op::Hashcat, sp);
                        self.push()?;
                    }
                    update = true;
                    len = 0;
                }
                Node::Pair(pair) => {
                    self.expr(&pair.key, val)?;
                    self.expr(&pair.value, val)?;
                    len += 1;
                }
                other => return self.err(format!("unexpected hash element {}", node_name(other))),
            }
            if val && self.cursp() >= slimit {
                self.pop_n(len * 2);
                if !update {
                    let sp = self.cursp();
                    self.op2(Op::Hash, sp, len);
                } else {
                    self.pop();
                    let sp = self.cursp();
                    self.op2(Op::Hashadd, sp, len);
                }
                self.push()?;
                update = true;
                len = 0;
            }
            first = false;
        }
        if val && len as i32 > limit {
            self.pop_n(len * 2);
            let sp = self.cursp();
            self.op2(Op::Hash, sp, len);
            self.push()?;
            return Ok(-1);
        }
        if update {
            if val && len > 0 {
                self.pop_n(len * 2 + 1);
                let sp = self.cursp();
                self.op2(Op::Hashadd, sp, len);
                self.push()?;
            }
            return Ok(-1);
        }
        Ok(len as i32)
    }

    fn gen_hash_lit(&mut self, pairs: &[Node], val: bool) -> R<()> {
        let nk = self.gen_hash(pairs, val, GEN_LIT_ARY_MAX)?;
        if val && nk >= 0 {
            self.pop_n(nk as usize * 2);
            let sp = self.cursp();
            self.op2(Op::Hash, sp, nk as usize);
            self.push()?;
        }
        Ok(())
    }

    /// Return/next/break operand: one value, a splat, or an array of several.
    fn gen_retval(&mut self, args: &[Node]) -> R<()> {
        if args.len() == 1 {
            if let Node::Splat(s) = &args[0] {
                self.gen_opt(s.value.as_deref(), true)?;
                self.pop();
                let sp = self.cursp();
                self.op1(Op::Arysplat, sp);
            } else {
                self.expr(&args[0], true)?;
                self.pop();
            }
        } else {
            let n = self.gen_values(args, true, 0)?;
            if n >= 0 {
                self.pop_n(n as usize);
                let sp = self.cursp();
                self.op2(Op::Array, sp, n as usize);
            }
        }
        Ok(())
    }

    fn gen_call(&mut self, recv: Option<&Node>, name: &[u8], args: &[Node], block: Option<BlockArg<'_>>, val: bool, safe: bool) -> R<()> {
        let name_str = core::str::from_utf8(name).unwrap_or("");
        let block = block.or_else(|| {
            args.iter().find_map(|a| match a {
                Node::BlockPass(b) => Some(BlockArg::Pass(b)),
                _ => None,
            })
        });
        if val
            && is_setter(name_str)
            && recv.is_some()
            && block.is_none()
            && !args.is_empty()
            && args.iter().all(|a| !matches!(a, Node::Splat(_) | Node::Kwargs(_) | Node::BlockPass(_)))
        {
            return self.gen_call_assign(recv, name, args, safe);
        }
        if val && name == b"[]=" && block.is_none() && args.len() >= 2 && args.iter().all(|a| !matches!(a, Node::Splat(_) | Node::Kwargs(_) | Node::BlockPass(_))) {
            return self.gen_call_assign(recv, name, args, safe);
        }
        let sp_save = self.cursp();
        let mut noop = false;
        let mut noself = false;
        match recv {
            None => {
                noself = true;
                noop = true;
                self.push()?;
            }
            Some(Node::Self_(_)) => {
                noself = true;
                noop = true;
                self.push()?;
            }
            Some(r) => self.expr(r, true)?,
        }
        let mut skip = NO_JUMP;
        if safe {
            let r = self.cursp() - 1;
            let sp = self.cursp();
            self.op2(Op::Move, sp, r);
            skip = self.jmp2(Op::Jmpnil, sp);
        }
        let mut n: i32 = 0;
        let mut nk: i32 = 0;
        let positional = args.iter().any(|a| !matches!(a, Node::BlockPass(_)) && (self.kwargs_are_hash() || !matches!(a, Node::Kwargs(_))));
        if positional {
            n = self.gen_values(args, true, 14)?;
            if n < 0 {
                noop = true;
                n = CALL_MAXARGS;
                self.push()?;
            }
        }
        if !self.kwargs_are_hash() {
            if let Some(Node::Kwargs(k)) = args.iter().find(|a| matches!(a, Node::Kwargs(_))) {
                noop = true;
                nk = self.gen_hash(&k.pairs, true, 14)?;
                if nk < 0 {
                    nk = CALL_MAXARGS;
                }
            }
        }
        let mut blk = false;
        if let Some(b) = block {
            match b {
                BlockArg::Literal(node) => self.gen_block_literal(node)?,
                BlockArg::Pass(p) => match p.value.as_deref() {
                    Some(v) => self.expr(v, true)?,
                    None => self.gen_lvar(b"&")?,
                },
            }
            self.pop();
            noop = true;
            blk = true;
        }
        self.touch(1)?;
        self.set_sp(sp_save);
        let sp = sp_save;
        let simple = |op| -> Option<Op> { Some(op) };
        let fast = if !noop && n == 1 {
            match name {
                b"+" => simple(Op::Add),
                b"-" => simple(Op::Sub),
                b"*" => simple(Op::Mul),
                b"/" => simple(Op::Div),
                b"<" => simple(Op::Lt),
                b"<=" => simple(Op::Le),
                b">" => simple(Op::Gt),
                b">=" => simple(Op::Ge),
                b"==" => simple(Op::Eq),
                b"[]" => simple(Op::Getidx),
                _ => None,
            }
        } else if !noop && n == 2 && name == b"[]=" {
            Some(Op::Setidx)
        } else {
            None
        };
        if let Some(op) = fast {
            self.op1(op, sp);
        } else {
            let mid = self.sym(name);
            let argc = (n | (nk << 4)) as usize;
            if noself {
                if !blk && n == 0 && nk == 0 {
                    self.op2(Op::Ssend0, sp, mid);
                } else {
                    self.op3(if blk { Op::Ssendb } else { Op::Ssend }, sp, mid, argc)?;
                }
            } else if !blk && n == 0 && nk == 0 {
                self.op2(Op::Send0, sp, mid);
            } else {
                self.op3(if blk { Op::Sendb } else { Op::Send }, sp, mid, argc)?;
            }
        }
        if safe {
            self.dispatch(skip)?;
        }
        if val {
            self.push()?;
        }
        Ok(())
    }

    /// `recv.attr = v` / `recv[i] = v` as an expression: the value is the right-hand side.
    fn gen_call_assign(&mut self, recv: Option<&Node>, name: &[u8], args: &[Node], safe: bool) -> R<()> {
        let top = self.cursp();
        self.push()?;
        let callsp = self.cursp();
        let mut noself = false;
        match recv {
            None | Some(Node::Self_(_)) => {
                noself = true;
                self.push()?;
                if recv.is_some() {
                    let r = self.cursp() - 1;
                    self.op1(Op::Loadself, r);
                }
            }
            Some(r) => self.expr(r, true)?,
        }
        let mut skip = NO_JUMP;
        if safe {
            let r = self.cursp() - 1;
            let sp = self.cursp();
            self.op2(Op::Move, sp, r);
            skip = self.jmp2(Op::Jmpnil, sp);
        }
        for a in args {
            self.expr(a, true)?;
        }
        let last = self.cursp() - 1;
        self.op2(Op::Move, top, last);
        self.touch(1)?;
        self.set_sp(callsp);
        let mid = self.sym(name);
        let sp = self.cursp();
        if name == b"[]=" && args.len() == 2 && !noself {
            self.op1(Op::Setidx, sp);
        } else {
            self.op3(if noself { Op::Ssend } else { Op::Send }, sp, mid, args.len())?;
        }
        if safe {
            self.dispatch(skip)?;
        }
        self.set_sp(top);
        self.push()
    }

    fn gen_block_call(&mut self, call: &Node, block: &Node, val: bool) -> R<()> {
        let b = Some(BlockArg::Literal(block));
        match call {
            Node::Send(n) => self.gen_call(n.recv.as_deref(), n.method_name.as_bytes(), &n.args, b, val, false),
            Node::CSend(n) => self.gen_call(Some(&n.recv), n.method_name.as_bytes(), &n.args, b, val, true),
            Node::Super(n) => self.gen_super(Some(&n.args), b, val),
            Node::ZSuper(_) => self.gen_super(None, b, val),
            Node::Lambda(_) => {
                if val {
                    self.gen_block_literal(block)?;
                }
                Ok(())
            }
            Node::Index(n) => self.gen_call(Some(&n.recv), b"[]", &n.indexes, b, val, false),
            other => self.err(format!("block given to {}", node_name(other))),
        }
    }

    /// Pushes the Proc for a `{ }`/`do end`/`->` literal.
    fn gen_block_literal(&mut self, node: &Node) -> R<()> {
        let (args, body, lambda, numargs, start) = match node {
            Node::Block(b) => (b.args.as_deref(), b.body.as_deref(), matches!(*b.call, Node::Lambda(_)), 0u8, b.begin_l.begin),
            Node::Numblock(b) => (None, Some(&*b.body), matches!(*b.call, Node::Lambda(_)), b.numargs, b.begin_l.begin),
            _ => return self.err("not a block"),
        };
        let idx = self.lambda_body(args, body, true, numargs, start)?;
        let sp = self.cursp();
        self.op2(if lambda { Op::Lambda } else { Op::Block }, sp, idx);
        self.push()
    }

    fn method_scope(&self) -> Option<(usize, u16)> {
        let mut lv = 0;
        for s in self.scopes.iter().rev() {
            if s.mscope {
                return Some((lv, s.ainfo));
            }
            lv += 1;
        }
        None
    }

    fn gen_blkmove(&mut self, ainfo: u16, lv: usize) -> R<()> {
        let m1 = ((ainfo >> 7) & 0x3f) as usize;
        let r = ((ainfo >> 6) & 1) as usize;
        let m2 = ((ainfo >> 1) & 0x1f) as usize;
        let kd = (ainfo & 1) as usize;
        let off = m1 + r + m2 + kd + 1;
        let sp = self.cursp();
        if lv == 0 {
            self.mov(sp, off);
        } else {
            self.op3(Op::Getupvar, sp, off, lv)?;
        }
        self.push()
    }

    fn gen_super(&mut self, args: Option<&[Node]>, block: Option<BlockArg<'_>>, val: bool) -> R<()> {
        let block = block.or_else(|| {
            args.and_then(|a| a.iter().find_map(|x| match x {
                Node::BlockPass(b) => Some(BlockArg::Pass(b)),
                _ => None,
            }))
        });
        let ms = self.method_scope();
        let sp = self.cursp();
        self.push()?;
        let gen_block = |g: &mut Self| -> R<()> {
            match block {
                Some(BlockArg::Literal(node)) => g.gen_block_literal(node),
                Some(BlockArg::Pass(p)) => g.gen_opt(p.value.as_deref(), true),
                None => match ms {
                    Some((lv, ainfo)) => g.gen_blkmove(ainfo, lv),
                    None => g.simple(Op::Loadnil, true),
                },
            }
        };
        match args {
            Some(args) => {
                let mut n: i32 = 0;
                if args.iter().any(|a| !matches!(a, Node::BlockPass(_))) {
                    n = self.gen_values(args, true, 14)?;
                    if n < 0 {
                        n = CALL_MAXARGS;
                        self.push()?;
                    }
                }
                if !self.kwargs_are_hash() {
                    if let Some(Node::Kwargs(k)) = args.iter().find(|a| matches!(a, Node::Kwargs(_))) {
                        let mut nk = self.gen_hash(&k.pairs, true, 14)?;
                        if nk < 0 {
                            nk = CALL_MAXARGS;
                        }
                        n |= nk << 4;
                    }
                }
                gen_block(self)?;
                self.set_sp(sp);
                self.op2(Op::Super, sp, n as usize);
            }
            None => {
                let ainfo = ms.map(|m| m.1).unwrap_or(0);
                let lv = ms.map(|m| m.0).unwrap_or(0);
                let mut n = CALL_MAXARGS;
                if ainfo > 0 {
                    let at = self.cursp();
                    self.op2s(Op::Argary, at, (ainfo << 4) | (lv as u16 & 0xf));
                    self.touch(3)?;
                    if ainfo & 1 != 0 {
                        n |= CALL_MAXARGS << 4;
                        self.push()?;
                    }
                    if block.is_some() {
                        self.push()?;
                        gen_block(self)?;
                    } else {
                        self.touch(2)?;
                    }
                } else {
                    gen_block(self)?;
                    n = 0;
                }
                self.set_sp(sp);
                self.op2(Op::Super, sp, n as usize);
            }
        }
        if val {
            self.push()?;
        }
        Ok(())
    }

    fn gen_yield(&mut self, args: &[Node], val: bool) -> R<()> {
        let Some((lv, ainfo)) = self.method_scope() else {
            self.raise_error("no block given (yield)");
            return self.nil_value(val);
        };
        let sp = self.cursp();
        self.push()?;
        let mut n: i32 = 0;
        let mut nk: i32 = 0;
        if args.iter().any(|a| self.kwargs_are_hash() || !matches!(a, Node::Kwargs(_))) {
            n = self.gen_values(args, true, 14)?;
            if n < 0 {
                n = CALL_MAXARGS;
                self.push()?;
            }
        }
        if !self.kwargs_are_hash() {
            if let Some(Node::Kwargs(k)) = args.iter().find(|a| matches!(a, Node::Kwargs(_))) {
                nk = self.gen_hash(&k.pairs, true, 14)?;
                if nk < 0 {
                    nk = CALL_MAXARGS;
                }
            }
        }
        self.touch(1)?;
        self.set_sp(sp);
        self.op2s(Op::Blkpush, sp, (ainfo << 4) | (lv as u16 & 0xf));
        if nk == 0 && n < CALL_MAXARGS {
            self.op2(Op::Blkcall, sp, n as usize);
        } else {
            let c = self.sym(b"call");
            self.op3(Op::Send, sp, c, (n | (nk << 4)) as usize)?;
        }
        if val {
            self.push()?;
        }
        Ok(())
    }

    // ---- assignment --------------------------------------------------------------------

    /// Stores register `sp` (or the value of `rhs` when given) into an assignment target.
    fn gen_assign(&mut self, target: &Node, rhs_override: Option<usize>, val: bool) -> R<()> {
        let value = match target {
            Node::Lvasgn(n) => n.value.as_deref(),
            Node::Ivasgn(n) => n.value.as_deref(),
            Node::Gvasgn(n) => n.value.as_deref(),
            Node::Cvasgn(n) => n.value.as_deref(),
            Node::Casgn(n) => n.value.as_deref(),
            _ => None,
        };
        let sp = match rhs_override {
            Some(r) => r,
            None => {
                if let Node::Casgn(c) = target {
                    if c.scope.is_some() {
                        return self.gen_casgn_path(c, None, val);
                    }
                }
                self.gen_opt(value, true)?;
                self.pop();
                self.cursp()
            }
        };
        match target {
            Node::Lvasgn(n) => self.assign_lvar(n.name.as_bytes(), sp)?,
            Node::Arg(n) => self.assign_lvar(n.name.as_bytes(), sp)?,
            Node::Procarg0(p) => self.gen_massign_items(&p.args, sp, false)?,
            Node::Ivasgn(n) => self.setxv(Op::Setiv, sp, n.name.as_bytes()),
            Node::Gvasgn(n) => self.setxv(Op::Setgv, sp, n.name.as_bytes()),
            Node::Cvasgn(n) => self.setxv(Op::Setcv, sp, n.name.as_bytes()),
            Node::Casgn(n) => {
                if n.scope.is_some() {
                    self.gen_casgn_path(n, Some(sp), false)?;
                } else {
                    self.setxv(Op::Setconst, sp, n.name.as_bytes());
                }
            }
            Node::Mlhs(m) => self.gen_massign_items(&m.items, sp, false)?,
            Node::Splat(s) => {
                // `*a = v` outside an mlhs only appears nested; treat as array target
                if let Some(t) = s.value.as_deref() {
                    self.gen_assign(t, Some(sp), false)?;
                }
            }
            Node::Send(n) => {
                // attribute target inside a multiple assignment: recv.name = R[sp]
                self.gen_target_call(n.recv.as_deref(), n.method_name.as_bytes(), &[], sp, false)?;
            }
            Node::CSend(n) => self.gen_target_call(Some(&n.recv), n.method_name.as_bytes(), &[], sp, true)?,
            Node::IndexAsgn(n) => self.gen_target_call(Some(&n.recv), b"[]=", &n.indexes, sp, false)?,
            other => return self.err(format!("cannot assign to {}", node_name(other))),
        }
        if val {
            if rhs_override.is_none() {
                // the value is in `sp == cursp()`
                self.push()?;
            } else {
                let at = self.cursp();
                self.mov(at, sp);
                self.push()?;
            }
        }
        Ok(())
    }

    fn setxv(&mut self, op: Op, sp: usize, name: &[u8]) {
        let idx = self.sym(name);
        self.op2(op, sp, idx);
    }

    fn gen_casgn_path(&mut self, n: &Casgn, from: Option<usize>, val: bool) -> R<()> {
        let sp = self.cursp();
        if let Some(f) = from {
            self.mov(sp, f);
        }
        self.push()?;
        match n.scope.as_deref() {
            Some(Node::Cbase(_)) | None => {
                let at = self.cursp();
                self.op1(Op::Oclass, at);
                self.push()?;
            }
            Some(s) => self.expr(s, true)?,
        }
        let idx = self.sym(n.name.as_bytes());
        if from.is_none() {
            self.gen_opt(n.value.as_deref(), true)?;
            self.pop();
            let at = self.cursp();
            self.mov(sp, at);
        }
        self.pop_n(2);
        self.op2(Op::Setmcnst, sp, idx);
        if val {
            self.push()?;
        }
        Ok(())
    }

    /// Sends `name` to `recv` with `args` followed by the value in register `sp`.
    fn gen_target_call(&mut self, recv: Option<&Node>, name: &[u8], args: &[Node], sp: usize, safe: bool) -> R<()> {
        let base = self.cursp();
        let noself = matches!(recv, None | Some(Node::Self_(_)));
        if noself {
            self.op1(Op::Loadself, base);
            self.push()?;
        } else if let Some(r) = recv {
            self.expr(r, true)?;
        }
        let mut skip = NO_JUMP;
        if safe {
            let r = self.cursp() - 1;
            let at = self.cursp();
            self.op2(Op::Move, at, r);
            skip = self.jmp2(Op::Jmpnil, at);
        }
        for a in args {
            self.expr(a, true)?;
        }
        let at = self.cursp();
        self.op2(Op::Move, at, sp);
        self.push()?;
        self.touch(1)?;
        self.set_sp(base);
        let mid = self.sym(name);
        self.op3(if noself { Op::Ssend } else { Op::Send }, base, mid, args.len() + 1)?;
        if safe {
            self.dispatch(skip)?;
        }
        Ok(())
    }

    /// Destructures the array in register `rhs` into mlhs items.
    fn gen_massign_items(&mut self, items: &[Node], rhs: usize, val: bool) -> R<()> {
        let rest_at = items.iter().position(|i| matches!(i, Node::Splat(_) | Node::Restarg(_)));
        let pre = rest_at.unwrap_or(items.len());
        let post = rest_at.map(|r| items.len() - r - 1).unwrap_or(0);
        for (i, t) in items[..pre].iter().enumerate() {
            let sp = self.cursp();
            self.op3(Op::Aref, sp, rhs, i)?;
            self.push()?;
            self.gen_assign(t, Some(sp), false)?;
            self.pop();
        }
        if let Some(r) = rest_at {
            let sp = self.cursp();
            self.mov(sp, rhs);
            self.touch(post + 1)?;
            self.op3(Op::Apost, sp, pre, post)?;
            match &items[r] {
                Node::Splat(s) => {
                    if let Some(t) = s.value.as_deref() {
                        self.gen_assign(t, Some(sp), false)?;
                    }
                }
                Node::Restarg(a) => {
                    if let Some(n) = &a.name {
                        self.assign_lvar(n.as_bytes(), sp)?;
                    }
                }
                _ => {}
            }
            for (i, t) in items[r + 1..].iter().enumerate() {
                self.gen_assign(t, Some(sp + i + 1), false)?;
            }
            if val {
                self.mov(sp, rhs);
            }
        }
        Ok(())
    }

    fn mlhs_items(lhs: &Node) -> &[Node] {
        match lhs {
            Node::Mlhs(m) => &m.items,
            other => core::slice::from_ref(other),
        }
    }

    fn gen_masgn(&mut self, n: &Masgn, val: bool) -> R<()> {
        let items = Self::mlhs_items(&n.lhs);
        let rhs = self.cursp();
        if let (false, Node::Array(arr)) = (val, &*n.rhs) {
            if !arr.elements.iter().any(|e| matches!(e, Node::Splat(_))) {
                let len = arr.elements.len();
                for e in &arr.elements {
                    self.expr(e, true)?;
                }
                let rest_at = items.iter().position(|i| matches!(i, Node::Splat(_)));
                let pre = rest_at.unwrap_or(items.len());
                let post = rest_at.map(|r| items.len() - r - 1).unwrap_or(0);
                let mut k = 0;
                for t in &items[..pre] {
                    if k < len {
                        self.gen_assign(t, Some(rhs + k), false)?;
                    } else {
                        let at = self.cursp();
                        self.op1(Op::Loadnil, at);
                        self.touch(1)?;
                        self.gen_assign(t, Some(at), false)?;
                    }
                    k += 1;
                }
                if let Some(r) = rest_at {
                    let rn = len.saturating_sub(post + k);
                    let at = self.cursp();
                    if at == rhs + k {
                        self.op2(Op::Array, at, rn);
                    } else {
                        self.op3(Op::Array2, at, rhs + k, rn)?;
                    }
                    self.touch(1)?;
                    if let Node::Splat(s) = &items[r] {
                        if let Some(t) = s.value.as_deref() {
                            self.gen_assign(t, Some(at), false)?;
                        }
                    }
                    k += rn;
                    for t in &items[r + 1..] {
                        if k < len {
                            self.gen_assign(t, Some(rhs + k), false)?;
                        } else {
                            let at = self.cursp();
                            self.op1(Op::Loadnil, at);
                            self.touch(1)?;
                            self.gen_assign(t, Some(at), false)?;
                        }
                        k += 1;
                    }
                }
                self.pop_n(len);
                return Ok(());
            }
        }
        self.expr(&n.rhs, true)?;
        // A single non-array value is still destructured as `[value]` by AREF/APOST.
        self.gen_massign_items(items, rhs, val)?;
        if !val {
            self.pop();
        }
        Ok(())
    }

    // ---- compound assignment ------------------------------------------------------------

    fn gen_binop(&mut self, op: &str) -> R<()> {
        let sp = self.cursp();
        match op {
            "+" => self.op1(Op::Add, sp),
            "-" => self.op1(Op::Sub, sp),
            "*" => self.op1(Op::Mul, sp),
            "/" => self.op1(Op::Div, sp),
            _ => {
                let s = self.sym(op.as_bytes());
                self.op3(Op::Send, sp, s, 1)?;
            }
        }
        Ok(())
    }

    fn gen_op_asgn(&mut self, target: &Node, kind: OpKind<'_>, value: &Node, val: bool) -> R<()> {
        match target {
            Node::Lvasgn(_) | Node::Ivasgn(_) | Node::Gvasgn(_) | Node::Cvasgn(_) | Node::Casgn(_) => {
                self.gen_var_op_asgn(target, kind, value, val)
            }
            Node::Send(n) => self.gen_call_op_asgn(n.recv.as_deref(), n.method_name.as_bytes(), &n.args, kind, value, val, false),
            Node::CSend(n) => self.gen_call_op_asgn(Some(&n.recv), n.method_name.as_bytes(), &n.args, kind, value, val, true),
            Node::IndexAsgn(n) => self.gen_index_op_asgn(&n.recv, &n.indexes, kind, value, val),
            Node::Index(n) => self.gen_index_op_asgn(&n.recv, &n.indexes, kind, value, val),
            other => self.err(format!("cannot op-assign to {}", node_name(other))),
        }
    }

    fn gen_var_read(&mut self, target: &Node) -> R<()> {
        match target {
            Node::Lvasgn(n) => self.gen_lvar(n.name.as_bytes()),
            Node::Ivasgn(n) => self.getxv(Op::Getiv, n.name.as_bytes(), true),
            Node::Gvasgn(n) => self.getxv(Op::Getgv, n.name.as_bytes(), true),
            Node::Cvasgn(n) => self.getxv(Op::Getcv, n.name.as_bytes(), true),
            Node::Casgn(n) => {
                let c = Node::Const(Const { scope: n.scope.clone(), name: n.name.clone(), double_colon_l: None, name_l: n.name_l, expression_l: n.expression_l });
                self.expr(&c, true)
            }
            _ => self.err("bad op-assign target"),
        }
    }

    fn gen_var_op_asgn(&mut self, target: &Node, kind: OpKind<'_>, value: &Node, val: bool) -> R<()> {
        match kind {
            OpKind::Op(op) => {
                self.gen_var_read(target)?;
                self.expr(value, true)?;
                self.touch(1)?;
                self.pop_n(2);
                self.gen_binop(op)?;
                let sp = self.cursp();
                self.gen_assign(target, Some(sp), false)?;
                if val {
                    self.push()?;
                }
                Ok(())
            }
            OpKind::Or | OpKind::And => {
                let undefined_ok = matches!(target, Node::Cvasgn(_) | Node::Casgn(_)) && matches!(kind, OpKind::Or);
                if undefined_ok {
                    // `@@x ||= v` / `X ||= v`: an undefined name reads as false.
                    let lp = self.loop_push(LoopKind::Begin);
                    let _ = lp;
                    let l = self.pc();
                    self.loop_top().pc0 = l;
                    let ent = self.catch_new();
                    let begin = self.pc();
                    let exc = self.cursp();
                    self.gen_var_read(target)?;
                    let end = self.pc();
                    let noexc = self.jmp(Op::Jmp);
                    self.loop_top().kind = LoopKind::Rescue;
                    let tgt = self.pc();
                    self.catch_set(ent, CatchType::Rescue, begin, end, tgt);
                    self.op1(Op::Except, exc);
                    self.op1(Op::Loadfalse, exc);
                    self.dispatch(noexc)?;
                    self.loop_pop(false)?;
                } else {
                    self.gen_var_read(target)?;
                }
                self.pop();
                let sp = self.cursp();
                let pos = self.jmp2(if matches!(kind, OpKind::Or) { Op::Jmpif } else { Op::Jmpnot }, sp);
                self.expr(value, true)?;
                self.pop();
                let sp = self.cursp();
                self.gen_assign(target, Some(sp), false)?;
                if val {
                    self.push()?;
                }
                self.dispatch(pos)
            }
        }
    }

    fn gen_call_op_asgn(&mut self, recv: Option<&Node>, name: &[u8], args: &[Node], kind: OpKind<'_>, value: &Node, val: bool, safe: bool) -> R<()> {
        let _ = args;
        let mut vsp = None;
        if val {
            vsp = Some(self.cursp());
            self.push()?;
        }
        match recv {
            Some(r) => self.expr(r, true)?,
            None => self.simple(Op::Loadself, true)?,
        }
        let mut skip = NO_JUMP;
        if safe {
            let r = self.cursp() - 1;
            let at = self.cursp();
            self.op2(Op::Move, at, r);
            skip = self.jmp2(Op::Jmpnil, at);
        }
        let base = self.cursp() - 1;
        let at = self.cursp();
        self.op2(Op::Move, at, base);
        self.touch(2)?;
        let read = self.sym(name);
        self.op3(Op::Send, at, read, 0)?;
        let mut pos = NO_JUMP;
        match kind {
            OpKind::Op(op) => {
                self.push()?;
                self.expr(value, true)?;
                self.touch(1)?;
                self.pop_n(2);
                self.gen_binop(op)?;
            }
            OpKind::Or | OpKind::And => {
                if let Some(v) = vsp {
                    let at = self.cursp();
                    self.mov(v, at);
                }
                let at = self.cursp();
                pos = self.jmp2(if matches!(kind, OpKind::Or) { Op::Jmpif } else { Op::Jmpnot }, at);
                self.expr(value, true)?;
                self.pop();
            }
        }
        if let Some(v) = vsp {
            let at = self.cursp();
            self.op2(Op::Move, v, at);
        }
        self.pop();
        let mut wname = name.to_vec();
        wname.push(b'=');
        let w = self.sym(&wname);
        let at = self.cursp();
        self.touch(3)?;
        self.op3(Op::Send, at, w, 1)?;
        self.dispatch(pos)?;
        self.dispatch(skip)?;
        Ok(())
    }

    fn gen_index_op_asgn(&mut self, recv: &Node, indexes: &[Node], kind: OpKind<'_>, value: &Node, val: bool) -> R<()> {
        let mut vsp = None;
        if val {
            vsp = Some(self.cursp());
            self.push()?;
        }
        self.expr(recv, true)?;
        let base = self.cursp() - 1;
        let mut nargs = self.gen_values(indexes, true, 13)?;
        let callargs;
        if nargs >= 0 {
            callargs = nargs;
        } else {
            self.push()?;
            nargs = 1;
            callargs = CALL_MAXARGS;
        }
        let nargs = nargs as usize;
        let at = self.cursp();
        self.op2(Op::Move, at, base);
        for i in 0..nargs {
            self.op2(Op::Move, at + i + 1, base + i + 1);
        }
        self.touch(nargs + 2)?;
        let aref = self.sym(b"[]");
        self.op3(Op::Send, at, aref, callargs as usize)?;
        let mut pos = NO_JUMP;
        match kind {
            OpKind::Op(op) => {
                self.push()?;
                self.expr(value, true)?;
                self.touch(1)?;
                self.pop_n(2);
                self.gen_binop(op)?;
            }
            OpKind::Or | OpKind::And => {
                if let Some(v) = vsp {
                    let at = self.cursp();
                    self.mov(v, at);
                }
                let at = self.cursp();
                pos = self.jmp2(if matches!(kind, OpKind::Or) { Op::Jmpif } else { Op::Jmpnot }, at);
                self.expr(value, true)?;
                self.pop();
            }
        }
        if let Some(v) = vsp {
            let at = self.cursp();
            self.mov(v, at);
        }
        let mut argc = callargs as usize;
        if callargs == CALL_MAXARGS {
            self.pop();
            let at = self.cursp();
            self.op2(Op::Arypush, at, 1);
        } else {
            self.pop_n(callargs as usize);
            argc += 1;
        }
        self.pop();
        let aset = self.sym(b"[]=");
        let at = self.cursp();
        self.touch(argc + 2)?;
        self.op3(Op::Send, at, aset, argc)?;
        self.dispatch(pos)

    }

    // ---- control flow ------------------------------------------------------------------

    fn always(node: &Node) -> Option<bool> {
        match node {
            Node::True(_) | Node::Int(_) | Node::Str(_) | Node::Sym(_) => Some(true),
            Node::False(_) | Node::Nil(_) => Some(false),
            _ => None,
        }
    }

    fn gen_andor(&mut self, lhs: &Node, rhs: &Node, op: Op, val: bool) -> R<()> {
        self.expr(lhs, true)?;
        self.pop();
        let sp = self.cursp();
        let pos = self.jmp2(op, sp);
        self.expr(rhs, val)?;
        if !val {
            self.dispatch(pos)?;
        } else {
            self.dispatch(pos)?;
        }
        Ok(())
    }

    fn gen_if(&mut self, cond: &Node, then: Option<&Node>, els: Option<&Node>, val: bool) -> R<()> {
        // Ruby 1.8 regexp literals used as conditions test `$_` (MatchCurrentLine is emitted
        // by the parser for that case already).
        match Self::always(cond) {
            Some(true) => return self.gen_opt(then, val),
            Some(false) => return self.gen_opt(els, val),
            None => {}
        }
        self.expr(cond, true)?;
        self.pop();
        let sp = self.cursp();
        if val || then.is_some() {
            let pos1 = self.jmp2(Op::Jmpnot, sp);
            self.gen_opt(then, val)?;
            if val {
                self.pop();
            }
            if els.is_some() || val {
                let pos2 = self.jmp(Op::Jmp);
                self.dispatch(pos1)?;
                self.gen_opt(els, val)?;
                self.dispatch(pos2)?;
            } else {
                self.dispatch(pos1)?;
            }
        } else if let Some(e) = els {
            let pos1 = self.jmp2(Op::Jmpif, sp);
            self.expr(e, val)?;
            self.dispatch(pos1)?;
        }
        Ok(())
    }

    fn gen_while(&mut self, cond: &Node, body: Option<&Node>, until: bool, post: bool, val: bool) -> R<()> {
        let truth = Self::always(cond).map(|t| t != until);
        if post {
            if truth == Some(false) {
                self.gen_opt(body, val)?;
                return Ok(());
            }
            let lp_reg = if val { Some(self.cursp()) } else { None };
            self.loop_push(LoopKind::Normal).reg = lp_reg;
            let pos0 = self.jmp(Op::Jmp);
            let l0 = self.pc();
            self.loop_top().pc0 = l0;
            let mut exit = NO_JUMP;
            if truth != Some(true) {
                self.expr(cond, true)?;
                self.pop();
                let sp = self.cursp();
                exit = self.jmp2(if until { Op::Jmpif } else { Op::Jmpnot }, sp);
            }
            let l1 = self.pc();
            self.loop_top().pc1 = l1;
            self.op0(Op::Nop);
            self.dispatch(pos0)?;
            self.gen_opt(body, false)?;
            self.jmp_to(Op::Jmp, l0)?;
            self.dispatch(exit)?;
            return self.loop_pop(val);
        }
        if truth == Some(false) {
            return self.nil_value(val);
        }
        let lp_reg = if val { Some(self.cursp()) } else { None };
        self.loop_push(LoopKind::Normal).reg = lp_reg;
        let l0 = self.pc();
        self.loop_top().pc0 = l0;
        let mut exit = NO_JUMP;
        if truth != Some(true) {
            self.expr(cond, true)?;
            self.pop();
            let sp = self.cursp();
            exit = self.jmp2(if until { Op::Jmpif } else { Op::Jmpnot }, sp);
        }
        let l1 = self.pc();
        self.loop_top().pc1 = l1;
        self.op0(Op::Nop);
        self.gen_opt(body, false)?;
        self.jmp_to(Op::Jmp, l0)?;
        self.dispatch(exit)?;
        self.loop_pop(val)
    }

    fn gen_break(&mut self, args: &[Node]) -> R<()> {
        let idx = self.sr().loops.iter().rposition(|l| !matches!(l.kind, LoopKind::Begin | LoopKind::Rescue));
        let has_reg = idx.and_then(|i| self.sr().loops[i].reg).is_some();
        if !args.is_empty() {
            if idx.is_some() && !has_reg && self.sr().loops[idx.unwrap()].kind == LoopKind::Normal {
                for a in args {
                    self.expr(a, false)?;
                }
            } else {
                self.gen_retval(args)?;
            }
        }
        let Some(i) = idx else {
            self.raise_error("unexpected break");
            return Ok(());
        };
        let kind = self.sr().loops[i].kind;
        if kind == LoopKind::Normal {
            if let Some(reg) = self.sr().loops[i].reg {
                if !args.is_empty() {
                    let sp = self.cursp();
                    self.mov(reg, sp);
                } else {
                    self.op1(Op::Loadnil, reg);
                }
            }
            let pos = self.jmp(Op::Jmpuw);
            self.s().loops[i].breaks.push(pos);
        } else {
            let sp = self.cursp();
            if args.is_empty() {
                self.op1(Op::Loadnil, sp);
            }
            self.gen_return(Op::Break, sp);
        }
        Ok(())
    }

    fn gen_next(&mut self, args: &[Node]) -> R<()> {
        let lp = self.sr().loops.iter().rev().find(|l| !matches!(l.kind, LoopKind::Begin | LoopKind::Rescue)).map(|l| (l.kind, l.pc0));
        match lp {
            None => self.raise_error("unexpected next"),
            Some((LoopKind::Normal, pc0)) => {
                for a in args {
                    self.expr(a, false)?;
                }
                self.jmp_to(Op::Jmpuw, pc0)?;
            }
            Some(_) => {
                if args.is_empty() {
                    let sp = self.cursp();
                    self.op1(Op::Loadnil, sp);
                } else {
                    self.gen_retval(args)?;
                }
                let sp = self.cursp();
                self.gen_return(Op::Return, sp);
            }
        }
        Ok(())
    }

    fn gen_case(&mut self, n: &Case, val: bool) -> R<()> {
        let mut head = None;
        let mut ends = Vec::new();
        if let Some(e) = &n.expr {
            head = Some(self.cursp());
            self.expr(e, true)?;
        }
        for w in &n.when_bodies {
            let Node::When(w) = w else { return self.err("bad when clause") };
            let mut hits = Vec::new();
            for cond in &w.patterns {
                let splat = matches!(cond, Node::Splat(_));
                match cond {
                    Node::Splat(s) => self.gen_opt(s.value.as_deref(), true)?,
                    other => self.expr(other, true)?,
                }
                if let Some(h) = head {
                    let sp = self.cursp();
                    self.mov(sp, h);
                    self.touch(2)?;
                    self.pop();
                    let sp = self.cursp();
                    let m = self.sym(if splat { b"__case_eqq".as_slice() } else { b"===".as_slice() });
                    self.op3(Op::Send, sp, m, 1)?;
                } else {
                    self.pop();
                }
                let sp = self.cursp();
                hits.push(self.jmp2(Op::Jmpif, sp));
            }
            let miss = self.jmp(Op::Jmp);
            self.dispatch_all(hits)?;
            self.gen_opt(w.body.as_deref(), val)?;
            if val {
                self.pop();
            }
            ends.push(self.jmp(Op::Jmp));
            self.dispatch(miss)?;
        }
        if let Some(e) = &n.else_body {
            self.expr(e, val)?;
            if val {
                self.pop();
            }
            ends.push(self.jmp(Op::Jmp));
        }
        if val {
            let pos = self.cursp();
            self.op1(Op::Loadnil, pos);
            self.dispatch_all(ends)?;
            if head.is_some() {
                self.pop();
            }
            let at = self.cursp();
            if at != pos {
                self.mov(at, pos);
            }
            self.push()?;
        } else {
            self.dispatch_all(ends)?;
            if head.is_some() {
                self.pop();
            }
        }
        Ok(())
    }

    fn gen_rescue(&mut self, n: &Rescue, val: bool) -> R<()> {
        self.loop_push(LoopKind::Begin);
        let l = self.pc();
        self.loop_top().pc0 = l;
        let ent = self.catch_new();
        let begin = self.pc();
        self.gen_opt(n.body.as_deref(), true)?;
        self.pop();
        self.loop_top().kind = LoopKind::Rescue;
        let end = self.pc();
        let noexc = self.jmp(Op::Jmp);
        let target = self.pc();
        self.catch_set(ent, CatchType::Rescue, begin, end, target);
        let mut exend = Vec::new();
        let exc = self.cursp();
        self.op1(Op::Except, exc);
        self.push()?;
        let mut pos1 = NO_JUMP;
        for rb in &n.rescue_bodies {
            let Node::RescueBody(rb) = rb else { return self.err("bad rescue clause") };
            self.dispatch(pos1)?;
            let mut hits = Vec::new();
            let classes: Vec<&Node> = match rb.exc_list.as_deref() {
                None => Vec::new(),
                Some(Node::Array(a)) => a.elements.iter().collect(),
                Some(other) => vec![other],
            };
            if classes.is_empty() {
                let sp = self.cursp();
                self.touch(1)?;
                let s = self.sym(b"StandardError");
                self.op2(Op::Getconst, sp, s);
                self.op2(Op::Rescue, exc, sp);
                hits.push(self.jmp2(Op::Jmpif, sp));
            } else {
                for c in classes {
                    if let Node::Splat(s) = c {
                        self.gen_opt(s.value.as_deref(), true)?;
                        let sp = self.cursp();
                        self.mov(sp, exc);
                        self.touch(2)?;
                        self.pop();
                        let sp = self.cursp();
                        let m = self.sym(b"__case_eqq");
                        self.op3(Op::Send, sp, m, 1)?;
                    } else {
                        self.expr(c, true)?;
                        self.pop();
                        let sp = self.cursp();
                        self.op2(Op::Rescue, exc, sp);
                    }
                    let sp = self.cursp();
                    hits.push(self.jmp2(Op::Jmpif, sp));
                }
            }
            pos1 = self.jmp(Op::Jmp);
            self.dispatch_all(hits)?;
            self.pop();
            if let Some(var) = rb.exc_var.as_deref() {
                self.gen_assign(var, Some(exc), false)?;
            }
            self.gen_opt(rb.body.as_deref(), val)?;
            if val {
                self.pop();
            }
            exend.push(self.jmp(Op::Jmp));
            self.push()?;
        }
        if pos1 != NO_JUMP {
            self.dispatch(pos1)?;
            self.op1(Op::Raiseif, exc);
        }
        self.pop();
        self.dispatch(noexc)?;
        match n.else_.as_deref() {
            Some(e) => self.expr(e, val)?,
            None => {
                if val {
                    self.push()?;
                }
            }
        }
        self.dispatch_all(exend)?;
        self.loop_pop(false)
    }

    fn gen_ensure(&mut self, body: Option<&Node>, ensure: Option<&Node>, val: bool) -> R<()> {
        if ensure.is_none() {
            return self.gen_opt(body, val);
        }
        let ent = self.catch_new();
        let begin = self.pc();
        self.gen_opt(body, val)?;
        // the reference's layout: one register between the value and the pending exception
        self.push()?;
        let end = self.pc();
        self.push()?;
        let exc = self.cursp();
        self.op1(Op::Except, exc);
        self.push()?;
        self.gen_opt(ensure, false)?;
        self.pop();
        self.op1(Op::Raiseif, exc);
        self.pop_n(2);
        self.catch_set(ent, CatchType::Ensure, begin, end, end);
        Ok(())
    }

    fn gen_flip_flop(&mut self, left: Option<&Node>, right: Option<&Node>, inclusive: bool, at: usize, val: bool) -> R<()> {
        let state = flip_flop_name(at);
        // if state: (state = !right); result true   else: if left: state = true; (inclusive: state = !right); result true; else false
        let res = self.cursp();
        self.gen_lvar(&state)?;
        self.pop();
        let in_range = self.jmp2(Op::Jmpif, res);
        self.gen_opt(left, true)?;
        self.pop();
        let miss = self.jmp2(Op::Jmpnot, res);
        self.op1(Op::Loadtrue, res);
        self.assign_lvar(&state, res)?;
        let mut done = Vec::new();
        if !inclusive {
            done.push(self.jmp(Op::Jmp));
        }
        self.dispatch(in_range)?;
        self.gen_opt(right, true)?;
        self.pop();
        let keep = self.jmp2(Op::Jmpnot, res);
        self.op1(Op::Loadfalse, res);
        self.assign_lvar(&state, res)?;
        self.dispatch(keep)?;
        self.dispatch_all(done)?;
        self.op1(Op::Loadtrue, res);
        let end = self.jmp(Op::Jmp);
        self.dispatch(miss)?;
        self.op1(Op::Loadfalse, res);
        self.dispatch(end)?;
        if val {
            self.push()?;
        }
        Ok(())
    }

    fn gen_for(&mut self, n: &For, val: bool) -> R<()> {
        self.expr(&n.iteratee, true)?;
        let start = n.expression_l.begin;
        self.open(Kind::For, vec![Local { name: b"\0for".to_vec(), at: start }], start);
        self.opw(Op::Enter, 0x40000);
        match &*n.iterator {
            Node::Mlhs(m) => self.gen_massign_items(&m.items, 1, false)?,
            other => self.gen_assign(other, Some(1), false)?,
        }
        self.loop_push(LoopKind::For);
        let l = self.pc();
        self.loop_top().pc1 = l;
        self.op0(Op::Nop);
        self.gen_opt(n.body.as_deref(), true)?;
        self.pop();
        let sp = self.cursp();
        self.gen_return(Op::Return, sp);
        self.loop_pop(false)?;
        let idx = self.close()?.expect("for body");
        let sp = self.cursp();
        self.op2(Op::Block, sp, idx);
        self.touch(1)?;
        self.pop();
        let sp = self.cursp();
        let each = self.sym(b"each");
        self.op3(Op::Sendb, sp, each, 0)?;
        if val {
            self.push()?;
        }
        Ok(())
    }

    // ---- definitions -------------------------------------------------------------------

    fn scope_body(&mut self, body: Option<&Node>, start: usize) -> R<usize> {
        let lv = self.collect_locals(body, start, Kind::Class, Vec::new());
        self.open(Kind::Class, lv, start);
        self.gen_opt(body, true)?;
        let sp = self.cursp() - 1;
        self.gen_return(Op::Return, sp);
        Ok(self.close()?.expect("class body"))
    }

    fn gen_cpath(&mut self, name: &Node) -> R<()> {
        match name {
            Node::Const(c) => match c.scope.as_deref() {
                None => self.simple(Op::Loadnil, true),
                Some(Node::Cbase(_)) => self.simple(Op::Oclass, true),
                Some(s) => self.expr(s, true),
            },
            _ => self.err("invalid class path"),
        }
    }

    fn const_name(name: &Node) -> &str {
        match name {
            Node::Const(c) => &c.name,
            _ => "",
        }
    }

    fn gen_class(&mut self, n: &Class, val: bool) -> R<()> {
        self.gen_cpath(&n.name)?;
        self.gen_opt(n.superclass.as_deref(), true)?;
        self.pop_n(2);
        let idx = self.sym(Self::const_name(&n.name).as_bytes());
        let sp = self.cursp();
        self.op2(Op::Class, sp, idx);
        match n.body.as_deref() {
            None => self.op1(Op::Loadnil, sp),
            Some(b) => {
                let i = self.scope_body(Some(b), n.expression_l.begin)?;
                self.op2(Op::Exec, sp, i);
            }
        }
        if val {
            self.push()?;
        }
        Ok(())
    }

    fn gen_module(&mut self, n: &Module, val: bool) -> R<()> {
        self.gen_cpath(&n.name)?;
        self.pop();
        let idx = self.sym(Self::const_name(&n.name).as_bytes());
        let sp = self.cursp();
        self.op2(Op::Module, sp, idx);
        match n.body.as_deref() {
            None => self.op1(Op::Loadnil, sp),
            Some(b) => {
                let i = self.scope_body(Some(b), n.expression_l.begin)?;
                self.op2(Op::Exec, sp, i);
            }
        }
        if val {
            self.push()?;
        }
        Ok(())
    }

    fn gen_def(&mut self, definee: Option<&Node>, name: &str, args: Option<&Node>, body: Option<&Node>, start: usize, val: bool) -> R<()> {
        let mid = self.sym(name.as_bytes());
        let idx = self.lambda_body(args, body, false, 0, start)?;
        let sp = self.cursp();
        match definee {
            None => {
                if idx <= 0xff {
                    self.op3(Op::Tdef, sp, mid, idx)?;
                } else {
                    self.op1(Op::Tclass, sp);
                    self.op2(Op::Method, sp + 1, idx);
                    self.touch(2)?;
                    self.op2(Op::Def, sp, mid);
                }
            }
            Some(d) => {
                self.expr(d, true)?;
                self.pop();
                if idx <= 0xff {
                    self.op3(Op::Sdef, sp, mid, idx)?;
                } else {
                    self.op1(Op::Sclass, sp);
                    self.op2(Op::Method, sp + 1, idx);
                    self.touch(2)?;
                    self.op2(Op::Def, sp, mid);
                }
            }
        }
        if val {
            self.push()?;
        }
        Ok(())
    }

    /// Builds a method or block body; returns its child index in the current scope.
    fn lambda_body(&mut self, args: Option<&Node>, body: Option<&Node>, blk: bool, numargs: u8, start: usize) -> R<usize> {
        let kind = if blk { Kind::Block } else { Kind::Def };
        let params: &[Node] = match args {
            Some(Node::Args(a)) => &a.args,
            Some(other) => core::slice::from_ref(other),
            None => &[],
        };
        let mut req: Vec<&Node> = Vec::new();
        let mut opt: Vec<&Optarg> = Vec::new();
        let mut rest: Option<Option<&str>> = None;
        let mut post: Vec<&Node> = Vec::new();
        let mut kws: Vec<&Node> = Vec::new();
        let mut kwrest: Option<Option<&str>> = None;
        let mut blockarg: Option<Option<&str>> = None;
        let mut shadow: Vec<&str> = Vec::new();
        for p in params {
            match p {
                Node::Arg(_) | Node::Mlhs(_) | Node::Procarg0(_) => {
                    if rest.is_some() || !opt.is_empty() {
                        post.push(p);
                    } else {
                        req.push(p);
                    }
                }
                Node::Optarg(o) => opt.push(o),
                Node::Restarg(r) => rest = Some(r.name.as_deref()),
                Node::Kwarg(_) | Node::Kwoptarg(_) => kws.push(p),
                Node::Kwrestarg(k) => kwrest = Some(k.name.as_deref()),
                Node::Kwnilarg(_) => {}
                Node::Blockarg(b) => blockarg = Some(b.name.as_deref()),
                Node::Shadowarg(s) => shadow.push(&s.name),
                Node::ForwardArg(_) => return self.err("argument forwarding (...) is not supported"),
                other => return self.err(format!("unsupported parameter {}", node_name(other))),
            }
        }
        // `|a|` arrives as Procarg0 with one Arg; `|(a, b)|` as Procarg0 with several.
        let single_name = |p: &Node| -> Option<String> {
            match p {
                Node::Arg(a) => Some(a.name.clone()),
                Node::Procarg0(p0) if p0.args.len() == 1 => match &p0.args[0] {
                    Node::Arg(a) => Some(a.name.clone()),
                    _ => None,
                },
                _ => None,
            }
        };
        let destructure = |p: &Node| -> Option<Vec<Node>> {
            match p {
                Node::Mlhs(m) => Some(m.items.clone()),
                Node::Procarg0(p0) if !(p0.args.len() == 1 && matches!(p0.args[0], Node::Arg(_))) => Some(p0.args.clone()),
                _ => None,
            }
        };
        let ruby18_block = blk && self.dialect == Dialect::Ruby18;
        // In Ruby 1.8 a block parameter named like a visible outer local assigns to it.
        let outer_param = |g: &Self, name: &str| -> bool { ruby18_block && g.search_up(name.as_bytes(), g.scopes.len(), start).is_some() };
        let mut lv: Vec<Local> = Vec::new();
        let mut outer_bound: Vec<(usize, String)> = Vec::new();
        let at = start;
        let push_name = |lv: &mut Vec<Local>, name: &[u8]| lv.push(Local { name: name.to_vec(), at });
        for p in &req {
            match single_name(p) {
                Some(n) if outer_param(self, &n) => {
                    outer_bound.push((lv.len() + 1, n.clone()));
                    { let nm = format!("\0p{}", lv.len()); push_name(&mut lv, nm.as_bytes()); }
                }
                Some(n) => push_name(&mut lv, n.as_bytes()),
                None => { let nm = format!("\0m{}", lv.len()); push_name(&mut lv, nm.as_bytes()) }
            }
        }
        for o in &opt {
            push_name(&mut lv, o.name.as_bytes());
        }
        if let Some(r) = rest {
            push_name(&mut lv, r.unwrap_or("*").as_bytes());
        }
        for p in &post {
            match single_name(p) {
                Some(n) => push_name(&mut lv, n.as_bytes()),
                None => { let nm = format!("\0m{}", lv.len()); push_name(&mut lv, nm.as_bytes()) }
            }
        }
        let ka = kws.len();
        let kd = kwrest.is_some();
        let has_params = !params.is_empty() || numargs > 0;
        if numargs > 0 {
            for i in 1..=numargs {
                push_name(&mut lv, format!("_{i}").as_bytes());
            }
        }
        if ka > 0 || kd {
            push_name(&mut lv, kwrest.flatten().unwrap_or("**").as_bytes());
        }
        push_name(&mut lv, b"\0blk");
        let mut block_reg = 0;
        if let Some(b) = blockarg {
            push_name(&mut lv, b.unwrap_or("&").as_bytes());
            block_reg = lv.len();
        }
        for k in &kws {
            match k {
                Node::Kwarg(k) => push_name(&mut lv, k.name.as_bytes()),
                Node::Kwoptarg(k) => push_name(&mut lv, k.name.as_bytes()),
                _ => {}
            }
        }
        let mut destructured: Vec<(usize, Vec<Node>)> = Vec::new();
        for (i, p) in req.iter().enumerate() {
            if let Some(items) = destructure(p) {
                destructured.push((i + 1, items));
            }
        }
        for (i, p) in post.iter().enumerate() {
            if let Some(items) = destructure(p) {
                destructured.push((req.len() + opt.len() + rest.is_some() as usize + i + 1, items));
            }
        }
        for s in &shadow {
            push_name(&mut lv, s.as_bytes());
        }
        let _ = has_params;
        // Locals named in destructured parameters, optional defaults and the body.
        let lv = {
            let base = lv;
            let visible = |n: &[u8]| !blk && false || (blk && self.search_up(n, self.scopes.len(), start).is_some());
            let mut c = Collector { out: base, hard: !blk, start, visible: &visible };
            for (_, items) in &destructured {
                for it in items {
                    declare_target(&mut c, it);
                }
            }
            for o in &opt {
                collect(Some(&o.default), &mut c);
            }
            for k in &kws {
                if let Node::Kwoptarg(k) = k {
                    collect(Some(&k.default), &mut c);
                }
            }
            collect(body, &mut c);
            c.out
        };
        self.open(kind, lv, start);
        self.s().mscope = !blk;
        if blk {
            self.loop_push(LoopKind::Block);
            let l = self.pc();
            self.loop_top().pc0 = l;
        }
        let ma = req.len();
        let oa = opt.len();
        let ra = rest.is_some() as u32;
        let pa = post.len();
        if ma > 0x1f || oa > 0x1f || pa > 0x1f || ka > 0x1f {
            return self.err("too many formal arguments");
        }
        if numargs > 0 && params.is_empty() {
            self.opw(Op::Enter, (numargs as u32 & 0x1f) << 18);
            self.s().ainfo = ((numargs as u16) & 0x3f) << 7;
        } else {
            let aspec = ((ma as u32 & 0x1f) << 18)
                | ((oa as u32 & 0x1f) << 13)
                | (ra << 12)
                | ((pa as u32 & 0x1f) << 7)
                | ((ka as u32 & 0x1f) << 2)
                | ((kd as u32) << 1)
                | blockarg.is_some() as u32;
            self.opw(Op::Enter, aspec);
            self.s().ainfo = ((((ma + oa) & 0x3f) as u16) << 7) | ((ra as u16 & 1) << 6) | (((pa & 0x1f) as u16) << 1) | ((ka > 0 || kd) as u16);
            if oa > 0 {
                let mut table = Vec::new();
                for _ in 0..=oa {
                    table.push(self.jmp(Op::Jmp));
                }
                for (i, o) in opt.iter().enumerate() {
                    self.dispatch(table[i])?;
                    self.expr(&o.default, true)?;
                    self.pop();
                    let idx = self.lv_idx(o.name.as_bytes()).expect("optional parameter");
                    let sp = self.cursp();
                    self.mov(idx, sp);
                }
                self.dispatch(table[oa])?;
            }
            for k in &kws {
                let (name, default) = match k {
                    Node::Kwarg(k) => (k.name.as_bytes(), None),
                    Node::Kwoptarg(k) => (k.name.as_bytes(), Some(&*k.default)),
                    _ => continue,
                };
                let idx = self.lv_idx(name).expect("keyword parameter");
                let ksym = self.sym(name);
                let mut skip = NO_JUMP;
                if let Some(d) = default {
                    self.op2(Op::KeyP, idx, ksym);
                    let has = self.jmp2(Op::Jmpif, idx);
                    self.expr(d, true)?;
                    self.pop();
                    let sp = self.cursp();
                    self.mov(idx, sp);
                    skip = self.jmp(Op::Jmp);
                    self.dispatch(has)?;
                }
                self.op2(Op::Karg, idx, ksym);
                self.dispatch(skip)?;
            }
            if ka > 0 && !kd {
                self.op0(Op::Keyend);
            }
            if block_reg > 0 {
                self.mov(block_reg, block_reg - 1);
            }
            for (pos, items) in &destructured {
                self.gen_massign_items(items, *pos, false)?;
            }
            for (reg, name) in &outer_bound {
                self.assign_lvar(name.as_bytes(), *reg)?;
            }
        }
        self.gen_opt(body, true)?;
        self.pop();
        let sp = self.cursp();
        self.gen_return(Op::Return, sp);
        if blk {
            self.loop_pop(false)?;
        }
        Ok(self.close()?.expect("lambda body"))
    }

    fn gen_defined(&mut self, value: &Node, val: bool) -> R<()> {
        if !val {
            return Ok(());
        }
        let ty: Option<&str> = match value {
            Node::Int(_) | Node::Float(_) | Node::Rational(_) | Node::Complex(_) | Node::Str(_) | Node::Dstr(_) | Node::Heredoc(_) | Node::Xstr(_) | Node::Sym(_) | Node::Dsym(_) | Node::Regexp(_) | Node::Array(_) | Node::Hash(_) | Node::Nil(_) | Node::True(_) | Node::False(_) | Node::Irange(_) | Node::Erange(_) | Node::Defined(_) | Node::File(_) | Node::Line(_) | Node::Encoding(_) => Some("expression"),
            Node::Self_(_) => Some("self"),
            Node::Lvar(_) => Some("local-variable"),
            Node::Lvasgn(_) | Node::Ivasgn(_) | Node::Gvasgn(_) | Node::Cvasgn(_) | Node::Casgn(_) | Node::Masgn(_) | Node::OpAsgn(_) | Node::OrAsgn(_) | Node::AndAsgn(_) => Some("assignment"),
            Node::Begin(b) if b.statements.len() == 1 => return self.gen_defined(&b.statements[0], val),
            _ => None,
        };
        if let Some(t) = ty {
            let sp = self.cursp();
            let idx = self.str_lit(t.as_bytes());
            self.op2(Op::String, sp, idx);
            return self.push();
        }
        let (helper, a1, a2): (&[u8], Option<Vec<u8>>, Option<Vec<u8>>) = match value {
            Node::Ivar(n) => (b"__defined_ivar?", Some(n.name.clone().into_bytes()), None),
            Node::Gvar(n) => (b"__defined_gvar?", Some(n.name.clone().into_bytes()), None),
            Node::Cvar(n) => (b"__defined_cvar?", Some(n.name.clone().into_bytes()), None),
            Node::Const(n) => match n.scope.as_deref() {
                None => (b"__defined_const?", Some(n.name.clone().into_bytes()), None),
                Some(Node::Const(p)) if p.scope.is_none() => (b"__defined_const_path?", Some(p.name.clone().into_bytes()), Some(n.name.clone().into_bytes())),
                _ => (b"", None, None),
            },
            Node::Yield(_) => (b"__defined_yield?", None, None),
            Node::Super(_) | Node::ZSuper(_) => (b"__defined_super?", None, None),
            Node::Send(n) if n.recv.is_none() => (b"__defined_method?", Some(n.method_name.clone().into_bytes()), None),
            Node::Send(n) => {
                // `defined?(recv.m)`: evaluate the receiver and ask it.
                let recv = n.recv.as_deref().expect("receiver");
                return self.gen_defined_send(recv, n.method_name.as_bytes());
            }
            _ => (b"", None, None),
        };
        let sp = self.cursp();
        if helper.is_empty() {
            self.op1(Op::Loadnil, sp);
            return self.push();
        }
        self.op1(Op::Loadself, sp);
        let h = self.sym(helper);
        match (a1, a2) {
            (Some(x), Some(y)) => {
                let xs = self.sym(&x);
                let ys = self.sym(&y);
                self.op2(Op::Loadsym, sp + 1, xs);
                self.op2(Op::Loadsym, sp + 2, ys);
                self.touch(4)?;
                self.op3(Op::Ssend, sp, h, 2)?;
            }
            (Some(x), None) => {
                let xs = self.sym(&x);
                self.op2(Op::Loadsym, sp + 1, xs);
                self.touch(3)?;
                self.op3(Op::Ssend, sp, h, 1)?;
            }
            _ => {
                self.touch(2)?;
                self.op2(Op::Ssend0, sp, h);
            }
        }
        self.push()
    }

    /// `defined?(recv.m)`: "method" when the receiver responds to `m`, else nil. A failing
    /// receiver also answers nil.
    fn gen_defined_send(&mut self, recv: &Node, name: &[u8]) -> R<()> {
        let res = self.cursp();
        self.loop_push(LoopKind::Begin);
        let ent = self.catch_new();
        let begin = self.pc();
        self.expr(recv, true)?;
        let sp = self.cursp();
        let ms = self.sym(name);
        self.op2(Op::Loadsym, sp, ms);
        self.touch(2)?;
        let r = self.sym(b"respond_to?");
        self.op3(Op::Send, res, r, 1)?;
        self.pop();
        let no = self.jmp2(Op::Jmpnot, res);
        let idx = self.str_lit(b"method");
        self.op2(Op::String, res, idx);
        let end = self.pc();
        let done = self.jmp(Op::Jmp);
        let tgt = self.pc();
        self.catch_set(ent, CatchType::Rescue, begin, end, tgt);
        self.loop_top().kind = LoopKind::Rescue;
        self.op1(Op::Except, res);
        self.dispatch(no)?;
        self.op1(Op::Loadnil, res);
        self.dispatch(done)?;
        self.loop_pop(false)?;
        self.push()
    }
}

#[derive(Clone, Copy)]
enum OpKind<'a> {
    Op(&'a str),
    Or,
    And,
}

/// Declares the names an mlhs parameter binds.
fn declare_target(c: &mut Collector<'_>, node: &Node) {
    use lib_ruby_parser::traverse::visitor::Visitor;
    match node {
        Node::Arg(a) => {
            if !c.out.iter().any(|l| l.name == a.name.as_bytes()) {
                c.out.push(Local { name: a.name.as_bytes().to_vec(), at: a.expression_l.begin });
            }
        }
        Node::Restarg(r) => {
            if let Some(n) = &r.name {
                if !c.out.iter().any(|l| l.name == n.as_bytes()) {
                    c.out.push(Local { name: n.as_bytes().to_vec(), at: r.expression_l.begin });
                }
            }
        }
        Node::Mlhs(m) => {
            for i in &m.items {
                declare_target(c, i);
            }
        }
        other => c.visit(other),
    }
}

fn node_name(n: &Node) -> String {
    let dbg = format!("{n:?}");
    dbg.split(['(', ' ', '{']).next().unwrap_or("node").to_owned()
}

