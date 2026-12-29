// SPDX-License-Identifier: MPL-2.0
//! Compiled YU-RIS `ysbin` containers lowered to YST source statements.
//!
//! Layouts follow the stock 0.292 and 0.495 `yu-ris.exe` loaders: one
//! 4-byte XOR key covers every YSTB section, labels are looked up by
//! MurmurHash2, opcodes are the compiler's YSCom.ycd command order and
//! variable ids below 1000 are its system-variable order.
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

#[path = "ybn_early.rs"]
mod early;

pub(crate) struct Table {
    /// SDK releases whose stock YSCom.ycd produced exactly this table.
    pub releases: &'static [u32],
    pub commands: &'static [(&'static str, &'static [&'static str])],
    pub system: &'static [(&'static str, u8, &'static [u32])],
}

/// First compiled id of a project variable; lower ids are system variables.
pub(crate) const USER_VARIABLE_BASE: u16 = 1000;
const MAX_FILE: usize = 64 * 1024 * 1024;
const MAX_INSTRUCTIONS: usize = 1 << 21;

struct Cur<'a> {
    b: &'a [u8],
    at: usize,
}
impl<'a> Cur<'a> {
    fn new(b: &'a [u8], at: usize) -> Self {
        Self { b, at }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.at.checked_add(n).context("YBN offset overflow")?;
        let s = self.b.get(self.at..end).context("truncated YBN record")?;
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into()?))
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
    }
    fn zstr(&mut self) -> Result<&'a [u8]> {
        let rest = &self.b[self.at..];
        let n = rest.iter().position(|&c| c == 0).context("unterminated YBN name")?;
        self.at += n + 1;
        Ok(&rest[..n])
    }
    fn done(&self) -> bool {
        self.at == self.b.len()
    }
}

fn header(b: &[u8], magic: &[u8; 4]) -> Result<u32> {
    ensure!(b.len() <= MAX_FILE, "YBN size budget");
    ensure!(
        b.get(..4) == Some(&magic[..]),
        "expected YU-RIS {} container",
        String::from_utf8_lossy(magic)
    );
    let version = u32::from_le_bytes(b.get(4..8).context("truncated YBN header")?.try_into()?);
    ensure!((100..=999).contains(&version), "unsupported YBN engine version {version}");
    Ok(version)
}

pub(crate) fn sjis(b: &[u8]) -> Result<String> {
    // Compiled strings are engine bytes; keep unassigned codes losslessly.
    Ok(crate::source::decode_bytes(b))
}

/// MurmurHash2 with the byte length as seed, as used for YSLB label ids.
pub(crate) fn murmur2(data: &[u8]) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let mut h = data.len() as u32;
    let mut chunks = data.chunks_exact(4);
    for c in &mut chunks {
        let mut k = u32::from_le_bytes(c.try_into().unwrap()).wrapping_mul(M);
        k ^= k >> 24;
        h = h.wrapping_mul(M) ^ k.wrapping_mul(M);
    }
    let tail = chunks.remainder();
    if !tail.is_empty() {
        for (i, &b) in tail.iter().enumerate().rev() {
            h ^= u32::from(b) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^ (h >> 15)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Command {
    pub name: String,
    pub attrs: Vec<String>,
}

/// `ysc.ybn` (YSCM): the release's opcode names and attribute names, then
/// error messages and a 256-byte key-code table (`_CODE_*` values in
/// system-variable order, Windows virtual-key codes).
pub(crate) fn commands(b: &[u8]) -> Result<(u32, Vec<Command>)> {
    let version = header(b, b"YSCM")?;
    let mut c = Cur::new(b, 8);
    let count = c.u32()? as usize;
    c.u32()?;
    ensure!(count <= 256, "YSCM command count");
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let name = sjis(c.zstr()?)?;
        let n = c.u8()?;
        let mut attrs = Vec::with_capacity(n.into());
        for _ in 0..n {
            attrs.push(sjis(c.zstr()?)?);
            c.take(2)?;
        }
        out.push(Command { name, attrs });
    }
    Ok((version, out))
}

/// The stock table of a release. A release without an SDK witness is
/// accepted only when its nearest witnessed releases below and above share
/// one table, which no other table interrupts.
pub(crate) fn builtin(version: u32) -> Option<&'static Table> {
    let tables = super::ybn_tables::TABLES;
    if let Some(t) = tables.iter().find(|t| t.releases.contains(&version)) {
        return Some(t);
    }
    let nearest = |pick: fn(u32, u32) -> bool| {
        tables
            .iter()
            .flat_map(|t| t.releases.iter().map(move |r| (*r, t)))
            .filter(|(r, _)| pick(*r, version))
            .min_by_key(|(r, _)| r.abs_diff(version))
    };
    match (nearest(|r, v| r < v), nearest(|r, v| r > v)) {
        (Some((_, lo)), Some((_, hi))) if std::ptr::eq(lo, hi) => Some(lo),
        _ => None,
    }
}

