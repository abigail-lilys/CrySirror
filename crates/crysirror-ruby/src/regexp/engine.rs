// SPDX-License-Identifier: MPL-2.0
//! A backtracking matcher for Ruby's (Onigmo's) pattern syntax: backreferences, lookahead and
//! lookbehind, atomic groups, possessive and counted repetition, nested and intersected
//! classes. Patterns compile to a small instruction list run with an explicit choice stack and
//! an undo log, so neither the subject length nor the pattern depth grows the native stack.
//! Offsets are always bytes; in character mode a unit is one UTF-8 sequence (a byte that
//! starts none is a unit of its own).

use alloc::{boxed::Box, format, string::String, vec, vec::Vec};

pub const I: u32 = 1; // ignore case
pub const M: u32 = 4; // dot matches newline (Ruby's /m)
pub const X: u32 = 8; // extended

/// Raw bytes that spell no character keep their own unit space.
const RAW: u32 = 0x20_0000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Anchor {
    Bol,
    Eol,
    BufBegin,
    BufEnd,
    BufEndNl,
    Word,
    NotWord,
    SearchStart,
}

#[derive(Clone, Debug)]
enum Item {
    Range(u32, u32),
    Class(Box<Set>),
    Named(Named, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Named {
    Digit,
    Word,
    Space,
    Hex,
    Alpha,
    Alnum,
    Upper,
    Lower,
    Punct,
    Cntrl,
    Print,
    Graph,
    Blank,
    Ascii,
    Any,
    Hiragana,
    Katakana,
    Han,
    Latin,
    Greek,
    Cyrillic,
    Newline,
}

#[derive(Clone, Debug, Default)]
struct Set {
    neg: bool,
    items: Vec<Item>,
    /// `&&`: every one of these must also hold
    and: Vec<Set>,
}

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Unit(u32, bool),
    Any(bool),
    Set(Box<Set>, bool),
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Group(Option<usize>, Box<Node>),
    Repeat { node: Box<Node>, min: u32, max: Option<u32>, greedy: bool, possessive: bool },
    Anchor(Anchor),
    Backref(Vec<usize>, bool),
    NamedBackref(Vec<u8>, bool),
    Look { ahead: bool, neg: bool, node: Box<Node> },
    Atomic(Box<Node>),
    /// `\g<name>` / `\g<n>`: the group's pattern as a subroutine (`\g<0>`: the whole pattern).
    Call(Ref),
    /// `(?(cond)yes|no)`: the branch by whether the group has matched.
    Cond { cond: Ref, yes: Box<Node>, no: Box<Node> },
}

/// A group by number or name.
#[derive(Clone, Debug)]
enum Ref {
    Num(usize),
    Name(Vec<u8>),
}

#[derive(Clone, Debug)]
enum Inst {
    Unit(u32),
    UnitI(u32),
    Any,
    AnyNl,
    Set(Box<Set>, bool),
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    Anchor(Anchor),
    Backref(Vec<usize>, bool),
    Look { ahead: bool, neg: bool, end: usize, min: usize, max: usize },
    Atomic { end: usize },
    SubEnd,
    BehindEnd,
    RepStart(usize),
    RepLoop { r: usize, min: u32, max: u32, greedy: bool, exit: usize },
    RepEnter(usize),
    /// Subroutine call to the code of a group; returns with `Ret`.
    Call(usize),
    Ret,
    /// Continue when any of the groups has matched, else jump.
    Cond { groups: Vec<usize>, no: usize },
    Match,
}

pub struct Program {
    insts: Vec<Inst>,
    pub ngroups: usize,
    pub names: Vec<(Vec<u8>, usize)>,
    nreps: usize,
    /// The pattern's own character rule; ASCII-only patterns take the subject's.
    units: Chars,
    ascii: bool,
    kcode_word: bool,
    anchored_start: bool,
    first: Option<u32>,
}

// ---------------------------------------------------------------- units

fn utf8_unit(b: &[u8], i: usize) -> (u32, usize) {
    let c = b[i];
    let n = match c {
        0x00..=0x7f => return (c as u32, 1),
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return (RAW | c as u32, 1),
    };
    if i + n > b.len() {
        return (RAW | c as u32, 1);
    }
    match core::str::from_utf8(&b[i..i + n]) {
        Ok(s) => (s.chars().next().map(|ch| ch as u32).unwrap_or(RAW | c as u32), n),
        Err(_) => (RAW | c as u32, 1),
    }
}

use crate::builtins::string::Chars;

/// A unit of a legacy multibyte encoding: its code (the bytes as one number),
/// a lone byte as itself when the encoding gives it a meaning, else raw.
fn mb_unit(b: &[u8], i: usize, units: Chars) -> (u32, usize) {
    let n = crate::builtins::string::utf8len(b, i, units);
    if n > 1 {
        return (units.code(b, i, n), n);
    }
    let c = b[i];
    let single = c < 0x80 || units == Chars::Sjis && (0xa1..=0xdf).contains(&c);
    (if single { c as u32 } else { RAW | c as u32 }, 1)
}

#[inline]
fn unit_at(b: &[u8], i: usize, units: Chars) -> Option<(u32, usize)> {
    if i >= b.len() {
        return None;
    }
    Some(match units {
        Chars::Bytes => (b[i] as u32, 1),
        Chars::Utf8 => utf8_unit(b, i),
        _ => mb_unit(b, i, units),
    })
}

fn unit_before(b: &[u8], i: usize, units: Chars) -> Option<(u32, usize)> {
    if i == 0 {
        return None;
    }
    if units == Chars::Bytes {
        return Some((b[i - 1] as u32, 1));
    }
    if units != Chars::Utf8 {
        // Legacy encodings do not self-synchronize: find the head from the start.
        let head = crate::builtins::string::char_head(b, i - 1, units);
        let (c, n) = mb_unit(b, head, units);
        return Some(if head + n == i { (c, n) } else { (RAW | b[i - 1] as u32, 1) });
    }
    let mut s = i - 1;
    while s > 0 && i - s < 4 && b[s] & 0xc0 == 0x80 {
        s -= 1;
    }
    let (c, n) = utf8_unit(b, s);
    if s + n == i { Some((c, n)) } else { Some((RAW | b[i - 1] as u32, 1)) }
}

fn fold(c: u32) -> u32 {
    if c < 0x80 {
        return (c as u8).to_ascii_lowercase() as u32;
    }
    match char::from_u32(c) {
        Some(ch) => {
            let mut l = ch.to_lowercase();
            match (l.next(), l.next()) {
                (Some(x), None) => x as u32,
                _ => c,
            }
        }
        None => c,
    }
}

fn is_word(c: u32, kcode: bool) -> bool {
    (c < 0x80 && ((c as u8).is_ascii_alphanumeric() || c == b'_' as u32)) || (kcode && c >= 0x80 && c < RAW)
}

fn named(n: Named, c: u32, kcode: bool) -> bool {
    let ch = char::from_u32(c);
    let a = |f: fn(char) -> bool| ch.map(f).unwrap_or(false);
    match n {
        Named::Digit => (b'0' as u32..=b'9' as u32).contains(&c),
        Named::Word => is_word(c, kcode),
        Named::Space => matches!(c, 0x20 | 0x09..=0x0d),
        Named::Hex => a(|c| c.is_ascii_hexdigit()),
        Named::Alpha => a(char::is_alphabetic),
        Named::Alnum => a(char::is_alphanumeric),
        Named::Upper => a(char::is_uppercase),
        Named::Lower => a(char::is_lowercase),
        Named::Punct => a(|c| c.is_ascii_punctuation() || (!c.is_ascii() && !c.is_alphanumeric() && !c.is_whitespace() && !c.is_control() && (0x3000..=0x303f).contains(&(c as u32)) || matches!(c as u32, 0xff01..=0xff0f | 0xff1a..=0xff20 | 0xff3b..=0xff40 | 0xff5b..=0xff65))),
        Named::Cntrl => a(char::is_control),
        Named::Print => a(|c| !c.is_control()),
        Named::Graph => a(|c| !c.is_control() && !c.is_whitespace()),
        Named::Blank => matches!(c, 0x20 | 0x09 | 0x3000 | 0xa0),
        Named::Ascii => c < 0x80,
        Named::Any => true,
        Named::Hiragana => (0x3040..=0x309f).contains(&c),
        Named::Katakana => (0x30a0..=0x30ff).contains(&c) || (0x31f0..=0x31ff).contains(&c) || (0xff66..=0xff9f).contains(&c),
        Named::Han => (0x4e00..=0x9fff).contains(&c) || (0x3400..=0x4dbf).contains(&c) || (0xf900..=0xfaff).contains(&c) || (0x20000..=0x2ffff).contains(&c) || c == 0x3005 || c == 0x3007,
        Named::Latin => a(|c| c.is_ascii_alphabetic()) || (0xc0..=0x24f).contains(&c) && c != 0xd7 && c != 0xf7,
        Named::Greek => (0x370..=0x3ff).contains(&c),
        Named::Cyrillic => (0x400..=0x4ff).contains(&c),
        Named::Newline => matches!(c, 0x0a..=0x0d | 0x85 | 0x2028 | 0x2029),
    }
}

impl Set {
    fn contains(&self, c: u32, icase: bool, kcode: bool) -> bool {
        let hit = self.raw(c, kcode)
            || (icase && {
                let f = fold(c);
                f != c && self.raw(f, kcode) || char::from_u32(c).map(|ch| ch.to_uppercase().any(|u| u as u32 != c && self.raw(u as u32, kcode))).unwrap_or(false)
            });
        hit != self.neg
    }
    fn raw(&self, c: u32, kcode: bool) -> bool {
        let base = self.items.iter().any(|it| match it {
            Item::Range(a, b) => *a <= c && c <= *b,
            Item::Class(s) => s.contains(c, false, kcode),
            Item::Named(n, neg) => named(*n, c, kcode) != *neg,
        });
        base && self.and.iter().all(|s| s.contains(c, false, kcode))
    }
}

// ---------------------------------------------------------------- parser

struct Parser<'a> {
    p: &'a [u8],
    i: usize,
    flags: u32,
    units: Chars,
    ngroups: usize,
    named_any: bool,
    names: Vec<(Vec<u8>, usize)>,
    total_groups: usize,
}

