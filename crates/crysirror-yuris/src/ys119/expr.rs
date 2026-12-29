// SPDX-License-Identifier: MPL-2.0
//! Variables and the three text-expression parsers of the version-119 engine.
//!
//! Expressions are `+ - * /` with parentheses over decimal literals and
//! `@NNNNN` variables, optionally indexed `@NNNNN(i, j)`. Ids below 1000 are
//! engine values. The integer parser works in 64 bits; the float parser
//! narrows scalar reads through `f32` as the original does; division by zero
//! leaves the left operand unchanged in both. A trailing operator ends the
//! expression with the value computed so far.
use super::program::{Global, VARIABLES, Value};
use anyhow::{Context, Result, bail, ensure};

pub(super) const MAX_DIMS: usize = 9;
const MAX_ELEMENTS: usize = 1 << 22;
const MAX_INDICES: usize = 32;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Cells {
    Int(Vec<i32>),
    Float(Vec<f64>),
    Lint(Vec<i64>),
}
impl Cells {
    fn len(&self) -> usize {
        match self {
            Self::Int(v) => v.len(),
            Self::Float(v) => v.len(),
            Self::Lint(v) => v.len(),
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Var {
    pub cells: Cells,
    /// Declared extents; empty for a scalar.
    pub dims: Vec<u32>,
}
impl Default for Var {
    fn default() -> Self {
        Self { cells: Cells::Int(vec![0]), dims: vec![] }
    }
}

/// Values the engine computes on read: ids 1..999 in integer context and
/// the `@00000(i)` clock fields.
pub(super) trait System {
    fn int(&self, id: u32) -> i64;
    fn clock(&self, field: i64) -> i64;
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Store {
    pub vars: Vec<Var>,
}
impl Default for Store {
    fn default() -> Self {
        Self { vars: vec![Var::default(); VARIABLES] }
    }
}

fn elements(dims: &[u32]) -> Result<usize> {
    dims.iter().try_fold(1usize, |n, &d| {
        n.checked_mul(d as usize)
            .filter(|&n| n <= MAX_ELEMENTS)
            .context("YSTB 119 array too large")
    })
}
/// Row-major offset of the given (possibly shorter) index list.
/// The full index of flat cell `i` (row-major, like [`flat`]); a scalar's
/// only cell has the empty index.
pub(super) fn unflatten(dims: &[u32], mut i: usize) -> Vec<i64> {
    let mut out = vec![0i64; dims.len()];
    for k in (0..dims.len()).rev() {
        let d = dims[k].max(1) as usize;
        out[k] = (i % d) as i64;
        i /= d;
    }
    out
}

fn flat(dims: &[u32], index: &[i64]) -> Result<usize> {
    ensure!(index.len() <= MAX_DIMS, "YSTB 119 index count");
    for (k, &i) in index.iter().enumerate() {
        let extent = dims.get(k).copied().unwrap_or(0);
        ensure!(
            (0..i64::from(extent)).contains(&i),
            "YSTB 119 index {i} out of range {extent}"
        );
    }
    let mut at = 0usize;
    for (k, &i) in index.iter().enumerate() {
        let span: usize = dims[k + 1..index.len()].iter().map(|&d| d as usize).product();
        at += i as usize * span;
    }
    Ok(at)
}

impl Store {
    pub fn load(&mut self, globals: &[Global]) -> Result<()> {
        for g in globals {
            self.declare(g.id, g.kind, &g.dims, g.value)?;
        }
        Ok(())
    }
    fn var(&self, id: u32) -> Result<&Var> {
        self.vars.get(id as usize).context("YSTB 119 variable id out of range")
    }
    /// INT/FLOAT/LINT and `ysh.dat`: (re)allocate and fill every element.
    pub fn declare(&mut self, id: u32, kind: u8, dims: &[u32], value: Value) -> Result<()> {
        ensure!((id as usize) < VARIABLES, "YSTB 119 variable id {id}");
        ensure!(dims.len() <= MAX_DIMS && dims.iter().all(|&d| d > 0), "YSTB 119 declaration extents");
        let n = elements(dims)?;
        let (i, f) = match value {
            Value::Int(v) => (v, v as f64),
            Value::Float(v) => (v as i64, v),
        };
        self.vars[id as usize] = Var {
            cells: match kind {
                0 => Cells::Int(vec![i as i32; n]),
                1 => Cells::Float(vec![f; n]),
                2 => Cells::Lint(vec![i; n]),
                k => bail!("YSTB 119 variable kind {k}"),
            },
            dims: dims.to_vec(),
        };
        Ok(())
    }
    pub fn kind(&self, id: u32) -> Result<u8> {
        Ok(match self.var(id)?.cells {
            Cells::Int(_) => 0,
            Cells::Float(_) => 1,
            Cells::Lint(_) => 2,
        })
    }
    pub fn dims(&self, id: u32) -> Result<&[u32]> {
        Ok(&self.var(id)?.dims)
    }
    /// LET: apply `op` (0 `=`, 1 `+=`, 2 `-=`, 3 `*=`, 4 `/=`) at an element.
    /// Integer stores truncate to the slot width; `/=` by zero is ignored.
    pub fn assign(&mut self, id: u32, index: &[i64], op: u32, int: i64, float: f64) -> Result<()> {
        ensure!(op <= 4, "YSTB 119 assignment operator {op}");
        let v = self.vars.get_mut(id as usize).context("YSTB 119 variable id out of range")?;
        let at = flat(if index.is_empty() { &[] } else { &v.dims }, index)?;
        ensure!(at < v.cells.len(), "YSTB 119 element out of range");
        fn apply<T: Copy>(cell: &mut T, op: u32, rhs: T, zero: bool, f: [fn(T, T) -> T; 4]) {
            *cell = match op {
                0 => rhs,
                1..=3 => f[op as usize - 1](*cell, rhs),
                4 if !zero => f[3](*cell, rhs),
                _ => *cell,
            }
        }
        match &mut v.cells {
            Cells::Int(c) => apply(
                &mut c[at],
                op,
                int as i32,
                int as i32 == 0,
                [i32::wrapping_add, i32::wrapping_sub, i32::wrapping_mul, i32::wrapping_div],
            ),
            Cells::Lint(c) => apply(
                &mut c[at],
                op,
                int,
                int == 0,
                [i64::wrapping_add, i64::wrapping_sub, i64::wrapping_mul, i64::wrapping_div],
            ),
            Cells::Float(c) => apply(
                &mut c[at],
                op,
                float,
                float == 0.0,
                [|a, b| a + b, |a, b| a - b, |a, b| a * b, |a, b| a / b],
            ),
        }
        Ok(())
    }
    pub fn int(&self, id: u32, index: &[i64]) -> Result<i64> {
        let v = self.var(id)?;
        let at = flat(&v.dims, index)?;
        Ok(match &v.cells {
            Cells::Int(c) => i64::from(*c.get(at).context("YSTB 119 element out of range")?),
            Cells::Lint(c) => *c.get(at).context("YSTB 119 element out of range")?,
            Cells::Float(_) => bail!("YSTB 119 variable {id} is a float in an integer expression"),
        })
    }
    fn float(&self, id: u32, index: &[i64]) -> Result<f64> {
        let v = self.var(id)?;
        let at = flat(&v.dims, index)?;
        let narrow = |x: f64| f64::from(x as f32);
        Ok(match &v.cells {
            Cells::Int(c) => narrow(f64::from(*c.get(at).context("YSTB 119 element out of range")?)),
            Cells::Lint(c) => narrow(*c.get(at).context("YSTB 119 element out of range")? as f64),
            // Only scalar double reads pass through the single-precision cast.
            Cells::Float(c) => {
                let x = *c.get(at).context("YSTB 119 element out of range")?;
                if index.is_empty() { narrow(x) } else { x }
            }
        })
    }
    /// The index-list parser's element read: doubles truncate toward zero.
    fn index_value(&self, id: u32, index: &[i64]) -> Result<i64> {
        let v = self.var(id)?;
        let at = flat(&v.dims, index)?;
        Ok(match &v.cells {
            Cells::Int(c) => i64::from(*c.get(at).context("YSTB 119 element out of range")?),
            Cells::Lint(c) => i64::from(*c.get(at).context("YSTB 119 element out of range")? as i32),
            Cells::Float(c) => *c.get(at).context("YSTB 119 element out of range")? as i32 as i64,
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Grammar {
    Int,
    Float,
    Index,
}
struct Parser<'a> {
    src: &'a [u8],
    at: usize,
    tok: Vec<u8>,
    grammar: Grammar,
    store: &'a Store,
    sys: &'a dyn System,
    depth: usize,
    /// Index-list parser: the last completed outer index list.
    list: Vec<i64>,
}
impl<'a> Parser<'a> {
    fn new(src: &'a [u8], grammar: Grammar, store: &'a Store, sys: &'a dyn System) -> Self {
        let mut p = Self { src, at: 0, tok: vec![], grammar, store, sys, depth: 0, list: vec![] };
        p.next();
        p
    }
    /// Returns false at the end of the text.
    fn next(&mut self) -> bool {
        self.tok.clear();
        while matches!(self.src.get(self.at), Some(b' ' | b'\t')) {
            self.at += 1;
        }
        let Some(&c) = self.src.get(self.at) else {
            return false;
        };
        if c.is_ascii_digit() {
            loop {
                while let Some(&d) = self.src.get(self.at).filter(|d| d.is_ascii_digit()) {
                    self.tok.push(d);
                    self.at += 1;
                }
                // Integer tokens stop at '.'; the other parsers keep decimals.
                if self.grammar == Grammar::Int || self.src.get(self.at) != Some(&b'.') {
                    break;
                }
                self.tok.push(b'.');
                self.at += 1;
            }
        } else if c != b'.' || self.grammar == Grammar::Int {
            self.tok.push(c);
            self.at += 1;
        }
        true
    }
    fn is(&self, c: u8) -> bool {
        self.tok.first() == Some(&c)
    }
    fn digits(&self) -> bool {
        self.tok.first().is_some_and(u8::is_ascii_digit)
    }
    fn number(&self) -> i64 {
        // atol/_atoi64: leading digits, saturating like the C runtime.
        self.tok
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .fold(0i64, |n, &d| n.saturating_mul(10).saturating_add(i64::from(d - b'0')))
    }
    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        ensure!(self.depth <= MAX_DEPTH, "YSTB 119 expression nesting");
        Ok(())
    }
}

/// One of the three grammars, specialized by value type.
trait Num: Copy + std::ops::Neg<Output = Self> {
    fn add(self, o: Self) -> Self;
    fn sub(self, o: Self) -> Self;
    fn mul(self, o: Self) -> Self;
    fn div(self, o: Self) -> Self;
    fn zero(self) -> bool;
    fn factor(p: &mut Parser) -> Result<Self>;
}
impl Num for i64 {
    fn add(self, o: Self) -> Self {
        self.wrapping_add(o)
    }
    fn sub(self, o: Self) -> Self {
        self.wrapping_sub(o)
    }
    fn mul(self, o: Self) -> Self {
        self.wrapping_mul(o)
    }
    fn div(self, o: Self) -> Self {
        self.wrapping_div(o)
    }
    fn zero(self) -> bool {
        self == 0
    }
    fn factor(p: &mut Parser) -> Result<Self> {
        if p.digits() {
            let n = p.number();
            p.next();
            return Ok(if p.grammar == Grammar::Index { i64::from(n as i32) } else { n });
        }
        if p.is(b'(') {
            p.next();
            let v = expr::<i64>(p)?;
            p.next();
            return Ok(v);
        }
        if !p.is(b'@') {
            return Ok(0);
        }
        p.next();
        let id = p.number();
        ensure!((0..VARIABLES as i64).contains(&id), "YSTB 119 variable id {id}");
        let id = id as u32;
        p.next();
        if !p.is(b'(') {
            if p.grammar == Grammar::Index {
                return p.store.index_value(id, &[]);
            }
            return if id < 1000 { Ok(p.sys.int(id)) } else { p.store.int(id, &[]) };
        }
        let index = indices::<i64>(p)?;
        let v = if p.grammar == Grammar::Index {
            let v = p.store.index_value(id, &index)?;
            p.list = index;
            v
        } else if id < 1000 {
            flat(p.store.dims(id)?, &index)?;
            if id == 0 { p.sys.clock(index_offset(p.store.dims(0)?, &index)) } else { -1 }
        } else {
            p.store.int(id, &index)?
        };
        p.next();
        Ok(v)
    }
}
impl Num for f64 {
    fn add(self, o: Self) -> Self {
        self + o
    }
    fn sub(self, o: Self) -> Self {
        self - o
    }
    fn mul(self, o: Self) -> Self {
        self * o
    }
    fn div(self, o: Self) -> Self {
        self / o
    }
    fn zero(self) -> bool {
        self == 0.0
    }
    fn factor(p: &mut Parser) -> Result<Self> {
        if p.digits() {
            let v = std::str::from_utf8(&p.tok)
                .ok()
                .and_then(|s| {
                    // atof stops at a second '.'.
                    let end = s.char_indices().filter(|(_, c)| *c == '.').nth(1).map_or(s.len(), |(i, _)| i);
                    s[..end].trim_end_matches('.').parse().ok()
                })
                .unwrap_or(0.0);
            p.next();
            return Ok(v);
        }
        if p.is(b'(') {
            p.next();
            let v = expr::<f64>(p)?;
            p.next();
            return Ok(v);
        }
        if !p.is(b'@') {
            return Ok(0.0);
        }
        p.next();
        let id = p.number();
        ensure!((0..VARIABLES as i64).contains(&id), "YSTB 119 variable id {id}");
        let id = id as u32;
        p.next();
        if !p.is(b'(') {
            return if id < 1000 {
                Ok(if id == 2 { f64::from(std::f64::consts::PI as f32) } else { -1.0 })
            } else {
                p.store.float(id, &[])
            };
        }
        let index = indices::<f64>(p)?.into_iter().map(|v| v as i64).collect::<Vec<_>>();
        let v = if id < 1000 {
            flat(p.store.dims(id)?, &index)?;
            -1.0
        } else {
            p.store.float(id, &index)?
        };
        p.next();
        Ok(v)
    }
}
/// `@00000(i,j)` reads the clock field at the flattened offset.
fn index_offset(dims: &[u32], index: &[i64]) -> i64 {
    flat(dims, index).map_or(-1, |v| v as i64)
}
fn indices<T: Num>(p: &mut Parser) -> Result<Vec<T>> {
    p.enter()?;
    let mut out = Vec::new();
    loop {
        p.next();
        out.push(expr::<T>(p)?);
        ensure!(out.len() <= MAX_INDICES, "YSTB 119 index count");
        if p.is(b')') {
            break;
        }
        ensure!(p.is(b','), "YSTB 119 malformed index list");
    }
    p.depth -= 1;
    Ok(out)
}
fn term<T: Num>(p: &mut Parser) -> Result<T> {
    let mut v = T::factor(p)?;
    while p.is(b'*') || p.is(b'/') {
        let mul = p.is(b'*');
        if !p.next() {
            break;
        }
        let r = T::factor(p)?;
        v = if mul { v.mul(r) } else if r.zero() { v } else { v.div(r) };
    }
    Ok(v)
}
fn expr<T: Num>(p: &mut Parser) -> Result<T> {
    p.enter()?;
    let mut v = if p.is(b'+') {
        p.next();
        term::<T>(p)?
    } else if p.is(b'-') {
        p.next();
        -term::<T>(p)?
    } else {
        term::<T>(p)?
    };
    while p.is(b'+') || p.is(b'-') {
        let add = p.is(b'+');
        if !p.next() {
            break;
        }
        let r = term::<T>(p)?;
        v = if add { v.add(r) } else { v.sub(r) };
    }
    p.depth -= 1;
    Ok(v)
}

/// Evaluate an argument by its kind: 0 integer grammar, otherwise the float
/// grammar truncated toward zero.
pub(super) fn int(src: &[u8], kind: u8, store: &Store, sys: &dyn System) -> Result<i64> {
    if kind == 0 {
        expr::<i64>(&mut Parser::new(src, Grammar::Int, store, sys))
    } else {
        Ok(expr::<f64>(&mut Parser::new(src, Grammar::Float, store, sys))? as i64)
    }
}
pub(super) fn float(src: &[u8], kind: u8, store: &Store, sys: &dyn System) -> Result<f64> {
    if kind == 0 {
        Ok(expr::<i64>(&mut Parser::new(src, Grammar::Int, store, sys))? as f64)
    } else {
        expr::<f64>(&mut Parser::new(src, Grammar::Float, store, sys))
    }
}

/// An assignment or declaration target: `@NNNNN` with an optional index
/// list. Ids occupy the five characters after `@`.
pub(super) fn target(src: &[u8], store: &Store, sys: &dyn System) -> Result<(u32, Vec<i64>)> {
    ensure!(src.len() >= 6 && src[0] == b'@', "YSTB 119 malformed variable target");
    let id: u32 = std::str::from_utf8(&src[1..6])?
        .parse()
        .context("YSTB 119 variable target id")?;
    ensure!((id as usize) < VARIABLES, "YSTB 119 variable id {id}");
    if src.len() < 7 {
        return Ok((id, vec![]));
    }
    ensure!(src[6] == b'(', "YSTB 119 malformed variable target");
    let mut p = Parser::new(src, Grammar::Index, store, sys);
    // Parse "@id(...)" as a factor of the index grammar, keeping the outer
    // list even when its element read would fail for a fresh declaration.
    p.next();
    p.next();
    let list = indices::<i64>(&mut p)?;
    Ok((id, list))
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Sys;
    impl System for Sys {
        fn int(&self, id: u32) -> i64 {
            if id == 88 { 1 } else { 0 }
        }
        fn clock(&self, field: i64) -> i64 {
            2000 + field
        }
    }
    fn store() -> Store {
        let mut s = Store::default();
        s.declare(0, 0, &[2, 8], Value::Int(0)).unwrap();
        s.declare(1001, 0, &[4, 3], Value::Int(0)).unwrap();
        s.declare(1158, 0, &[], Value::Int(128)).unwrap();
        s.declare(1151, 1, &[], Value::Float(0.1)).unwrap();
        s
    }
    #[test]
    fn integer_and_float_grammars_follow_the_engine() {
        let mut s = store();
        s.assign(1001, &[2, 1], 0, 7, 0.0).unwrap();
        let i = |t: &str, s: &Store| int(t.as_bytes(), 0, s, &Sys).unwrap();
        assert_eq!(i("@01001(2,1)*10+1", &s), 71);
        assert_eq!(i("-@01158/0+4", &s), -124);
        assert_eq!(i("(1+2)*3-", &s), 9);
        assert_eq!(i("@00088", &s), 1);
        assert_eq!(i("@00000(0,3)", &s), 2003);
        assert!(int(b"@01151", 0, &s, &Sys).is_err());
        let f = float(b"(90-(90*@01158/256))*@00002/180", 1, &s, &Sys).unwrap();
        assert!((f - 45.0 * f64::from(std::f64::consts::PI as f32) / 180.0).abs() < 1e-12);
        assert_eq!(float(b"@00075", 1, &s, &Sys).unwrap(), -1.0);
        assert_eq!(float(b"@01151", 1, &s, &Sys).unwrap(), f64::from(0.1f32));
        assert_eq!(int(b"256.0/3", 1, &s, &Sys).unwrap(), 85);
    }
    #[test]
    fn flat_indices_round_trip_row_major() {
        let dims = [2, 3, 4];
        for i in 0..24 {
            let index = unflatten(&dims, i);
            assert_eq!(flat(&dims, &index).unwrap(), i);
        }
        assert_eq!(unflatten(&dims, 5), [0, 1, 1]);
        assert!(unflatten(&[], 0).is_empty());
    }
    #[test]
    fn targets_and_assignment_operators() {
        let mut s = store();
        let (id, ix) = target(b"@01001(@01158/64,1)", &s, &Sys).unwrap();
        assert_eq!((id, ix.as_slice()), (1001, &[2, 1][..]));
        s.assign(id, &ix, 0, 5, 0.0).unwrap();
        s.assign(id, &ix, 1, 3, 0.0).unwrap();
        s.assign(id, &ix, 4, 0, 0.0).unwrap();
        assert_eq!(s.int(1001, &[2, 1]).unwrap(), 8);
        assert!(s.assign(1001, &[4, 0], 0, 1, 0.0).is_err());
        s.assign(1151, &[], 3, 0, 4.0).unwrap();
        assert_eq!(s.float(1151, &[]).unwrap(), f64::from(0.4f32));
        assert_eq!(target(b"@01129", &s, &Sys).unwrap(), (1129, vec![]));
    }
}