pub(crate) fn witnessed_releases() -> Vec<u32> {
    let mut all: Vec<u32> = super::ybn_tables::TABLES.iter().flat_map(|t| t.releases.iter().copied()).collect();
    all.sort_unstable();
    all
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Arg {
    pub id: u16,
    /// Low two bits: result type 1 integer, 2 float, 3 string; `WORD`
    /// text is the only raw (non-expression) value.
    pub kind: u8,
    /// Assignment operator index: `=`, `+=`, `-=`, `*=`, `/=`, `%=`, `&=`,
    /// `|=`, `^=`.
    pub op: u8,
    /// Data size field. For branch descriptors it is a target, not a size.
    pub size: u32,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Instr {
    pub op: u8,
    pub args: Vec<Arg>,
    pub line: u32,
    /// Label position: byte offset in the inline layout, index otherwise.
    pub at: u32,
}

#[derive(Debug)]
pub(crate) struct Script {
    pub version: u32,
    pub code: Vec<Instr>,
}

fn sections(b: &[u8]) -> Result<Layout> {
    let w = |i: usize| -> Result<usize> {
        Ok(u32::from_le_bytes(b.get(i..i + 4).context("truncated YSTB header")?.try_into()?) as usize)
    };
    let sum = |parts: &[usize]| parts.iter().try_fold(32usize, |a, &p| a.checked_add(p));
    let (count, code, args, res, lines) = (w(8)?, w(12)?, w(16)?, w(20)?, w(24)?);
    if count.checked_mul(4) == Some(code)
        && args % 12 == 0
        && sum(&[code, args, res, lines]) == Some(b.len())
    {
        ensure!(count <= MAX_INSTRUCTIONS, "YSTB instruction budget");
        return Ok(Layout::Split { count, code, args, res, lines });
    }
    // Pre-0.300: command bytes, expression bytes, expression offset.
    let (code, res) = (w(8)?, w(12)?);
    ensure!(
        sum(&[code, res]) == Some(b.len()) && w(16)? == 32 + code,
        "unknown YSTB section layout"
    );
    Ok(Layout::Inline { code })
}

enum Layout {
    Split { count: usize, code: usize, args: usize, res: usize, lines: usize },
    Inline { code: usize },
}

/// Recover the 4-byte key from a known-zero offset field.
pub(crate) fn key_candidate(b: &[u8]) -> Result<Option<[u8; 4]>> {
    header(b, b"YSTB")?;
    Ok(match sections(b)? {
        Layout::Split { code, args, .. } if args >= 12 => {
            let at = 32 + code + 8;
            Some(b[at..at + 4].try_into()?)
        }
        Layout::Split { .. } => None,
        // The first descriptor of a non-empty first instruction sits at
        // code+6; its offset bytes 14..18 carry key[2], key[3], key[0], key[1].
        Layout::Inline { code, .. } if code >= 18 => {
            let s = &b[32 + 14..32 + 18];
            Some([s[2], s[3], s[0], s[1]])
        }
        Layout::Inline { .. } => None,
    })
}

fn xor(data: &[u8], key: [u8; 4]) -> Vec<u8> {
    data.iter().enumerate().map(|(i, b)| b ^ key[i & 3]).collect()
}

/// How a command's descriptors are encoded.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Plain,
    /// No data; inline form is a short record (4 bytes, 8 in 0.290).
    ReturnCode,
    /// Only the first descriptor has data; the rest are branch targets.
    Branch,
}

fn shape(commands: &[Command], op: u8) -> Shape {
    match commands.get(usize::from(op)).map(|c| c.name.as_str()) {
        Some("RETURNCODE") => Shape::ReturnCode,
        Some("IF" | "ELSE" | "LOOP") => Shape::Branch,
        _ => Shape::Plain,
    }
}

/// Decode one `ystNNNNN.ybn` against its release's command table.
pub(crate) fn script(b: &[u8], key: [u8; 4], commands: &[Command]) -> Result<Script> {
    let version = header(b, b"YSTB")?;
    let arg = |c: &mut Cur, res: &[u8], with_data: bool| -> Result<Arg> {
        let id = c.u16()?;
        let kind = c.u8()?;
        let op = c.u8()?;
        ensure!(op <= 8, "YSTB assignment operator {op}");
        let size = c.u32()?;
        let offset = c.u32()? as usize;
        let data = if !with_data || size == 0 {
            Vec::new()
        } else {
            res.get(offset..offset.checked_add(size as usize).context("YSTB argument overflow")?)
                .context("YSTB argument outside expression section")?
                .to_vec()
        };
        Ok(Arg { id, kind, op, size, data })
    };
    let mut out = Vec::new();
    match sections(b)? {
        Layout::Split { count, code, args, res, lines } => {
            let mut at = 32;
            let mut part = |n: usize| {
                let s = xor(&b[at..at + n], key);
                at += n;
                s
            };
            let (code, descs, res, lines) = (part(code), part(args), part(res), part(lines));
            ensure!(lines.len() == count * 4, "YSTB line table size");
            let mut d = Cur::new(&descs, 0);
            for i in 0..count {
                let op = code[i * 4];
                let argc = code[i * 4 + 1];
                let shape = shape(commands, op);
                let mut list = Vec::with_capacity(argc.into());
                for n in 0..argc {
                    let data = match shape {
                        Shape::Plain => true,
                        Shape::ReturnCode => false,
                        Shape::Branch => n == 0,
                    };
                    list.push(arg(&mut d, &res, data)?);
                }
                let line = u32::from_le_bytes(lines[i * 4..i * 4 + 4].try_into()?);
                out.push(Instr { op, args: list, line, at: i as u32 });
            }
            ensure!(d.done(), "YSTB descriptor count mismatch");
        }
        Layout::Inline { code } => {
            let code_bytes = xor(&b[32..32 + code], key);
            let res = xor(&b[32 + code..], key);
            let mut c = Cur::new(&code_bytes, 0);
            let mut remaining = MAX_FILE;
            while !c.done() {
                ensure!(out.len() < MAX_INSTRUCTIONS, "YSTB instruction budget");
                let at = c.at as u32;
                let op = c.u8()?;
                let argc = c.u8()?;
                let line = c.u32()?;
                let shape = shape(commands, op);
                if early::supports(version) {
                    let cmd = commands.get(usize::from(op)).context("early YSTB opcode")?;
                    let args = early::arguments(&mut c, &res, cmd, argc, shape, &mut remaining)?;
                    out.push(Instr { op, args, line, at });
                    continue;
                }
                let mut list = Vec::with_capacity(argc.into());
                if shape == Shape::ReturnCode {
                    ensure!(argc == 1, "inline RETURNCODE argument count");
                    let id = c.u16()?;
                    let (kind, op) = (c.u8()?, c.u8()?);
                    let size = if version == 290 { c.u32()? } else { 0 };
                    list.push(Arg { id, kind, op, size, data: Vec::new() });
                } else {
                    for n in 0..argc {
                        list.push(arg(&mut c, &res, shape == Shape::Plain || n == 0)?);
                    }
                }
                out.push(Instr { op, args: list, line, at });
            }
        }
    }
    Ok(Script { version, code: out })
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Label {
    pub name: String,
    pub offset: u32,
    pub script: u16,
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &c in data {
        a = (a + u32::from(c)) % 65521;
        b = (b + a) % 65521;
    }
    b << 16 | a
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// `ysl.ybn` (YSLB). Label ids are MurmurHash2 in later releases and
/// Adler-32 or CRC-32 in older ones; one function must verify every record.
pub(crate) fn labels(b: &[u8]) -> Result<Vec<Label>> {
    header(b, b"YSLB")?;
    let mut c = Cur::new(b, 8);
    let count = c.u32()? as usize;
    ensure!(count <= 1 << 20, "YSLB label budget");
    c.take(0x400)?;
    let mut out = Vec::with_capacity(count);
    let mut hashes = [true; 3];
    for _ in 0..count {
        let n = c.u8()?.into();
        let raw = c.take(n)?;
        let hash = c.u32()?;
        for (ok, f) in hashes.iter_mut().zip([murmur2, adler32, crc32]) {
            *ok &= f(raw) == hash;
        }
        let offset = c.u32()?;
        let script = c.u16()?;
        c.take(2)?;
        out.push(Label { name: sjis(raw)?, offset, script });
    }
    ensure!(c.done(), "YSLB trailing data");
    ensure!(hashes.contains(&true), "YSLB label hash mismatch");
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Initial {
    /// Type 0: a system variable this release's compiler does not define.
    Absent,
    Int(i64),
    Float(f64),
    Expr(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Variable {
    /// 1 global, 2 script static, 3 folder.
    pub scope: u8,
    /// Save group 1–4 (`G_INT` … `G_INT4`); 1 before 0.481.
    pub group: u8,
    pub script: u16,
    /// Ids below 1000 are the compiler's system variables.
    pub id: u16,
    /// 1 integer, 2 float, 3 string, 0 absent.
    pub kind: u8,
    pub dims: Vec<u32>,
    pub initial: Initial,
}

/// `ysv.ybn` (YSVR). From 0.481 a save-group byte follows the scope; the
/// 0.292, 0.466 and 0.479 engines read none and 0.495 reads one.
pub(crate) fn variables(b: &[u8]) -> Result<Vec<Variable>> {
    let version = header(b, b"YSVR")?;
    let mut c = Cur::new(b, 8);
    let count = c.u16()?;
    let mut out = Vec::with_capacity(count.into());
    for _ in 0..count {
        let scope = c.u8()?;
        ensure!((1..=3).contains(&scope), "YSVR scope {scope}");
        let group = if version >= 481 { c.u8()? } else { 1 };
        let script = c.u16()?;
        let id = c.u16()?;
        let kind = c.u8()?;
        let n = c.u8()?;
        ensure!(n <= 8, "YSVR dimension count");
        let dims = (0..n).map(|_| c.u32()).collect::<Result<Vec<_>>>()?;
        let initial = match kind {
            0 => {
                ensure!(id < USER_VARIABLE_BASE, "YSVR absent user variable {id}");
                Initial::Absent
            }
            1 => Initial::Int(i64::from_le_bytes(c.take(8)?.try_into()?)),
            2 => Initial::Float(f64::from_le_bytes(c.take(8)?.try_into()?)),
            3 => {
                let n = c.u16()?.into();
                Initial::Expr(c.take(n)?.to_vec())
            }
            _ => bail!("YSVR variable type {kind}"),
        };
        out.push(Variable { scope, group, script, id, kind, dims, initial });
    }
    ensure!(c.done(), "YSVR trailing data");
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SourceFile {
    pub index: u32,
    pub path: String,
    /// A negative variable count marks a source with no compiled script.
    pub compiled: bool,
}

/// `yst_list.ybn` (YSTL): compiled script index to original source path,
/// then FILETIME, variable and label counts, and a text count from 0.470.
pub(crate) fn script_list(b: &[u8]) -> Result<Vec<SourceFile>> {
    if !b.starts_with(b"YSTL") {
        return early::list(b);
    }
    let version = header(b, b"YSTL")?;
    let mut c = Cur::new(b, 8);
    let count = c.u32()? as usize;
    ensure!(count <= 99_999, "YSTL script budget");
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let index = c.u32()?;
        ensure!(index as usize == i, "YSTL script index order");
        let n = c.u32()? as usize;
        ensure!(n <= 260, "YSTL path length");
        let path = sjis(c.take(n)?)?.replace('\\', "/");
        c.take(8)?;
        // In 0.238 each record ends at FILETIME. Only macro files
        // can have an index without a corresponding compiled body.
        let compiled = if version == 238 {
            true
        } else {
            let vars = c.u32()? as i32;
            c.take(if version >= 470 { 8 } else { 4 })?;
            vars >= 0
        };
        out.push(SourceFile { index, path, compiled });
    }
    ensure!(c.done(), "YSTL trailing data");
    Ok(out)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProjectConfig {
    pub version: u32,
    pub canvas: [u32; 2],
    pub caption: String,
}

/// `yscfg.ybn` (YSCF).
pub(crate) fn project_config(b: &[u8]) -> Result<ProjectConfig> {
    let version = if b.starts_with(b"YSCF0001") { 1 } else { header(b, b"YSCF")? };
    // The 0.255 and 0.292 loaders read the size at 0x14; 0.466 and later at
    // 0x10.
    let mut c = Cur::new(b, if version < 300 { 0x14 } else { 0x10 });
    let canvas = [c.u32()?, c.u32()?];
    ensure!(
        canvas.iter().all(|v| (1..=8192).contains(v)),
        "YSCF screen size"
    );
    // The caption is the trailing length-prefixed field in every revision.
    let caption = (16..b.len().saturating_sub(1))
        .rev()
        .find_map(|at| {
            let n = usize::from(u16::from_le_bytes([b[at], b[at + 1]]));
            (n > 0 && at + 2 + n == b.len())
                .then(|| sjis(&b[at + 2..]).ok())
                .flatten()
        })
        .unwrap_or_default();
    Ok(ProjectConfig { version, canvas, caption })
}

/// Name resolution for compiled variable ids.
pub(crate) struct Names<'a> {
    pub system: &'a [(&'static str, u8, &'static [u32])],
    /// `ysc.ybn` key-code table; `_CODE_*` constants lower to its values.
    pub codes: Option<Vec<u8>>,
    pub version: u32,
    /// Compiler-variable slots this release leaves undefined (YSVR type 0);
    /// the compiler reuses them for locals.
    pub absent: std::collections::BTreeSet<u16>,
}
impl Names<'_> {
    fn variable(&self, qualifier: u8, id: u16) -> Result<String> {
        // 0x23 is the numeric-to-string reference before 0.300 and a string
        // reference afterwards; 0x60 is an integer reference.
        let sigil = match (qualifier, self.version < 300) {
            (b'@', _) => "@",
            (b'$', _) => "$",
            (0x23, true) => "$@",
            (0x23, false) => "&$",
            (0x60, false) => "&@",
            _ => bail!("YBN variable qualifier {qualifier:#04x}"),
        };
        // Slots the release leaves undefined hold locals.
        let defined = self.system.len() > usize::from(id) && !self.absent.contains(&id);
        if id >= USER_VARIABLE_BASE || (!self.system.is_empty() && !defined) {
            return Ok(format!("{sigil}V{id}"));
        }
        let (name, ..) = *self.system.get(usize::from(id)).with_context(|| {
            format!(
                "YU-RIS {} system variable id {id} has no name (stock releases: {:?})",
                self.version,
                witnessed_releases()
            )
        })?;
        if name.starts_with("_CODE_") && sigil == "@" {
            if early::supports(self.version) {
                return Ok(early::key(id)?.to_string());
            }
            let first = self.system.iter().position(|(n, ..)| n.starts_with("_CODE_")).unwrap();
            let code = self
                .codes
                .as_ref()
                .and_then(|t| t.get(usize::from(id) - first))
                .with_context(|| format!("YU-RIS key code {name} without ysc.ybn table"))?;
            return Ok(code.to_string());
        }
        Ok(format!("{sigil}{name}"))
    }
}

const ATOM: u8 = 20;
const UNARY: u8 = 10;

fn binary(op: u8) -> Option<(&'static str, u8)> {
    Some(match op {
        b'|' => ("||", 1),
        b'&' => ("&&", 2),
        b'O' => ("|", 3),
        b'^' => ("^", 4),
        b'A' => ("&", 5),
        b'=' => ("==", 6),
        b'!' => ("!=", 6),
        b'<' => ("<", 7),
        b'>' => (">", 7),
        b'S' => ("<=", 7),
        b'Z' => (">=", 7),
        b'+' => ("+", 8),
        b'-' => ("-", 8),
        b'*' => ("*", 9),
        b'/' => ("/", 9),
        b'%' => ("%", 9),
        _ => return None,
    })
}

/// Keep the authored delimiter when the body contains a double quote.
fn quoted(raw: &[u8]) -> Result<String> {
    let text = sjis(raw)?;
    let inner = crate::yst_syntax::unquote(&text).context("YBN string literal is not quoted")?;
    let delimiter = ['"', '\'', '`'].into_iter().find(|d| !inner.contains(*d)).context("YBN string literal uses every delimiter")?;
    Ok(format!("{delimiter}{inner}{delimiter}"))
}

/// Decode expression bytecode into the equivalent YU-RIS source form.
pub(crate) fn expression(b: &[u8], names: &Names) -> Result<String> {
    let tokens;
    let b = if early::supports(names.version) {
        tokens = early::expression_tokens(b)?;
        tokens.as_slice()
    } else {
        b
    };
    expression_inner(b, names).with_context(|| {
        let hex: Vec<_> = b.iter().take(48).map(|c| format!("{c:02x}")).collect();
        format!("YBN expression [{}{}]", hex.join(" "), if b.len() > 48 { " …" } else { "" })
    })
}

fn expression_inner(b: &[u8], names: &Names) -> Result<String> {
    enum Item {
        Value(String, u8),
        Index(String),
    }
    let mut stack: Vec<Item> = Vec::new();
    let pop = |stack: &mut Vec<Item>| -> Result<(String, u8)> {
        match stack.pop() {
            Some(Item::Value(s, p)) => Ok((s, p)),
            _ => bail!("YBN expression stack underflow"),
        }
    };
    let mut c = Cur::new(b, 0);
    while !c.done() {
        ensure!(stack.len() <= 256, "YBN expression stack budget");
        let op = c.u8()?;
        let n = c.u16()?.into();
        let p = c.take(n)?;
        let int = |s: &[u8]| -> Result<String> {
            Ok(match s.len() {
                1 => (s[0] as i8).to_string(),
                2 => i16::from_le_bytes(s.try_into()?).to_string(),
                4 => i32::from_le_bytes(s.try_into()?).to_string(),
                8 => i64::from_le_bytes(s.try_into()?).to_string(),
                _ => bail!("YBN integer literal width"),
            })
        };
        let literal = |s: String| {
            let prec = if s.starts_with('-') { UNARY } else { ATOM };
            Item::Value(s, prec)
        };
        match op {
            b'B' | b'W' | b'I' | b'L' => stack.push(literal(int(p)?)),
            b'F' => {
                let v = f64::from_le_bytes(p.try_into().context("YBN float literal")?);
                ensure!(v.is_finite(), "YBN float literal");
                let mut s = format!("{v:?}");
                if !s.contains(['.', 'e']) {
                    s.push_str(".0");
                }
                stack.push(literal(s));
            }
            b'M' => stack.push(Item::Value(quoted(p)?, ATOM)),
            b'H' | b'v' => {
                ensure!(p.len() == 3, "YBN variable operand");
                let mut s = names.variable(p[0], u16::from_le_bytes([p[1], p[2]]))?;
                if op == b'v' {
                    s.push_str("()");
                }
                stack.push(Item::Value(s, ATOM));
            }
            b'V' => {
                ensure!(p.len() == 3, "YBN indexed variable operand");
                stack.push(Item::Index(names.variable(p[0], u16::from_le_bytes([p[1], p[2]]))?));
            }
            b',' => {}
            b')' => {
                let mut indices = Vec::new();
                loop {
                    match stack.pop() {
                        Some(Item::Value(s, _)) => indices.push(s),
                        Some(Item::Index(name)) => {
                            ensure!(!indices.is_empty(), "YBN empty variable index");
                            indices.reverse();
                            stack.push(Item::Value(format!("{name}({})", indices.join(",")), ATOM));
                            break;
                        }
                        None => bail!("YBN variable index without base"),
                    }
                }
            }
            b'R' => {
                let (s, prec) = pop(&mut stack)?;
                let s = if prec < UNARY { format!("({s})") } else { s };
                stack.push(Item::Value(format!("-{s}"), UNARY));
            }
            b'i' | b's' => {
                let (s, prec) = pop(&mut stack)?;
                let sigil = if op == b'i' { '@' } else { '$' };
                let s = if prec == ATOM && s.starts_with(['@', '$']) {
                    format!("{sigil}{s}")
                } else {
                    format!("{sigil}({s})")
                };
                stack.push(Item::Value(s, ATOM));
            }
            // A lone final `&` operand is a reference argument (`&@X`).
            b'A' if stack.len() == 1 && c.done() => {
                let (s, prec) = pop(&mut stack)?;
                let s = if prec < ATOM { format!("({s})") } else { s };
                stack.push(Item::Value(format!("&{s}"), UNARY));
            }
            _ => {
                let (text, prec) = binary(op)
                    .with_context(|| format!("unknown YBN expression opcode {op:#04x}"))?;
                let (r, rp) = pop(&mut stack)?;
                let (l, lp) = pop(&mut stack)?;
                let l = if lp < prec { format!("({l})") } else { l };
                let r = if rp <= prec { format!("({r})") } else { r };
                stack.push(Item::Value(format!("{l} {text} {r}"), prec));
            }
        }
    }
    let (s, _) = pop(&mut stack)?;
    ensure!(stack.is_empty(), "YBN expression leaves extra operands");
    Ok(s)
}

/// A lowered statement: native source, or dialogue text which must not be
/// reinterpreted as a command.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Stmt {
    Code(String),
    Text(String),
}

const ASSIGN: [&str; 9] = ["=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^="];

fn arg_value(arg: &Arg, names: &Names) -> Result<String> {
    if arg.data.is_empty() {
        return Ok(String::new());
    }
    expression(&arg.data, names)
}

const DECLARATIONS: &[&str] = &[
    "INT", "FLT", "STR", "G_INT", "G_INT2", "G_INT3", "G_INT4", "G_FLT", "G_FLT2", "G_FLT3",
    "G_FLT4", "G_STR", "G_STR2", "G_STR3", "G_STR4", "S_INT", "S_FLT", "S_STR", "F_INT", "F_FLT",
    "F_STR",
];

/// Lower one compiled script to `(source line, statement)` pairs. Text
/// fragments on one source line form a single dialogue statement.
pub(crate) fn lower(
    script: &Script,
    commands: &[Command],
    names: &Names,
    labels: &BTreeMap<u32, Vec<String>>,
) -> Result<Vec<(usize, Stmt)>> {
    let mut out = Vec::with_capacity(script.code.len());
    let mut text = String::new();
    let mut text_line = 0;
    let mut pending: Vec<String> = Vec::new();
    let flush = |out: &mut Vec<(usize, Stmt)>, text: &mut String, line: usize| {
        if !text.is_empty() {
            out.push((line, Stmt::Text(std::mem::take(text))));
        }
    };
    for (pc, ins) in script.code.iter().enumerate() {
        let line = ins.line as usize;
        if line != text_line {
            flush(&mut out, &mut text, text_line);
        }
        if let Some(names) = labels.get(&ins.at) {
            flush(&mut out, &mut text, text_line);
            for name in names {
                out.push((line, Stmt::Code(format!("#{name}"))));
            }
        }
        let cmd = commands
            .get(usize::from(ins.op))
            .with_context(|| format!("YBN opcode {} outside command table", ins.op))?;
        let at = || format!("compiled {} at instruction {pc}", cmd.name);
        let argc = ins.args.len();
        let mut code = |out: &mut Vec<(usize, Stmt)>, text: &mut String, s: String| {
            flush(out, text, text_line);
            for p in pending.drain(..) {
                out.push((line, Stmt::Code(p)));
            }
            out.push((line, Stmt::Code(s)));
        };
        match cmd.name.as_str() {
            "FILEEXEC" if early::supports(script.version) => {
                let mut launch = String::from("FILEACT[EXEC=1");
                for arg in &ins.args {
                    let key = cmd.attrs.get(usize::from(arg.id)).context("FILEEXEC field")?;
                    launch.push_str(&format!(" {key}={}", arg_value(arg, names)?));
                }
                launch.push(']');
                code(&mut out, &mut text, launch);
            }
            "G_INT" | "G_STR" | "G_FLT" | "S_INT" | "S_STR" | "S_FLT" if early::supports(script.version) => {
                ensure!(argc == 2, "early declaration");
                let target = arg_value(&ins.args[0], names).with_context(at)?;
                code(&mut out, &mut text, format!("{}[{target}]", cmd.name));
            }
            "LABEL" if early::supports(script.version) => {
                ensure!(labels.contains_key(&ins.at), "early LABEL missing from YSL");
            }
            "WORD" | "_" | "VWORD" => {
                ensure!(argc == 1, "{}", at());
                if text.is_empty() {
                    text_line = line;
                    for p in pending.drain(..) {
                        out.push((line, Stmt::Code(p)));
                    }
                }
                if cmd.name == "WORD" {
                    text.push_str(&sjis(&ins.args[0].data)?);
                } else {
                    text.push_str(&format!("_[{}]", arg_value(&ins.args[0], names).with_context(at)?));
                }
                continue;
            }
            "RETURNCODE" => {
                ensure!(argc == 1, "{}", at());
                match ins.args[0].size {
                    // End of a source line that output text: the engine
                    // queues the line-end codes and yields (`0x44c390` in
                    // 0.495, `0x44b73c` in 0.555, `0x433cdc` in 0.292).
                    0 if !text.is_empty() => {
                        flush(&mut out, &mut text, text_line);
                        out.push((line, Stmt::Code("RETURNCODE[]".into())));
                    }
                    0 => out.push((line, Stmt::Code("RETURNCODE[]".into()))),
                    1 => pending.push("PREP[TEXTVAL=1]".into()),
                    n => bail!("{}: RETURNCODE size {n}", at()),
                }
                continue;
            }
            "IF" | "ELSE" if argc == 3 => {
                let cond = arg_value(&ins.args[0], names).with_context(at)?;
                code(&mut out, &mut text, format!("{}[{cond}]", cmd.name));
            }
            "ELSE" => {
                ensure!(argc == 0, "{}", at());
                code(&mut out, &mut text, "ELSE[]".into());
            }
            "LOOP" => {
                ensure!(argc == 2, "{}", at());
                let set = arg_value(&ins.args[0], names).with_context(at)?;
                let s = if set == "-1" { "LOOP[]".into() } else { format!("LOOP[SET={set}]") };
                code(&mut out, &mut text, s);
            }
            "IF" => bail!("{}: {argc} arguments", at()),
            name if name == "LET" || DECLARATIONS.contains(&name) => {
                ensure!(argc == 2 && ins.args[1].op == 0, "{}", at());
                let target = arg_value(&ins.args[0], names).with_context(at)?;
                let value = arg_value(&ins.args[1], names).with_context(at)?;
                let s = if name == "LET" {
                    format!("{target} {} {value}", ASSIGN[usize::from(ins.args[0].op)])
                } else if value == "0" || value.is_empty() {
                    format!("{name}[{target}]")
                } else {
                    format!("{name}[{target}={value}]")
                };
                code(&mut out, &mut text, s);
            }
            name => {
                let mut fields = Vec::with_capacity(argc);
                for arg in &ins.args {
                    let key = cmd
                        .attrs
                        .get(usize::from(arg.id))
                        .filter(|k| !k.is_empty())
                        .with_context(|| format!("{}: attribute {}", at(), arg.id))?;
                    let value = arg_value(arg, names).with_context(at)?;
                    // A literal label operand is a source name; a computed
                    // label (`$S + ".OVER"`) stays an expression.
                    let literal = value.len() >= 2
                        && value.starts_with('"')
                        && value.ends_with('"')
                        && !value[1..value.len() - 1].contains('"');
                    let value = if key == "#" && literal {
                        value[1..value.len() - 1].trim_start_matches('#').to_owned()
                    } else {
                        value
                    };
                    fields.push(format!("{key}{}{value}", ASSIGN[usize::from(arg.op)]));
                }
                code(&mut out, &mut text, format!("{name}[{}]", fields.join(" ")));
            }
        }
        text_line = line;
    }
    flush(&mut out, &mut text, text_line);
    ensure!(pending.is_empty(), "RETURNCODE prefix at end of script");
    Ok(out)
}

/// A complete compiled project lowered to source statements.
pub(crate) struct Project {
    pub source_paths: Vec<String>,
    pub scripts: Vec<(String, Vec<(usize, Stmt)>)>,
    pub globals: Vec<String>,
    /// System variables the release defines (YSVR ids below 1000), with
    /// their compiled initial values.
    pub system: Vec<SystemVar>,
    /// Global save group and type (1 int, 2 float, 3 string) by name `V<id>`.
    pub groups: std::collections::BTreeMap<String, (u8, u8)>,
    /// YSTB engine version (release number, e.g. 292, 495, 555).
    pub version: u32,
}

/// One compiled system-variable slot: the engine stores system variables
/// as ordinary variables; live state (input, time, call parameters)
/// overrides the stored value when read.
#[derive(Clone, Debug)]
pub(crate) struct SystemVar {
    pub name: String,
    /// 1 integer, 2 float, 3 string.
    pub kind: u8,
    pub dims: Vec<usize>,
    /// Lowered initial value expression, if any.
    pub initial: Option<String>,
}

fn system_declarations(vars: &[Variable], names: &Names) -> Result<Vec<SystemVar>> {
    let mut out = Vec::new();
    for v in vars.iter().filter(|v| v.id < USER_VARIABLE_BASE && v.kind != 0) {
        let Some((name, ..)) = names.system.get(usize::from(v.id)) else { continue };
        if names.absent.contains(&v.id) || name.is_empty() {
            continue;
        }
        let initial = match &v.initial {
            Initial::Absent | Initial::Int(0) => None,
            Initial::Float(f) if *f == 0. => None,
            Initial::Int(n) => Some(n.to_string()),
            Initial::Float(f) => Some(format!("{f:?}")),
            Initial::Expr(e) if e.is_empty() => None,
            Initial::Expr(e) => Some(expression(e, names)?).filter(|e| e != "\"\""),
        };
        ensure!(v.dims.len() <= 8, "YSVR system variable dimensions");
        out.push(SystemVar { name: (*name).to_owned(), kind: v.kind, dims: v.dims.iter().map(|d| *d as usize).collect(), initial });
    }
    Ok(out)
}

fn global_declarations(vars: &[Variable], names: &Names) -> Result<Vec<String>> {
    let mut out = Vec::with_capacity(vars.len());
    for v in vars.iter().filter(|v| v.id >= USER_VARIABLE_BASE) {
        let (decl, sigil) = match v.kind {
            1 => ("G_INT", '@'),
            2 => ("G_FLT", '@'),
            3 => ("G_STR", '$'),
            k => bail!("YSVR user variable type {k}"),
        };
        let name = format!("{sigil}V{}", v.id);
        let initial = match &v.initial {
            Initial::Absent | Initial::Int(0) => None,
            Initial::Float(f) if *f == 0. => None,
            Initial::Int(n) => Some(n.to_string()),
            Initial::Float(f) => Some(format!("{f:?}")),
            Initial::Expr(e) if e.is_empty() => None,
            Initial::Expr(e) => Some(expression(e, names)?).filter(|e| e != "\"\""),
        };
        out.push(match (v.dims.as_slice(), initial) {
            ([], None) => format!("{decl}[{name}]"),
            ([], Some(value)) => format!("{decl}[{name}={value}]"),
            (dims, value) => {
                let dims: Vec<_> = dims.iter().map(u32::to_string).collect();
                let value = value.map(|v| format!("={v}")).unwrap_or_default();
                format!("{decl}[{name}({}){value}]", dims.join(","))
            }
        });
    }
    Ok(out)
}

/// The system-variable table for a release. Without a stock table for the
/// release, a table is accepted when the project's own YSVR system records
/// (type and dimensions per id) all agree with it; the nearest such release
/// wins.
fn system_table(version: u32, vars: &[Variable]) -> Option<&'static Table> {
    if let Some(t) = builtin(version) {
        return Some(t);
    }
    let records: Vec<_> = vars.iter().filter(|v| v.id < USER_VARIABLE_BASE && v.kind != 0).collect();
    if records.is_empty() {
        return None;
    }
    super::ybn_tables::TABLES
        .iter()
        .filter(|t| {
            records.iter().all(|v| {
                t.system
                    .get(usize::from(v.id))
                    .is_some_and(|(_, kind, dims)| *kind == v.kind && **dims == v.dims[..])
            })
        })
        .min_by_key(|t| t.releases.iter().map(|r| r.abs_diff(version)).min())
}

/// Load `ysbin/` through `read(file name)`. Every compiled script must lower
/// under one recovered key; unknown opcodes and layouts are errors.
pub(crate) fn project(read: &mut dyn FnMut(&str) -> Result<Option<Vec<u8>>>) -> Result<Project> {
    let index = read("yst_list.ybn")?.context("missing ysbin/yst_list.ybn")?;
    let list = script_list(&index)?;
    let early = !index.starts_with(b"YSTL");
    let compact = !early && header(&index, b"YSTL")? == 238;
    let expected = if early {
        let b = read("yst.ybn")?.context("missing early ysbin/yst.ybn")?;
        Some(early::version(&b, list.len())?)
    } else {
        None
    };
    let mut files = Vec::with_capacity(list.len());
    for f in list.iter().filter(|f| f.compiled) {
        let name = format!("yst{:05}.ybn", f.index);
        let bytes = read(&name)?;
        if ((early && f.index != 1) || (compact && f.index != 0)) && bytes.is_none() && early::macro_source(&f.path) {
            continue;
        }
        let bytes = bytes.with_context(|| format!("missing ysbin/{name} for {}", f.path))?;
        files.push((f, bytes));
    }
    ensure!(!files.is_empty(), "no compiled YU-RIS scripts");
    let version = header(&files[0].1, b"YSTB")?;
    ensure!(
        expected == early::supports(version).then_some(version) && compact == (version == 238),
        "mismatched YST index and script version"
    );
    let ysc = read("ysc.ybn")?;
    let codes = ysc.as_ref().filter(|b| b.len() >= 256).map(|b| b[b.len() - 256..].to_vec());
    let commands = match &ysc {
        Some(b) => commands(b)?.1,
        None if early => early::commands(version),
        None => builtin(version)
            .with_context(|| format!("YU-RIS {version} needs ysbin/ysc.ybn or a stock command table"))?
            .commands
            .iter()
            .map(|(n, a)| Command { name: (*n).into(), attrs: a.iter().map(|s| (*s).into()).collect() })
            .collect(),
    };
    let vars = match read("ysv.ybn")? {
        Some(b) if early => early::variables(&b)?,
        Some(b) => variables(&b)?,
        None => Vec::new(),
    };
    let legacy = if compact {
        // 0.238 predates the two drop-file slots and aggregate pad
        // arrays. Validate the system layout before binding by index.
        let sdk = builtin(255).context("missing beta-2 system table")?.system;
        let system = [&sdk[..14], &sdk[16..243], &sdk[244..407], &sdk[408..534]].concat();
        let mut records = vars.iter().filter(|v| v.id < USER_VARIABLE_BASE && v.kind != 0);
        ensure!(system.iter().enumerate().all(|(i, (_, kind, dims))| {
            records.next().is_some_and(|v| usize::from(v.id) == i && v.kind == *kind && v.dims == *dims)
        }) && records.next().is_none(), "incompatible 0.238 YSVR system layout");
        Some(system)
    } else {
        early.then(early::system)
    };
    let names = Names {
        system: legacy.as_deref().unwrap_or_else(|| system_table(version, &vars).map_or(&[], |t| t.system)),
        codes,
        version,
        absent: vars.iter().filter(|v| v.id < USER_VARIABLE_BASE && v.kind == 0).map(|v| v.id).collect(),
    };
    let mut at: BTreeMap<u32, BTreeMap<u32, Vec<String>>> = BTreeMap::new();
    if let Some(b) = read("ysl.ybn")? {
        let labels = if early { early::labels(&b, version)? } else { labels(&b)? };
        for l in labels {
            at.entry(u32::from(l.script)).or_default().entry(l.offset).or_default().push(l.name);
        }
    }
    let mut keys = vec![[0; 4]];
    if early {
        ensure!(at.keys().all(|n| files.binary_search_by_key(n, |(f, _)| f.index).is_ok()),
            "early YSL references missing script");
        keys.push([0x80; 4]);
    }
    for (_, b) in files.iter().filter(|_| !early) {
        if let Some(k) = key_candidate(b)?
            && !keys.contains(&k)
        {
            keys.push(k);
        }
    }
    let empty = BTreeMap::new();
    let mut failure = None;
    for key in keys {
        let lowered: Result<Vec<_>> = files
            .iter()
            .map(|(f, b)| {
                let s = script(b, key, &commands).with_context(|| format!("script {}", f.path))?;
                ensure!(s.version == version, "mixed YSTB engine versions");
                let labels = at.get(&f.index).unwrap_or(&empty);
                ensure!(
                    labels.keys().all(|p| {
                        (!early && *p as usize >= s.code.len()) || s.code.binary_search_by_key(p, |i| i.at).is_ok()
                    }),
                    "YSLB label outside instruction boundaries"
                );
                let lines = lower(&s, &commands, &names, labels)
                    .with_context(|| format!("compiled script {}", f.path))?;
                Ok((f.path.clone(), lines))
            })
            .collect();
        match lowered {
            Ok(scripts) => {
                let globals = global_declarations(&vars, &names)?;
                let system = system_declarations(&vars, &names)?;
                let groups = vars.iter().filter(|v| v.id >= USER_VARIABLE_BASE && v.scope == 1).map(|v| (format!("V{}", v.id), (v.group.max(1), v.kind))).collect();
                let source_paths = if early {
                    std::iter::once(String::new()).chain(list.iter().map(|f| f.path.clone())).collect()
                } else if compact {
                    list.iter().map(|f| f.path.clone()).collect()
                } else {
                    scripts.iter().map(|(path, _)| path.clone()).collect()
                };
                return Ok(Project { scripts, source_paths, globals, system, groups, version });
            }
            Err(e) => failure = Some(e),
        }
    }
    Err(failure.unwrap()).context("no recovered YSTB key decodes every compiled script")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn op(code: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![code];
        v.extend_from_slice(&(payload.len() as u16).to_le_bytes());
        v.extend_from_slice(payload);
        v
    }
    fn var(sigil: u8, id: u16) -> [u8; 3] {
        let [a, b] = id.to_le_bytes();
        [sigil, a, b]
    }

    /// Encode a split-layout YSTB the way the 0.495 loader reads it.
    pub(crate) fn split_ystb(code: &[(u8, Vec<(u16, u8, u8, Vec<u8>)>)], key: [u8; 4]) -> Vec<u8> {
        let (mut ops, mut descs, mut res, mut lines) = (vec![], vec![], vec![], vec![]);
        for (i, (op, args)) in code.iter().enumerate() {
            ops.extend_from_slice(&[*op, args.len() as u8, 0, 0]);
            for (id, kind, aop, data) in args {
                descs.extend_from_slice(&id.to_le_bytes());
                descs.extend_from_slice(&[*kind, *aop]);
                descs.extend_from_slice(&(data.len() as u32).to_le_bytes());
                descs.extend_from_slice(&(res.len() as u32).to_le_bytes());
                res.extend_from_slice(data);
            }
            lines.extend_from_slice(&(i as u32 + 1).to_le_bytes());
        }
        let mut b = b"YSTB".to_vec();
        for v in [495, code.len(), ops.len(), descs.len(), res.len(), lines.len(), 0] {
            b.extend_from_slice(&(v as u32).to_le_bytes());
        }
        for s in [ops, descs, res, lines] {
            b.extend(xor(&s, key));
        }
        b
    }

    fn names() -> Names<'static> {
        Names { system: builtin(495).unwrap().system, codes: None, version: 495, absent: Default::default() }
    }
    fn table_commands(version: u32) -> Vec<Command> {
        builtin(version)
            .unwrap()
            .commands
            .iter()
            .map(|(n, a)| Command { name: (*n).into(), attrs: a.iter().map(|s| (*s).into()).collect() })
            .collect()
    }
    fn opcode(version: u32, name: &str) -> u8 {
        builtin(version).unwrap().commands.iter().position(|(n, _)| *n == name).unwrap() as u8
    }

    #[test]
    fn murmur_label_ids_match_the_engine_lookup() {
        // MurmurHash2 seeded by length (m = 0x5bd1e995, r = 24).
        assert_eq!(murmur2(b""), 0);
        assert_eq!(murmur2(b"a"), 0x92685f5e);
        assert_eq!(murmur2(b"abcd"), 0x26873021);
        assert_ne!(murmur2(b"ES.ERIS"), murmur2(b"ES.ERIs"));
    }

    #[test]
    fn stock_tables_place_go_and_gosub_at_engine_opcodes() {
        for (v, go) in [(285, 24), (292, 24), (466, 28), (479, 28), (495, 43)] {
            assert_eq!((opcode(v, "GO"), opcode(v, "GOSUB")), (go, go + 1), "{v}");
        }
        assert_eq!(opcode(285, "RETURNCODE"), 56);
        assert_eq!(opcode(292, "GOSUB"), 25);
        assert_eq!(opcode(292, "RETURNCODE"), 56);
        assert_eq!(opcode(495, "GO"), 43);
        assert_eq!(opcode(495, "GOSUB"), 44);
        assert_eq!(builtin(495).unwrap().system[132].0, "_MENUCODE");
        assert_eq!(builtin(495).unwrap().system[145].0, "_KEYLAST");
        // 0.481-0.493 share one table; 0.470 lies between different tables.
        assert!(std::ptr::eq(builtin(481).unwrap(), builtin(493).unwrap()));
        assert!(!std::ptr::eq(builtin(480).unwrap(), builtin(481).unwrap()));
        assert!(builtin(470).is_none() && builtin(100).is_none() && builtin(999).is_none());
    }

    #[test]
    fn expressions_restore_precedence_indices_and_conversions() {
        let n = names();
        let mut b = op(b'H', &var(b'@', 1000));
        b.extend(op(b'B', &[2]));
        b.extend(op(b'W', &3i16.to_le_bytes()));
        b.extend(op(b'+', &[]));
        b.extend(op(b'*', &[]));
        assert_eq!(expression(&b, &n).unwrap(), "@V1000 * (2 + 3)");

        let mut b = op(b'V', &var(b'$', 1001));
        b.extend(op(b'B', &[1]));
        b.extend(op(b',', &[]));
        b.extend(op(b'H', &var(b'@', 145)));
        b.extend(op(b')', &[0]));
        b.extend(op(b'M', b"'x'"));
        b.extend(op(b'+', &[]));
        assert_eq!(expression(&b, &n).unwrap(), r#"$V1001(1,@_KEYLAST) + "x""#);

        let mut b = op(b'H', &var(b'@', 1002));
        b.extend(op(b's', &[]));
        assert_eq!(expression(&b, &n).unwrap(), "$@V1002");

        let mut b = op(b'I', &5i32.to_le_bytes());
        b.extend(op(b'R', &[]));
        b.extend(op(b'B', &[1]));
        b.extend(op(b'-', &[]));
        b.extend(op(b'B', &[0]));
        b.extend(op(b'Z', &[]));
        assert_eq!(expression(&b, &n).unwrap(), "-5 - 1 >= 0");
        assert!(expression(&op(b'?', &[]), &n).is_err());
        assert!(expression(&op(b'+', &[]), &n).is_err());
    }

    #[test]
    fn split_layout_key_recovery_and_lowering() {
        let key = [0x96, 0xac, 0x6f, 0xd3];
        let n = names();
        let str_lit = |s: &str| op(b'M', format!("\"{s}\"").as_bytes());
        let cg_attrs = builtin(495).unwrap().commands[usize::from(opcode(495, "CG"))].1;
        let file = cg_attrs.iter().position(|a| *a == "FILE").unwrap() as u16;
        let code = vec![
            (opcode(495, "CG"), vec![(file, 3, 0, str_lit("cg/bg"))]),
            (opcode(495, "LET"), vec![(0, 3, 1, op(b'H', &var(b'@', 1000))), (1, 3, 0, op(b'B', &[1]))]),
            (opcode(495, "WORD"), vec![(0, 0, 0, "本文".encode_sjis())]),
            (opcode(495, "RETURNCODE"), vec![(0, 0, 0, vec![])]),
            (opcode(495, "GO"), vec![(0, 3, 0, str_lit("NEXT"))]),
        ];
        let bytes = split_ystb(&code, key);
        assert_eq!(key_candidate(&bytes).unwrap(), Some(key));
        let parsed = script(&bytes, key, &table_commands(495)).unwrap();
        assert_eq!(parsed.version, 495);
        assert_eq!(parsed.code[1].line, 2);
        let labels = BTreeMap::from([(4, vec!["NEXT".to_owned()])]);
        let lines = lower(&parsed, &table_commands(495), &n, &labels).unwrap();
        let code = |s: &str| Stmt::Code(s.into());
        let text: Vec<_> = lines.into_iter().map(|(_, s)| s).collect();
        assert_eq!(
            text,
            [code(r#"CG[FILE="cg/bg"]"#), code("@V1000 += 1"), Stmt::Text("本文".into()), code("RETURNCODE[]"), code("#NEXT"), code("GO[#=NEXT]")]
        );
        let wrong = script(&bytes, [0; 4], &table_commands(495));
        assert!(wrong.is_err() || lower(&wrong.unwrap(), &table_commands(495), &n, &labels).is_err());
    }

    trait Sjis {
        fn encode_sjis(&self) -> Vec<u8>;
    }
    impl Sjis for str {
        fn encode_sjis(&self) -> Vec<u8> {
            encoding_rs::SHIFT_JIS.encode(self).0.into_owned()
        }
    }

    #[test]
    fn inline_layout_reads_fixed_returncode_records() {
        let key = [1, 2, 3, 4];
        let res = op(b'M', b"\"L\"");
        let mut code = vec![24, 1, 7, 0, 0, 0];
        code.extend_from_slice(&0u16.to_le_bytes());
        code.extend_from_slice(&[3, 0]);
        code.extend_from_slice(&(res.len() as u32).to_le_bytes());
        code.extend_from_slice(&0u32.to_le_bytes());
        code.extend_from_slice(&[56, 1, 8, 0, 0, 0, 0, 0, 0, 0]);
        let mut b = b"YSTB".to_vec();
        for v in [292u32, code.len() as u32, res.len() as u32, 32 + code.len() as u32, 0, 0, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend(xor(&code, key));
        b.extend(xor(&res, key));
        assert_eq!(key_candidate(&b).unwrap(), Some(key));
        let s = script(&b, key, &table_commands(292)).unwrap();
        assert_eq!(s.code.len(), 2);
        assert_eq!((s.code[0].op, s.code[0].line, s.code[1].line), (24, 7, 8));
        let lines = lower(&s, &table_commands(292), &names_292(), &BTreeMap::new()).unwrap();
        assert_eq!(lines[0].1, Stmt::Code("GO[#=L]".into()));
    }
    fn names_292() -> Names<'static> {
        Names { system: builtin(292).unwrap().system, codes: None, version: 292, absent: Default::default() }
    }

    #[test]
    fn compact_238_list_keeps_macro_indices_and_rejects_truncation() {
        let mut b = b"YSTL".to_vec();
        b.extend(238u32.to_le_bytes());
        b.extend(3u32.to_le_bytes());
        for (i, name) in ["init.yst", "lib/macro.yst", "start.txt"].iter().enumerate() {
            b.extend((i as u32).to_le_bytes());
            b.extend((name.len() as u32).to_le_bytes());
            b.extend(name.as_bytes());
            b.extend(17u64.to_le_bytes());
        }
        let list = script_list(&b).unwrap();
        assert!(early::macro_source(&list[1].path));
        assert_eq!(list[2].index, 2);
        assert_eq!(list[2].path, "start.txt");
        b.pop();
        assert!(script_list(&b).is_err());
    }

    #[test]
    fn label_variable_and_list_containers() {
        let mut b = b"YSLB".to_vec();
        b.extend_from_slice(&495u32.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&[0; 0x400]);
        b.push(4);
        b.extend_from_slice(b"MAIN");
        b.extend_from_slice(&murmur2(b"MAIN").to_le_bytes());
        b.extend_from_slice(&9u32.to_le_bytes());
        b.extend_from_slice(&[2, 0, 0, 0]);
        assert_eq!(labels(&b).unwrap(), [Label { name: "MAIN".into(), offset: 9, script: 2 }]);
        let at = b.len() - 12;
        b[at] ^= 1;
        assert!(labels(&b).is_err());

        let mut v = b"YSVR".to_vec();
        v.extend_from_slice(&495u32.to_le_bytes());
        v.extend_from_slice(&2u16.to_le_bytes());
        v.extend_from_slice(&[1, 0, 0, 0, 0xe8, 3, 1, 1, 4, 0, 0, 0]);
        v.extend_from_slice(&7i64.to_le_bytes());
        v.extend_from_slice(&[1, 0, 0, 0, 0xe9, 3, 3, 0]);
        let e = op(b'M', b"\"a\"");
        v.extend_from_slice(&(e.len() as u16).to_le_bytes());
        v.extend_from_slice(&e);
        let vars = variables(&v).unwrap();
        assert_eq!((vars[0].id, vars[0].dims.as_slice(), &vars[0].initial), (1000, &[4][..], &Initial::Int(7)));
        assert_eq!(vars[1].initial, Initial::Expr(e));
        // 0.479 and older records have no byte after the scope.
        let mut old = b"YSVR".to_vec();
        old.extend_from_slice(&292u32.to_le_bytes());
        old.extend_from_slice(&1u16.to_le_bytes());
        old.extend_from_slice(&[1, 0, 0, 0xe8, 3, 2, 0]);
        old.extend_from_slice(&1.5f64.to_le_bytes());
        assert_eq!(variables(&old).unwrap()[0].initial, Initial::Float(1.5));
        old[4..8].copy_from_slice(&495u32.to_le_bytes());
        assert!(variables(&old).is_err());

        let mut l = b"YSTL".to_vec();
        l.extend_from_slice(&495u32.to_le_bytes());
        l.extend_from_slice(&1u32.to_le_bytes());
        l.extend_from_slice(&0u32.to_le_bytes());
        l.extend_from_slice(&12u32.to_le_bytes());
        l.extend_from_slice(b"script\\a.yst");
        l.extend_from_slice(&[0; 8 + 12]);
        assert_eq!(script_list(&l).unwrap()[0].path, "script/a.yst");
    }

    fn container(magic: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = magic.to_vec();
        b.extend_from_slice(&495u32.to_le_bytes());
        b.extend_from_slice(body);
        b
    }

    /// A synthetic encrypted ysbin project runs through the YST runtime:
    /// declarations, compound assignment, LOOP, IF, GO and GOSUB/RETURN.
    #[test]
    fn compiled_project_executes_control_flow_in_the_runtime() {
        use crysirror_runtime::{AdapterRegistry, Project, Runtime};
        let key = [0x4a, 0x02, 0xb4, 0x07];
        let v = |id: u16| op(b'H', &var(b'@', id));
        let b = |n: i8| op(b'B', &[n as u8]);
        let label = |s: &str| op(b'M', format!("\"{s}\"").as_bytes());
        let o = |n: &str| opcode(495, n);
        let mut cond = v(1000);
        cond.extend(b(5));
        cond.extend(op(b'=', &[]));
        let code = vec![
            (o("INT"), vec![(0, 3, 0, v(1000)), (1, 1, 0, op(b'L', &0i64.to_le_bytes()))]),
            (o("LET"), vec![(0, 3, 0, v(1000)), (1, 3, 0, b(2))]),
            (o("LOOP"), vec![(0, 3, 0, b(3)), (0, 0, 0, vec![])]),
            (o("LET"), vec![(0, 3, 1, v(1000)), (1, 3, 0, b(1))]),
            (o("LOOPEND"), vec![]),
            (o("IF"), vec![(0, 3, 0, cond), (0, 0, 0, vec![]), (0, 0, 0, vec![])]),
            (o("GO"), vec![(0, 3, 0, label("GOOD"))]),
            (o("IFEND"), vec![]),
            (o("END"), vec![]),
            (o("GOSUB"), vec![(0, 3, 0, label("SUB"))]),
            (o("END"), vec![]),
            (o("RETURN"), vec![]),
        ];
        let dir = tempfile::tempdir().unwrap();
        let ysbin = dir.path().join("ysbin");
        std::fs::create_dir(&ysbin).unwrap();
        std::fs::write(ysbin.join("yst00000.ybn"), split_ystb(&code, key)).unwrap();
        let mut list = 1u32.to_le_bytes().to_vec();
        list.extend_from_slice(&0u32.to_le_bytes());
        list.extend_from_slice(&15u32.to_le_bytes());
        list.extend_from_slice(b"script\\main.yst");
        list.extend_from_slice(&[0; 20]);
        std::fs::write(ysbin.join("yst_list.ybn"), container(b"YSTL", &list)).unwrap();
        let mut labels_body = 2u32.to_le_bytes().to_vec();
        labels_body.extend_from_slice(&[0; 0x400]);
        for (name, at) in [("GOOD", 9u32), ("SUB", 11)] {
            labels_body.push(name.len() as u8);
            labels_body.extend_from_slice(name.as_bytes());
            labels_body.extend_from_slice(&murmur2(name.as_bytes()).to_le_bytes());
            labels_body.extend_from_slice(&at.to_le_bytes());
            labels_body.extend_from_slice(&[0; 4]);
        }
        std::fs::write(ysbin.join("ysl.ybn"), container(b"YSLB", &labels_body)).unwrap();
        let mut cfg = Vec::new();
        for n in [0u32, 0, 320, 240] {
            cfg.extend_from_slice(&n.to_le_bytes());
        }
        let config = container(b"YSCF", &cfg);
        assert_eq!(project_config(&config).unwrap().canvas, [320, 240]);
        assert_eq!(key_candidate(&split_ystb(&code, key)).unwrap(), Some(key));

        let save = tempfile::tempdir().unwrap();
        let config = crate::YstConfig { scripts: vec![], canvas: [320, 240], sound: false, compiled: Some("ysbin".into()) };
        config.validate().unwrap();
        let p: Project = serde_json::from_value(serde_json::json!({"schema":2,"name":"compiled","content_revision":"1",
            "assets":"game","canvas":[320,240],"clients":[{"name":"game","game":"ybn",
            "adapter":crate::YST_ENGINE_ID,"config":config}]}))
        .unwrap();
        let mut registry = AdapterRegistry::default();
        crate::register(&mut registry).unwrap();
        let mut rt = Runtime::with_asset_root(p, dir.path(), save.path(), registry).unwrap();
        let state = |rt: &Runtime| rt.inspect()["sessions"][0]["native"].clone();
        for _ in 0..240 {
            rt.tick(17, Default::default()).unwrap();
            if state(&rt)["halted"] == true {
                break;
            }
        }
        let s = state(&rt);
        assert_eq!(s["halted"], true, "{s}");
        assert_eq!((s["path"].as_str(), s["line"].as_u64()), (Some("script/main.yst"), Some(11)), "{s}");
    }

    /// Lowers an original `ysbin` directory and prints the command census.
    /// Data is external: `CRYSIRROR_YBN_DIR=/path/ysbin`.
    #[test]
    #[ignore = "set CRYSIRROR_YBN_DIR to an original compiled ysbin directory"]
    fn original_ysbin_lowers_and_reports_command_census() {
        let dir = std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YBN_DIR").unwrap());
        let mut read = |name: &str| -> Result<Option<Vec<u8>>> {
            let p = dir.join(name);
            Ok(p.is_file().then(|| std::fs::read(p)).transpose()?)
        };
        let p = project(&mut read).unwrap();
        let mut census = BTreeMap::<String, usize>::new();
        let mut statements = 0;
        for (_, lines) in &p.scripts {
            for (_, stmt) in lines {
                statements += 1;
                let key = match stmt {
                    Stmt::Text(_) => "<text>".to_owned(),
                    Stmt::Code(c) if c.starts_with('#') => "<label>".to_owned(),
                    Stmt::Code(c) if c.starts_with(['@', '$']) => "<assign>".to_owned(),
                    Stmt::Code(c) => c.split('[').next().unwrap().to_owned(),
                };
                *census.entry(key).or_default() += 1;
            }
        }
        let mut sorted: Vec<_> = census.into_iter().collect();
        sorted.sort_by(|a, b| b.1.cmp(&a.1));
        println!("scripts={} statements={statements} globals={}", p.scripts.len(), p.globals.len());
        println!("{}", sorted.iter().map(|(k, v)| format!("{k}:{v}")).collect::<Vec<_>>().join(" "));
        if let Ok(out) = std::env::var("CRYSIRROR_YBN_LOWERED") {
            let mut text = String::new();
            for g in &p.globals {
                text.push_str(&format!("ysv: {g}\n"));
            }
            for (path, lines) in &p.scripts {
                for (n, stmt) in lines {
                    let (Stmt::Code(s) | Stmt::Text(s)) = stmt;
                    text.push_str(&format!("{path}:{n}: {s}\n"));
                }
            }
            std::fs::write(out, text).unwrap();
        }
    }
}