type PResult<T> = Result<T, String>;

fn count_groups(p: &[u8]) -> (usize, bool) {
    let (mut n, mut named, mut i, mut class) = (0, false, 0, 0);
    while i < p.len() {
        match p[i] {
            b'\\' => i += 1,
            b'[' => class += 1,
            b']' if class > 0 => class -= 1,
            b'(' if class == 0 => {
                if p.get(i + 1) != Some(&b'?') {
                    n += 1;
                } else if (p.get(i + 2) == Some(&b'<') && !matches!(p.get(i + 3), Some(b'=') | Some(b'!'))) || p.get(i + 2) == Some(&b'\'') {
                    named = true;
                    n += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    (n, named)
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.p.get(self.i).copied()
    }
    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn skip_extended(&mut self) {
        if self.flags & X == 0 {
            return;
        }
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => self.i += 1,
                Some(b'#') => {
                    while let Some(c) = self.peek() {
                        self.i += 1;
                        if c == b'\n' {
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
    }
    fn literal_unit(&mut self) -> u32 {
        let (c, n) = unit_at(self.p, self.i, self.units).unwrap_or((0, 1));
        self.i += n;
        c
    }

    fn alt(&mut self, depth: u32) -> PResult<Node> {
        if depth > 4096 {
            return Err("too deep pattern".into());
        }
        let mut alts = vec![self.cat(depth)?];
        while self.eat(b'|') {
            alts.push(self.cat(depth)?);
        }
        Ok(if alts.len() == 1 { alts.pop().unwrap() } else { Node::Alt(alts) })
    }

    fn cat(&mut self, depth: u32) -> PResult<Node> {
        let mut items = Vec::new();
        loop {
            self.skip_extended();
            match self.peek() {
                None | Some(b'|') | Some(b')') => break,
                _ => {}
            }
            // inline flag toggle `(?i)` changes the rest of this group
            if self.p[self.i..].starts_with(b"(?") {
                if let Some((on, off, end)) = self.flag_spec(self.i + 2) {
                    if self.p.get(end) == Some(&b')') {
                        self.i = end + 1;
                        let saved = self.flags;
                        self.flags = (self.flags | on) & !off;
                        let rest = self.alt(depth + 1)?;
                        self.flags = saved;
                        items.push(rest);
                        break;
                    }
                }
            }
            let atom = self.atom(depth)?;
            let atom = self.quantified(atom)?;
            items.push(atom);
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().unwrap(),
            _ => Node::Cat(items),
        })
    }

    fn flag_spec(&self, mut i: usize) -> Option<(u32, u32, usize)> {
        let (mut on, mut off, mut neg, mut any) = (0, 0, false, false);
        while let Some(&c) = self.p.get(i) {
            let f = match c {
                b'i' => I,
                b'm' => M,
                b'x' => X,
                b'-' if !neg => {
                    neg = true;
                    i += 1;
                    continue;
                }
                b')' | b':' => break,
                _ => return None,
            };
            any = true;
            if neg { off |= f } else { on |= f }
            i += 1;
        }
        if !any && !neg {
            return None;
        }
        Some((on, off, i))
    }

    fn quantified(&mut self, atom: Node) -> PResult<Node> {
        let mut node = atom;
        loop {
            self.skip_extended();
            let (min, max) = match self.peek() {
                Some(b'*') => {
                    self.i += 1;
                    (0, None)
                }
                Some(b'+') => {
                    self.i += 1;
                    (1, None)
                }
                Some(b'?') => {
                    self.i += 1;
                    (0, Some(1))
                }
                Some(b'{') => match self.interval() {
                    Some((a, b, next)) => {
                        self.i = next;
                        (a, b)
                    }
                    None => return Ok(node),
                },
                _ => return Ok(node),
            };
            let interval = self.p[self.i - 1] == b'}';
            let mut greedy = true;
            let mut possessive = false;
            if self.eat(b'?') {
                greedy = false;
            } else if !interval && self.eat(b'+') {
                possessive = true;
            }
            if let Some(m) = max {
                if m < min {
                    return Err("upper bound must be greater than lower bound".into());
                }
            }
            if min > 100_000 || max.unwrap_or(0) > 100_000 {
                return Err("too big number for repeat range".into());
            }
            node = Node::Repeat { node: Box::new(node), min, max, greedy, possessive };
        }
    }

    fn interval(&self) -> Option<(u32, Option<u32>, usize)> {
        let p = self.p;
        let mut i = self.i + 1;
        let num = |i: &mut usize| -> Option<u32> {
            let s = *i;
            while p.get(*i).is_some_and(|c| c.is_ascii_digit()) {
                *i += 1;
            }
            if *i == s { None } else { core::str::from_utf8(&p[s..*i]).ok()?.parse().ok() }
        };
        let a = num(&mut i);
        if p.get(i) == Some(&b'}') {
            return a.map(|a| (a, Some(a), i + 1));
        }
        if p.get(i) != Some(&b',') {
            return None;
        }
        i += 1;
        let b = num(&mut i);
        if p.get(i) != Some(&b'}') || (a.is_none() && b.is_none()) {
            return None;
        }
        Some((a.unwrap_or(0), b, i + 1))
    }

    fn atom(&mut self, depth: u32) -> PResult<Node> {
        let c = self.peek().ok_or("premature end")?;
        let icase = self.flags & I != 0;
        match c {
            b'(' => self.group(depth),
            b'[' => {
                self.i += 1;
                let s = self.class()?;
                Ok(Node::Set(Box::new(s), icase))
            }
            b'.' => {
                self.i += 1;
                Ok(Node::Any(self.flags & M != 0))
            }
            b'^' => {
                self.i += 1;
                Ok(Node::Anchor(Anchor::Bol))
            }
            b'$' => {
                self.i += 1;
                Ok(Node::Anchor(Anchor::Eol))
            }
            b'\\' => self.escape(),
            b'*' | b'+' | b'?' => Err("target of repeat operator is not specified".into()),
            _ => {
                let u = self.literal_unit();
                Ok(Node::Unit(u, icase))
            }
        }
    }

    fn group(&mut self, depth: u32) -> PResult<Node> {
        self.i += 1;
        let mut kind = 0u8; // 0 capture, 1 plain, 2 look, 3 atomic
        let (mut ahead, mut neg) = (true, false);
        let mut name: Option<Vec<u8>> = None;
        let saved = self.flags;
        if self.eat(b'?') {
            match self.peek() {
                Some(b':') => {
                    self.i += 1;
                    kind = 1;
                }
                Some(b'=') | Some(b'!') => {
                    neg = self.p[self.i] == b'!';
                    self.i += 1;
                    kind = 2;
                }
                Some(b'>') => {
                    self.i += 1;
                    kind = 3;
                }
                Some(b'(') => {
                    // (?(1)yes|no), (?(<name>)yes|no), (?('name')yes|no)
                    self.i += 1;
                    let s = self.i;
                    while self.peek().is_some_and(|c| c != b')') {
                        self.i += 1;
                    }
                    if self.peek() != Some(b')') || self.i == s {
                        return Err("invalid conditional pattern".into());
                    }
                    let text = &self.p[s..self.i];
                    self.i += 1;
                    let cond = match text {
                        [b'<', n @ .., b'>'] | [b'\'', n @ .., b'\''] if !n.is_empty() => Ref::Name(n.to_vec()),
                        t if t.iter().all(u8::is_ascii_digit) => Ref::Num(core::str::from_utf8(t).unwrap().parse().map_err(|_| "invalid conditional pattern")?),
                        _ => return Err("invalid conditional pattern".into()),
                    };
                    let body = self.alt(depth + 1)?;
                    self.flags = saved;
                    if !self.eat(b')') {
                        return Err("end pattern with unmatched parenthesis".into());
                    }
                    let (yes, no) = match body {
                        Node::Alt(mut v) if v.len() == 2 => {
                            let no = v.pop().unwrap();
                            (v.pop().unwrap(), no)
                        }
                        Node::Alt(_) => return Err("invalid conditional pattern".into()),
                        other => (other, Node::Empty),
                    };
                    return Ok(Node::Cond { cond, yes: Box::new(yes), no: Box::new(no) });
                }
                Some(b'#') => {
                    while let Some(c) = self.peek() {
                        self.i += 1;
                        if c == b')' {
                            return Ok(Node::Empty);
                        }
                    }
                    return Err("end pattern in group".into());
                }
                Some(b'<') if matches!(self.p.get(self.i + 1), Some(b'=') | Some(b'!')) => {
                    neg = self.p[self.i + 1] == b'!';
                    self.i += 2;
                    ahead = false;
                    kind = 2;
                }
                Some(b'<') | Some(b'\'') => {
                    let close = if self.p[self.i] == b'<' { b'>' } else { b'\'' };
                    self.i += 1;
                    let s = self.i;
                    while self.peek().is_some_and(|c| c != close) {
                        self.i += 1;
                    }
                    if self.peek() != Some(close) || self.i == s {
                        return Err("invalid group name".into());
                    }
                    name = Some(self.p[s..self.i].to_vec());
                    self.i += 1;
                }
                _ => match self.flag_spec(self.i) {
                    Some((on, off, end)) if self.p.get(end) == Some(&b':') => {
                        self.i = end + 1;
                        self.flags = (self.flags | on) & !off;
                        kind = 1;
                    }
                    _ => return Err("undefined group option".into()),
                },
            }
        } else if self.named_any {
            kind = 1;
        }
        let group = if kind == 0 {
            self.ngroups += 1;
            let g = self.ngroups;
            if let Some(n) = name {
                self.names.push((n, g));
            }
            Some(g)
        } else {
            None
        };
        let body = self.alt(depth + 1)?;
        self.flags = saved;
        if !self.eat(b')') {
            return Err("end pattern with unmatched parenthesis".into());
        }
        Ok(match kind {
            2 => Node::Look { ahead, neg, node: Box::new(body) },
            3 => Node::Atomic(Box::new(body)),
            _ => match group {
                Some(g) => Node::Group(Some(g), Box::new(body)),
                None => body,
            },
        })
    }

    fn escaped_sequence(&mut self, lead: u8) -> u32 {
        let need = match lead {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return RAW | lead as u32,
        };
        let save = self.i;
        let mut bytes = vec![lead];
        while bytes.len() < need && self.p[self.i..].starts_with(b"\\x") {
            self.i += 2;
            match self.hex(2) {
                Some(b) if (0x80..0xc0).contains(&b) => bytes.push(b as u8),
                _ => break,
            }
        }
        match core::str::from_utf8(&bytes).ok().and_then(|t| t.chars().next()) {
            Some(c) if bytes.len() == need => c as u32,
            _ => {
                self.i = save;
                RAW | lead as u32
            }
        }
    }

    fn hex(&mut self, max: usize) -> Option<u32> {
        let s = self.i;
        while self.i - s < max && self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
            self.i += 1;
        }
        if self.i == s { None } else { u32::from_str_radix(core::str::from_utf8(&self.p[s..self.i]).ok()?, 16).ok() }
    }

    /// One escaped unit shared by classes and the top level; `None` for class shorthands.
    fn escape_unit(&mut self) -> PResult<Result<u32, Item>> {
        let c = self.peek().ok_or("too short escape sequence")?;
        self.i += 1;
        let neg = c.is_ascii_uppercase();
        let shorthand = |n: Named| Ok(Err(Item::Named(n, neg)));
        Ok(Ok(match c {
            b't' => 9,
            b'n' => 10,
            b'r' => 13,
            b'f' => 12,
            b'v' => 11,
            b'a' => 7,
            b'e' => 27,
            b'd' | b'D' => return shorthand(Named::Digit),
            b'w' | b'W' => return shorthand(Named::Word),
            b's' | b'S' => return shorthand(Named::Space),
            b'h' | b'H' => return shorthand(Named::Hex),
            b'R' => return Ok(Err(Item::Named(Named::Newline, false))),
            b'p' | b'P' => {
                if !self.eat(b'{') {
                    return Err("invalid character property name {".into());
                }
                let mut negp = c == b'P';
                if self.eat(b'^') {
                    negp = !negp;
                }
                let s = self.i;
                while self.peek().is_some_and(|c| c != b'}') {
                    self.i += 1;
                }
                let name = String::from_utf8_lossy(&self.p[s..self.i]).to_ascii_lowercase().replace(['_', ' ', '-'], "");
                self.i += 1;
                let n = property(&name).ok_or_else(|| format!("invalid character property name {{{name}}}"))?;
                return Ok(Err(Item::Named(n, negp)));
            }
            b'x' => {
                if self.eat(b'{') {
                    let v = self.hex(8).ok_or("invalid code point value")?;
                    self.eat(b'}');
                    v
                } else {
                    let v = self.hex(2).ok_or("invalid hex escape")?;
                    // `\xNN` is a byte; in character mode the bytes of one UTF-8 sequence
                    // written as escapes are that character, a lone high byte its raw unit
                    if self.units == Chars::Utf8 && v >= 0x80 { self.escaped_sequence(v as u8) } else { v }
                }
            }
            b'u' => {
                if self.eat(b'{') {
                    let v = self.hex(8).ok_or("invalid Unicode escape")?;
                    self.eat(b'}');
                    v
                } else {
                    let s = self.i;
                    let v = self.hex(4).ok_or("invalid Unicode escape")?;
                    if self.i - s != 4 {
                        return Err("invalid Unicode escape".into());
                    }
                    v
                }
            }
            b'0' => {
                let s = self.i;
                while self.i - s < 2 && self.peek().is_some_and(|c| (b'0'..=b'7').contains(&c)) {
                    self.i += 1;
                }
                let v = u32::from_str_radix(core::str::from_utf8(&self.p[s..self.i]).unwrap_or("0"), 8).unwrap_or(0);
                if self.units.on() && v >= 0x80 { RAW | v } else { v }
            }
            b'c' => {
                let v = self.peek().ok_or("too short control escape")? & 0x1f;
                self.i += 1;
                v as u32
            }
            b'C' if self.peek() == Some(b'-') => {
                self.i += 1;
                let v = self.peek().ok_or("too short control escape")? & 0x1f;
                self.i += 1;
                v as u32
            }
            b'M' if self.peek() == Some(b'-') => {
                self.i += 1;
                let v = self.peek().ok_or("too short meta escape")? | 0x80;
                self.i += 1;
                if self.units.on() { RAW | v as u32 } else { v as u32 }
            }
            _ if c >= 0x80 => {
                self.i -= 1;
                self.literal_unit()
            }
            _ => c as u32,
        }))
    }

    fn escape(&mut self) -> PResult<Node> {
        self.i += 1;
        let icase = self.flags & I != 0;
        let c = self.peek().ok_or("too short escape sequence")?;
        let anchor = match c {
            b'A' => Some(Anchor::BufBegin),
            b'z' => Some(Anchor::BufEnd),
            b'Z' => Some(Anchor::BufEndNl),
            b'b' => Some(Anchor::Word),
            b'B' => Some(Anchor::NotWord),
            b'G' => Some(Anchor::SearchStart),
            _ => None,
        };
        if let Some(a) = anchor {
            self.i += 1;
            return Ok(Node::Anchor(a));
        }
        if c == b'g' && matches!(self.p.get(self.i + 1), Some(b'<') | Some(b'\'')) {
            let close = if self.p[self.i + 1] == b'<' { b'>' } else { b'\'' };
            self.i += 2;
            let s = self.i;
            while self.peek().is_some_and(|c| c != close) {
                self.i += 1;
            }
            if self.peek() != Some(close) || self.i == s {
                return Err("invalid group name".into());
            }
            let name = self.p[s..self.i].to_vec();
            self.i += 1;
            let text = core::str::from_utf8(&name).unwrap_or("x");
            if let Ok(n) = text.parse::<i64>() {
                // -n counts back from the last group opened, +n forward from it
                let g = if text.starts_with('-') || text.starts_with('+') { self.ngroups as i64 + n + i64::from(n < 0) } else { n };
                if g < 0 || g as usize > self.total_groups {
                    return Err(format!("undefined group <{text}> reference"));
                }
                return Ok(Node::Call(Ref::Num(g as usize)));
            }
            return Ok(Node::Call(Ref::Name(name)));
        }
        if c == b'k' && matches!(self.p.get(self.i + 1), Some(b'<') | Some(b'\'')) {
            let close = if self.p[self.i + 1] == b'<' { b'>' } else { b'\'' };
            self.i += 2;
            let s = self.i;
            while self.peek().is_some_and(|c| c != close) {
                self.i += 1;
            }
            let name = self.p[s..self.i].to_vec();
            self.i += 1;
            if let Ok(n) = core::str::from_utf8(&name).unwrap_or("x").parse::<i64>() {
                let g = if n < 0 { (self.ngroups as i64 + 1 + n).max(0) as usize } else { n as usize };
                return Ok(Node::Backref(vec![g], icase));
            }
            return Ok(Node::NamedBackref(name, icase));
        }
        if (b'1'..=b'9').contains(&c) {
            let s = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
            let n: usize = core::str::from_utf8(&self.p[s..self.i]).unwrap_or("0").parse().unwrap_or(0);
            if n <= self.total_groups || n < 10 {
                return Ok(Node::Backref(vec![n], icase));
            }
            // an octal escape when no such group exists
            self.i = s;
            let mut v = 0u32;
            while self.i - s < 3 && self.peek().is_some_and(|c| (b'0'..=b'7').contains(&c)) {
                v = v * 8 + (self.p[self.i] - b'0') as u32;
                self.i += 1;
            }
            return Ok(Node::Unit(v, icase));
        }
        match self.escape_unit()? {
            Ok(u) => Ok(Node::Unit(u, icase)),
            Err(item) => Ok(Node::Set(Box::new(Set { neg: false, items: vec![item], and: Vec::new() }), icase)),
        }
    }

    /// After `[`.
    fn class(&mut self) -> PResult<Set> {
        let mut set = Set { neg: self.eat(b'^'), items: Vec::new(), and: Vec::new() };
        let mut first = true;
        loop {
            let c = self.peek().ok_or("premature end of char-class")?;
            if c == b']' && !first {
                self.i += 1;
                break;
            }
            first = false;
            if self.p[self.i..].starts_with(b"&&") {
                self.i += 2;
                let rest = self.class_rest()?;
                set.and.push(rest);
                break;
            }
            if c == b'[' && self.p.get(self.i + 1) == Some(&b':') {
                if let Some(end) = self.p[self.i + 2..].windows(2).position(|w| w == b":]") {
                    let raw = &self.p[self.i + 2..self.i + 2 + end];
                    let (negp, name) = match raw.strip_prefix(b"^") {
                        Some(n) => (true, n),
                        None => (false, raw),
                    };
                    if let Some(n) = posix(name) {
                        set.items.push(Item::Named(n, negp));
                        self.i += end + 4;
                        continue;
                    }
                }
            }
            if c == b'[' {
                self.i += 1;
                let inner = self.class()?;
                set.items.push(Item::Class(Box::new(inner)));
                continue;
            }
            let lo = self.class_unit()?;
            let lo = match lo {
                Err(item) => {
                    set.items.push(item);
                    continue;
                }
                Ok(u) => u,
            };
            if self.peek() == Some(b'-') && self.p.get(self.i + 1).is_some_and(|c| *c != b']') {
                self.i += 1;
                match self.class_unit()? {
                    Ok(hi) => {
                        if hi < lo {
                            return Err("empty range in char class".into());
                        }
                        set.items.push(Item::Range(lo, hi));
                    }
                    Err(item) => {
                        set.items.push(Item::Range(lo, lo));
                        set.items.push(Item::Range(b'-' as u32, b'-' as u32));
                        set.items.push(item);
                    }
                }
            } else {
                set.items.push(Item::Range(lo, lo));
            }
        }
        Ok(set)
    }

    /// The right-hand side of `&&`, up to the class's closing bracket.
    fn class_rest(&mut self) -> PResult<Set> {
        // parse as if it were a class body that opened without `[`
        let mut s = self.class_body()?;
        s.neg = false;
        Ok(s)
    }

    fn class_body(&mut self) -> PResult<Set> {
        let save = self.i;
        let _ = save;
        let mut set = Set::default();
        loop {
            let c = self.peek().ok_or("premature end of char-class")?;
            if c == b']' {
                self.i += 1;
                break;
            }
            if self.p[self.i..].starts_with(b"&&") {
                self.i += 2;
                let rest = self.class_body()?;
                set.and.push(rest);
                break;
            }
            if c == b'[' {
                self.i += 1;
                let inner = self.class()?;
                set.items.push(Item::Class(Box::new(inner)));
                continue;
            }
            match self.class_unit()? {
                Err(item) => set.items.push(item),
                Ok(lo) => {
                    if self.peek() == Some(b'-') && self.p.get(self.i + 1).is_some_and(|c| *c != b']') {
                        self.i += 1;
                        match self.class_unit()? {
                            Ok(hi) => set.items.push(Item::Range(lo, hi.max(lo))),
                            Err(item) => {
                                set.items.push(Item::Range(lo, lo));
                                set.items.push(item);
                            }
                        }
                    } else {
                        set.items.push(Item::Range(lo, lo));
                    }
                }
            }
        }
        Ok(set)
    }

    fn class_unit(&mut self) -> PResult<Result<u32, Item>> {
        if self.eat(b'\\') {
            if self.peek() == Some(b'b') {
                self.i += 1;
                return Ok(Ok(8));
            }
            return self.escape_unit();
        }
        Ok(Ok(self.literal_unit()))
    }
}

fn posix(name: &[u8]) -> Option<Named> {
    Some(match name {
        b"alpha" => Named::Alpha,
        b"digit" => Named::Digit,
        b"alnum" => Named::Alnum,
        b"upper" => Named::Upper,
        b"lower" => Named::Lower,
        b"space" => Named::Space,
        b"punct" => Named::Punct,
        b"cntrl" => Named::Cntrl,
        b"print" => Named::Print,
        b"graph" => Named::Graph,
        b"xdigit" => Named::Hex,
        b"blank" => Named::Blank,
        b"word" => Named::Word,
        b"ascii" => Named::Ascii,
        _ => return None,
    })
}

fn property(name: &str) -> Option<Named> {
    Some(match name {
        "alpha" | "l" | "letter" => Named::Alpha,
        "digit" | "nd" | "n" => Named::Digit,
        "alnum" => Named::Alnum,
        "upper" | "lu" => Named::Upper,
        "lower" | "ll" => Named::Lower,
        "space" | "whitespace" | "z" => Named::Space,
        "punct" | "p" | "punctuation" => Named::Punct,
        "cntrl" | "cc" => Named::Cntrl,
        "print" => Named::Print,
        "graph" => Named::Graph,
        "xdigit" => Named::Hex,
        "blank" => Named::Blank,
        "word" => Named::Word,
        "ascii" => Named::Ascii,
        "any" => Named::Any,
        "hiragana" => Named::Hiragana,
        "katakana" => Named::Katakana,
        "han" => Named::Han,
        "latin" => Named::Latin,
        "greek" => Named::Greek,
        "cyrillic" => Named::Cyrillic,
        _ => return None,
    })
}

// ---------------------------------------------------------------- compiler

fn width(n: &Node) -> (usize, Option<usize>) {
    match n {
        Node::Empty | Node::Anchor(_) | Node::Look { .. } => (0, Some(0)),
        Node::Unit(..) | Node::Any(_) | Node::Set(..) => (1, Some(1)),
        Node::Cat(v) => v.iter().fold((0, Some(0)), |(a, b), n| {
            let (x, y) = width(n);
            (a + x, b.zip(y).map(|(b, y)| b + y))
        }),
        Node::Alt(v) => {
            let ws: Vec<_> = v.iter().map(width).collect();
            let min = ws.iter().map(|w| w.0).min().unwrap_or(0);
            let max = ws.iter().try_fold(0usize, |m, w| w.1.map(|x| m.max(x)));
            (min, max)
        }
        Node::Group(_, n) | Node::Atomic(n) => width(n),
        Node::Repeat { node, min, max, .. } => {
            let (a, b) = width(node);
            (a * *min as usize, b.zip(*max).map(|(b, m)| b * m as usize))
        }
        Node::Backref(..) | Node::NamedBackref(..) | Node::Call(_) => (0, None),
        Node::Cond { yes, no, .. } => {
            let (a, b) = (width(yes), width(no));
            (a.0.min(b.0), a.1.zip(b.1).map(|(x, y)| x.max(y)))
        }
    }
}

/// The body of every capture group, by number.
fn group_bodies<'n>(n: &'n Node, out: &mut Vec<Option<&'n Node>>) {
    match n {
        Node::Group(Some(g), body) => {
            if out.len() <= *g {
                out.resize(*g + 1, None);
            }
            out[*g] = Some(n);
            group_bodies(body, out);
        }
        Node::Group(None, b) | Node::Atomic(b) => group_bodies(b, out),
        Node::Cat(v) | Node::Alt(v) => v.iter().for_each(|x| group_bodies(x, out)),
        Node::Repeat { node, .. } | Node::Look { node, .. } => group_bodies(node, out),
        Node::Cond { yes, no, .. } => {
            group_bodies(yes, out);
            group_bodies(no, out);
        }
        _ => {}
    }
}

fn nullable(n: &Node) -> bool {
    width(n).0 == 0
}

struct Compiler<'a> {
    insts: Vec<Inst>,
    nreps: usize,
    names: &'a [(Vec<u8>, usize)],
    /// Call instructions to patch: (instruction, group).
    calls: Vec<(usize, usize)>,
}

impl Compiler<'_> {
    fn resolve(&self, r: &Ref) -> PResult<usize> {
        match r {
            Ref::Num(g) => Ok(*g),
            Ref::Name(n) => {
                let gs: Vec<usize> = self.names.iter().filter(|(m, _)| m == n).map(|(_, g)| *g).collect();
                match gs.as_slice() {
                    [g] => Ok(*g),
                    [] => Err(format!("undefined name <{}> reference", String::from_utf8_lossy(n))),
                    _ => Err(format!("multiplex definition name <{}> call", String::from_utf8_lossy(n))),
                }
            }
        }
    }
    fn emit(&mut self, i: Inst) -> usize {
        self.insts.push(i);
        self.insts.len() - 1
    }
    fn patch_split(&mut self, at: usize, a: usize, b: usize) {
        self.insts[at] = Inst::Split(a, b);
    }
    fn node(&mut self, n: &Node) -> PResult<()> {
        match n {
            Node::Empty => {}
            Node::Unit(c, icase) => {
                if *icase {
                    self.emit(Inst::UnitI(fold(*c)));
                } else {
                    self.emit(Inst::Unit(*c));
                }
            }
            Node::Any(nl) => {
                self.emit(if *nl { Inst::AnyNl } else { Inst::Any });
            }
            Node::Set(s, icase) => {
                self.emit(Inst::Set(s.clone(), *icase));
            }
            Node::Cat(v) => {
                for x in v {
                    self.node(x)?;
                }
            }
            Node::Alt(v) => {
                let mut ends = Vec::new();
                for (i, x) in v.iter().enumerate() {
                    if i + 1 < v.len() {
                        let split = self.emit(Inst::Split(0, 0));
                        self.node(x)?;
                        ends.push(self.emit(Inst::Jmp(0)));
                        let next = self.insts.len();
                        self.patch_split(split, split + 1, next);
                    } else {
                        self.node(x)?;
                    }
                }
                let end = self.insts.len();
                for e in ends {
                    self.insts[e] = Inst::Jmp(end);
                }
            }
            Node::Group(g, body) => match g {
                Some(g) => {
                    self.emit(Inst::Save(g * 2));
                    self.node(body)?;
                    self.emit(Inst::Save(g * 2 + 1));
                }
                None => self.node(body)?,
            },
            Node::Anchor(a) => {
                self.emit(Inst::Anchor(*a));
            }
            Node::Backref(gs, icase) => {
                self.emit(Inst::Backref(gs.clone(), *icase));
            }
            Node::NamedBackref(name, icase) => {
                let gs: Vec<usize> = self.names.iter().filter(|(n, _)| n == name).map(|(_, g)| *g).collect();
                if gs.is_empty() {
                    return Err(format!("undefined name <{}> reference", String::from_utf8_lossy(name)));
                }
                self.emit(Inst::Backref(gs, *icase));
            }
            Node::Look { ahead, neg, node } => {
                let (min, max) = width(node);
                if !*ahead && max.is_none() {
                    return Err("invalid pattern in look-behind".into());
                }
                let at = self.emit(Inst::Look { ahead: *ahead, neg: *neg, end: 0, min, max: max.unwrap_or(0) });
                self.node(node)?;
                self.emit(if *ahead { Inst::SubEnd } else { Inst::BehindEnd });
                let end = self.insts.len();
                if let Inst::Look { end: e, .. } = &mut self.insts[at] {
                    *e = end;
                }
            }
            Node::Atomic(body) => self.atomic(body)?,
            Node::Call(r) => {
                let g = self.resolve(r)?;
                let at = self.emit(Inst::Call(0));
                self.calls.push((at, g));
            }
            Node::Cond { cond, yes, no } => {
                let groups = match cond {
                    Ref::Num(g) => vec![*g],
                    Ref::Name(n) => self.names.iter().filter(|(m, _)| m == n).map(|(_, g)| *g).collect(),
                };
                if groups.is_empty() {
                    return Err("invalid conditional pattern".into());
                }
                let at = self.emit(Inst::Cond { groups: groups.clone(), no: 0 });
                self.node(yes)?;
                let jmp = self.emit(Inst::Jmp(0));
                let no_at = self.insts.len();
                self.node(no)?;
                let end = self.insts.len();
                self.insts[at] = Inst::Cond { groups, no: no_at };
                self.insts[jmp] = Inst::Jmp(end);
            }
            Node::Repeat { node, min, max, greedy, possessive } => {
                if *possessive {
                    let inner = Node::Repeat { node: node.clone(), min: *min, max: *max, greedy: true, possessive: false };
                    return self.atomic(&inner);
                }
                self.repeat(node, *min, *max, *greedy)?;
            }
        }
        Ok(())
    }

    fn atomic(&mut self, body: &Node) -> PResult<()> {
        let at = self.emit(Inst::Atomic { end: 0 });
        self.node(body)?;
        self.emit(Inst::SubEnd);
        let end = self.insts.len();
        self.insts[at] = Inst::Atomic { end };
        Ok(())
    }

    fn repeat(&mut self, node: &Node, min: u32, max: Option<u32>, greedy: bool) -> PResult<()> {
        let simple = !nullable(node);
        // x? / x* / x+ on a body that always consumes: plain split loops
        if simple && min <= 1 && (max.is_none() || max == Some(1)) {
            if min == 1 {
                let start = self.insts.len();
                self.node(node)?;
                if max.is_none() {
                    let split = self.emit(Inst::Split(0, 0));
                    let after = split + 1;
                    self.insts[split] = if greedy { Inst::Split(start, after) } else { Inst::Split(after, start) };
                }
                return Ok(());
            }
            let split = self.emit(Inst::Split(0, 0));
            self.node(node)?;
            if max.is_none() {
                self.emit(Inst::Jmp(split));
            }
            let after = self.insts.len();
            self.insts[split] = if greedy { Inst::Split(split + 1, after) } else { Inst::Split(after, split + 1) };
            return Ok(());
        }
        // small fixed prefix: unroll the mandatory copies
        if simple && min > 0 && min <= 8 && max.is_none() {
            for _ in 0..min - 1 {
                self.node(node)?;
            }
            return self.repeat(node, 1, None, greedy);
        }
        let r = self.nreps;
        self.nreps += 1;
        self.emit(Inst::RepStart(r));
        let head = self.emit(Inst::RepLoop { r, min, max: max.unwrap_or(u32::MAX), greedy, exit: 0 });
        self.emit(Inst::RepEnter(r));
        self.node(node)?;
        self.emit(Inst::Jmp(head));
        let exit = self.insts.len();
        if let Inst::RepLoop { exit: e, .. } = &mut self.insts[head] {
            *e = exit;
        }
        Ok(())
    }
}

pub fn compile(pattern: &[u8], flags: u32, units: Chars, kcode_word: bool) -> Result<Program, String> {
    let (total, named_any) = count_groups(pattern);
    let mut p = Parser { p: pattern, i: 0, flags, units, ngroups: 0, named_any, names: Vec::new(), total_groups: total };
    let node = p.alt(0)?;
    if p.i < pattern.len() {
        return Err("unmatched close parenthesis".into());
    }
    let names = core::mem::take(&mut p.names);
    let mut c = Compiler { insts: Vec::new(), nreps: 0, names: &names, calls: Vec::new() };
    c.emit(Inst::Save(0));
    c.node(&node)?;
    c.emit(Inst::Save(1));
    c.emit(Inst::Match);
    // Called groups follow as subroutines (`\g<0>`: the whole pattern).
    let mut bodies = Vec::new();
    group_bodies(&node, &mut bodies);
    let mut entries: Vec<Option<usize>> = vec![None; bodies.len().max(1)];
    let mut done = 0;
    while done < c.calls.len() {
        let (at, g) = c.calls[done];
        done += 1;
        if entries.len() <= g {
            entries.resize(g + 1, None);
        }
        let entry = match entries[g] {
            Some(e) => e,
            None => {
                let e = c.insts.len();
                entries[g] = Some(e);
                match g {
                    0 => c.node(&node)?,
                    _ => c.node(bodies.get(g).copied().flatten().ok_or_else(|| format!("undefined group <{g}> reference"))?)?,
                }
                c.emit(Inst::Ret);
                e
            }
        };
        c.insts[at] = Inst::Call(entry);
    }
    let anchored_start = matches!(&node, Node::Anchor(Anchor::BufBegin)) || matches!(&node, Node::Cat(v) if matches!(v.first(), Some(Node::Anchor(Anchor::BufBegin))));
    let first = match &node {
        Node::Unit(u, false) => Some(*u),
        Node::Cat(v) => match v.first() {
            Some(Node::Unit(u, false)) => Some(*u),
            Some(Node::Group(_, b)) => match &**b {
                Node::Unit(u, false) => Some(*u),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    let nreps = c.nreps;
    let ascii = pattern.is_ascii();
    Ok(Program { insts: c.insts, ngroups: p.ngroups, names, nreps, units, ascii, kcode_word, anchored_start, first })
}

// ---------------------------------------------------------------- matcher

enum Bt {
    Choice { pc: usize, pos: usize },
    Cap { slot: usize, old: i32 },
    Rep { r: usize, count: u32, start: usize },
    /// A sub-match base: the frame of a lookaround or atomic group.
    Barrier,
    /// Undo a subroutine call (pop its frame).
    Called,
    /// Undo a return: the frame back and the callee's repeat counters.
    Returned { frame: (usize, Vec<(u32, usize)>), inner: Vec<(u32, usize)> },
}

/// Nested subroutine calls before a match attempt fails (left recursion).
const CALL_DEPTH: usize = 4096;

struct Machine<'a> {
    prog: &'a Program,
    /// The character rule this search reads the subject with.
    units: Chars,
    hay: &'a [u8],
    caps: Vec<i32>,
    reps: Vec<(u32, usize)>,
    stack: Vec<Bt>,
    /// Subroutine frames: return address and the caller's repeat counters.
    calls: Vec<(usize, Vec<(u32, usize)>)>,
    search_start: usize,
    behind: Vec<usize>,
    steps: u64,
}

const STEP_BUDGET: u64 = 200_000_000;

impl Machine<'_> {
    /// Multibyte characters of legacy encodings are word characters (Onigmo).
    fn kcode_word(&self) -> bool {
        self.prog.kcode_word || !matches!(self.units, Chars::Bytes | Chars::Utf8)
    }
    fn unit_match(&self, inst: &Inst, pos: usize) -> Option<usize> {
        let (c, n) = unit_at(self.hay, pos, self.units)?;
        let ok = match inst {
            Inst::Unit(u) => c == *u,
            Inst::UnitI(u) => fold(c) == *u,
            Inst::Any => c != b'\n' as u32,
            Inst::AnyNl => true,
            Inst::Set(s, icase) => s.contains(c, *icase, self.kcode_word()),
            _ => false,
        };
        if ok { Some(pos + n) } else { None }
    }

    fn word_at(&self, pos: usize) -> bool {
        unit_at(self.hay, pos, self.units).is_some_and(|(c, _)| is_word(c, self.kcode_word()))
    }
    fn word_before(&self, pos: usize) -> bool {
        unit_before(self.hay, pos, self.units).is_some_and(|(c, _)| is_word(c, self.kcode_word()))
    }

    fn anchor(&self, a: Anchor, pos: usize) -> bool {
        let h = self.hay;
        match a {
            Anchor::Bol => pos == 0 || h[pos - 1] == b'\n',
            Anchor::Eol => pos == h.len() || h[pos] == b'\n',
            Anchor::BufBegin => pos == 0,
            Anchor::BufEnd => pos == h.len(),
            Anchor::BufEndNl => pos == h.len() || (pos + 1 == h.len() && h[pos] == b'\n'),
            Anchor::Word => self.word_before(pos) != self.word_at(pos),
            Anchor::NotWord => self.word_before(pos) == self.word_at(pos),
            Anchor::SearchStart => pos == self.search_start,
        }
    }

    fn backref(&self, gs: &[usize], icase: bool, pos: usize) -> Option<usize> {
        // the last group of the name that took part
        let g = gs.iter().rev().find(|g| self.caps.get(*g * 2 + 1).is_some_and(|e| *e >= 0))?;
        let (s, e) = (self.caps[g * 2] as usize, self.caps[g * 2 + 1] as usize);
        let sub = &self.hay[s..e];
        if !icase {
            return if self.hay[pos..].starts_with(sub) { Some(pos + sub.len()) } else { None };
        }
        let (mut i, mut j) = (0, pos);
        while i < sub.len() {
            let (a, n) = unit_at(sub, i, self.units)?;
            let (b, m) = unit_at(self.hay, j, self.units)?;
            if fold(a) != fold(b) {
                return None;
            }
            i += n;
            j += m;
        }
        Some(j)
    }

    fn set_cap(&mut self, slot: usize, v: i32) {
        let old = self.caps[slot];
        self.stack.push(Bt::Cap { slot, old });
        self.caps[slot] = v;
    }
    fn set_rep(&mut self, r: usize, count: u32, start: usize) {
        let (c, s) = self.reps[r];
        self.stack.push(Bt::Rep { r, count: c, start: s });
        self.reps[r] = (count, start);
    }

    /// Unwinds to the newest choice above the latest barrier; `None` when none is left.
    fn backtrack(&mut self) -> Option<(usize, usize)> {
        while let Some(b) = self.stack.pop() {
            match b {
                Bt::Choice { pc, pos } => return Some((pc, pos)),
                Bt::Cap { slot, old } => self.caps[slot] = old,
                Bt::Rep { r, count, start } => self.reps[r] = (count, start),
                Bt::Called => {
                    self.calls.pop();
                }
                Bt::Returned { frame, inner } => {
                    self.reps = inner;
                    self.calls.push(frame);
                }
                Bt::Barrier => {
                    self.stack.push(Bt::Barrier);
                    return None;
                }
            }
        }
        None
    }

    /// Discards choices above the newest barrier (keeping the undo records) and the barrier.
    fn commit(&mut self) {
        let base = self.stack.iter().rposition(|b| matches!(b, Bt::Barrier)).expect("barrier");
        let kept: Vec<Bt> = self.stack.drain(base..).skip(1).filter(|b| !matches!(b, Bt::Choice { .. })).collect();
        self.stack.extend(kept);
    }
    /// Undoes everything above the newest barrier and removes it.
    fn abandon(&mut self) {
        while let Some(b) = self.stack.pop() {
            match b {
                Bt::Cap { slot, old } => self.caps[slot] = old,
                Bt::Rep { r, count, start } => self.reps[r] = (count, start),
                Bt::Called => {
                    self.calls.pop();
                }
                Bt::Returned { frame, inner } => {
                    self.reps = inner;
                    self.calls.push(frame);
                }
                Bt::Barrier => return,
                Bt::Choice { .. } => {}
            }
        }
    }

    /// Runs from `pc` at `pos` until Match / SubEnd; returns the end position.
    fn run(&mut self, mut pc: usize, mut pos: usize) -> Option<usize> {
        loop {
            self.steps += 1;
            if self.steps > STEP_BUDGET {
                return None;
            }
            let inst = &self.prog.insts[pc];
            let ok = match inst {
                Inst::Unit(_) | Inst::UnitI(_) | Inst::Any | Inst::AnyNl | Inst::Set(..) => match self.unit_match(inst, pos) {
                    Some(p) => {
                        pos = p;
                        pc += 1;
                        true
                    }
                    None => false,
                },
                Inst::Split(a, b) => {
                    self.stack.push(Bt::Choice { pc: *b, pos });
                    pc = *a;
                    true
                }
                Inst::Jmp(t) => {
                    pc = *t;
                    true
                }
                Inst::Save(slot) => {
                    let slot = *slot;
                    self.set_cap(slot, pos as i32);
                    pc += 1;
                    true
                }
                Inst::Anchor(a) => {
                    let r = self.anchor(*a, pos);
                    pc += 1;
                    r
                }
                Inst::Backref(gs, icase) => match self.backref(gs, *icase, pos) {
                    Some(p) => {
                        pos = p;
                        pc += 1;
                        true
                    }
                    None => false,
                },
                Inst::Look { ahead, neg, end, min, max } => {
                    let (ahead, neg, end, min, max) = (*ahead, *neg, *end, *min, *max);
                    let found = if ahead {
                        self.stack.push(Bt::Barrier);
                        let r = self.run(pc + 1, pos).is_some();
                        if r && !neg { self.commit() } else { self.abandon() }
                        r
                    } else {
                        let mut r = false;
                        let mut starts = Vec::new();
                        let mut at = pos;
                        for k in 0..=max {
                            if k >= min {
                                starts.push(at);
                            }
                            match unit_before(self.hay, at, self.units) {
                                Some((_, n)) => at -= n,
                                None => break,
                            }
                        }
                        for s in starts {
                            self.stack.push(Bt::Barrier);
                            self.behind.push(pos);
                            let hit = self.run(pc + 1, s).is_some();
                            self.behind.pop();
                            if hit && !neg {
                                self.commit();
                                r = true;
                                break;
                            }
                            self.abandon();
                            if hit {
                                r = true;
                                break;
                            }
                        }
                        r
                    };
                    pc = end;
                    found != neg
                }
                Inst::Atomic { end } => {
                    let end = *end;
                    self.stack.push(Bt::Barrier);
                    match self.run(pc + 1, pos) {
                        Some(p) => {
                            self.commit();
                            pos = p;
                            pc = end;
                            true
                        }
                        None => {
                            self.abandon();
                            false
                        }
                    }
                }
                Inst::SubEnd => return Some(pos),
                Inst::BehindEnd => {
                    if self.behind.last() == Some(&pos) {
                        return Some(pos);
                    }
                    false
                }
                Inst::RepStart(r) => {
                    let r = *r;
                    self.set_rep(r, 0, usize::MAX);
                    pc += 1;
                    true
                }
                Inst::RepLoop { r, min, max, greedy, exit } => {
                    let (r, min, max, greedy, exit) = (*r, *min, *max, *greedy, *exit);
                    let (count, start) = self.reps[r];
                    if count > 0 && start == pos && count >= min {
                        // an iteration that consumed nothing ends the loop
                        pc = exit;
                    } else if count < min {
                        pc += 1;
                    } else if count >= max {
                        pc = exit;
                    } else if greedy {
                        self.stack.push(Bt::Choice { pc: exit, pos });
                        pc += 1;
                    } else {
                        self.stack.push(Bt::Choice { pc: pc + 1, pos });
                        pc = exit;
                    }
                    true
                }
                Inst::RepEnter(r) => {
                    let r = *r;
                    let count = self.reps[r].0;
                    self.set_rep(r, count + 1, pos);
                    pc += 1;
                    true
                }
                Inst::Call(target) => {
                    if self.calls.len() >= CALL_DEPTH {
                        false
                    } else {
                        self.calls.push((pc + 1, self.reps.clone()));
                        self.stack.push(Bt::Called);
                        pc = *target;
                        true
                    }
                }
                Inst::Ret => match self.calls.pop() {
                    Some(frame) => {
                        let inner = core::mem::replace(&mut self.reps, frame.1.clone());
                        pc = frame.0;
                        self.stack.push(Bt::Returned { frame, inner });
                        true
                    }
                    None => false,
                },
                Inst::Cond { groups, no } => {
                    let matched = groups.iter().any(|g| self.caps.get(g * 2 + 1).is_some_and(|e| *e >= 0));
                    pc = if matched { pc + 1 } else { *no };
                    true
                }
                Inst::Match => return Some(pos),
            };
            if !ok {
                match self.backtrack() {
                    Some((p, q)) => {
                        pc = p;
                        pos = q;
                    }
                    None => return None,
                }
            }
        }
    }
}

/// Searches from `start`; returns byte offsets of every group (`-1` where it took no part).
/// `subject`: the subject string's character rule, used when the pattern is
/// ASCII-only (Ruby adopts the string's encoding for such a regexp).
pub fn search(prog: &Program, hay: &[u8], start: usize, subject: Option<Chars>) -> Option<Vec<i32>> {
    let units = match subject {
        Some(u) if prog.ascii => u,
        _ => prog.units,
    };
    let mut m = Machine {
        prog,
        units,
        hay,
        caps: vec![-1; (prog.ngroups + 1) * 2],
        reps: vec![(0, usize::MAX); prog.nreps],
        stack: Vec::new(),
        calls: Vec::new(),
        search_start: start,
        behind: Vec::new(),
        steps: 0,
    };
    let mut pos = start;
    loop {
        if pos > hay.len() {
            return None;
        }
        if prog.anchored_start && pos > 0 {
            return None;
        }
        if let Some(f) = prog.first.filter(|_| matches!(units, Chars::Bytes | Chars::Utf8)) {
            // skip to the next place the first literal can match
            if f < 0x80 {
                match hay[pos..].iter().position(|b| *b as u32 == f) {
                    Some(k) => pos += k,
                    None => return None,
                }
            }
        }
        m.stack.clear();
        for c in m.caps.iter_mut() {
            *c = -1;
        }
        if m.run(0, pos).is_some() {
            return Some(m.caps);
        }
        if m.steps > STEP_BUDGET {
            return None;
        }
        match unit_at(hay, pos, units) {
            Some((_, n)) => pos += n,
            None => return None,
        }
    }
}
