// SPDX-License-Identifier: MPL-2.0
//! Compiled files of the 2003 YU-RIS generation (YSTB version 119).
//!
//! The packages hold `ysbin/*.dat`: `yst.dat` (script count, entry and global
//! script numbers, version), `yscfg.dat` (`YSCF0001`), `yscom.dat` (the
//! command table, names in 32-byte fields), `ysh.dat` (global variable table)
//! and `yst%05d.dat` scripts. Script expressions are stored as source text.
use anyhow::{Context, Result, bail, ensure};

pub(super) const VERSION: u32 = 119;
pub(super) const VARIABLES: usize = 0x2000;
pub(super) const SCRIPTS: u32 = 512;

fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(at..at + 4).context("YSTB 119 truncated field")?.try_into()?,
    ))
}
fn field(b: &[u8]) -> Result<String> {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    let (text, _, bad) = encoding_rs::SHIFT_JIS.decode(&b[..end]);
    ensure!(!bad, "YSTB 119 name is not CP932");
    Ok(text.into_owned())
}

/// `ysbin/yst.dat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Project {
    pub count: u32,
    pub entry: u32,
    pub global: u32,
}
pub(super) fn project(b: &[u8]) -> Result<Project> {
    ensure!(b.len() >= 16, "yst.dat is truncated");
    ensure!(u32_at(b, 12)? == VERSION, "yst.dat is not script version 119");
    let p = Project {
        count: u32_at(b, 0)?,
        entry: u32_at(b, 4)?,
        global: u32_at(b, 8)?,
    };
    ensure!(p.count < SCRIPTS, "yst.dat script count");
    Ok(p)
}

/// `ysbin/yscfg.dat`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ProjectConfig {
    pub mode: u32,
    pub canvas: [u32; 2],
    pub screen: u32,
    pub title: String,
}
pub(super) fn project_config(b: &[u8]) -> Result<ProjectConfig> {
    ensure!(b.len() >= 288 && b.starts_with(b"YSCF0001"), "not a YSCF0001 project file");
    let mode = u32_at(b, 16)?;
    ensure!(
        matches!(mode, 0 | 500 | 600 | 601 | 700 | 800 | 801),
        "YSCF0001 mode {mode}"
    );
    let canvas = [u32_at(b, 20)?, u32_at(b, 24)?];
    ensure!(
        canvas.iter().all(|v| (64..=2048).contains(v)),
        "YSCF0001 screen size"
    );
    let screen = u32_at(b, 28)?;
    ensure!(screen < 4, "YSCF0001 screen mode");
    Ok(ProjectConfig {
        mode,
        canvas,
        screen,
        title: field(&b[32..288])?,
    })
}

/// `ysbin/yscom.dat`: command names and attribute names by opcode.
pub(super) fn commands(b: &[u8]) -> Result<Vec<(String, Vec<String>)>> {
    let n = u32_at(b, 0)? as usize;
    ensure!(n <= 256, "yscom.dat command count");
    let mut at = 4;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let name = field(b.get(at..at + 32).context("yscom.dat truncated")?)?;
        let count = u32_at(b, at + 32)? as usize;
        ensure!(count <= 64, "yscom.dat attribute count");
        at += 36;
        let mut attrs = Vec::with_capacity(count);
        for _ in 0..count {
            attrs.push(field(b.get(at..at + 32).context("yscom.dat truncated")?)?);
            at += 32;
        }
        out.push((name, attrs));
    }
    ensure!(at == b.len(), "yscom.dat trailing data");
    Ok(out)
}

/// One `ysh.dat` entry. Kind 0 is a 32-bit integer, 1 a double, 2 a 64-bit
/// integer; the single stored value initializes every element.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Global {
    pub id: u32,
    pub kind: u8,
    pub dims: Vec<u32>,
    pub value: Value,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Value {
    Int(i64),
    Float(f64),
}
pub(super) fn globals(b: &[u8]) -> Result<Vec<Global>> {
    let n = u32_at(b, 0)? as usize;
    ensure!(n <= VARIABLES, "ysh.dat variable count");
    let mut at = 4;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let id = u32_at(b, at)?;
        let (kind, ndims) = (
            *b.get(at + 4).context("ysh.dat truncated")?,
            *b.get(at + 5).context("ysh.dat truncated")? as usize,
        );
        ensure!((id as usize) < VARIABLES && ndims <= 8, "ysh.dat variable {id}");
        at += 6;
        let mut dims = Vec::with_capacity(ndims);
        for _ in 0..ndims {
            let d = u32_at(b, at)?;
            ensure!(d > 0, "ysh.dat zero dimension");
            dims.push(d);
            at += 4;
        }
        let value = match kind {
            0 => {
                at += 4;
                Value::Int(i64::from(u32_at(b, at - 4)? as i32))
            }
            1 => {
                at += 8;
                Value::Float(f64::from_le_bytes(
                    b.get(at - 8..at).context("ysh.dat truncated")?.try_into()?,
                ))
            }
            2 => {
                at += 8;
                Value::Int(i64::from_le_bytes(
                    b.get(at - 8..at).context("ysh.dat truncated")?.try_into()?,
                ))
            }
            k => bail!("ysh.dat variable {id} kind {k}"),
        };
        out.push(Global { id, kind, dims, value });
    }
    ensure!(at == b.len(), "ysh.dat trailing data");
    Ok(out)
}

/// A loaded `yst%05d.dat`: instruction words and the expression text pool.
#[derive(Clone, Debug)]
pub(super) struct Script {
    pub code: Vec<u8>,
    pub data: Vec<u8>,
}
pub(super) fn script(b: &[u8]) -> Result<Script> {
    ensure!(b.len() >= 32 && b.starts_with(b"YSTB"), "not a YSTB script");
    ensure!(u32_at(b, 4)? == VERSION, "YSTB script is not version 119");
    let (code, data, at) = (
        u32_at(b, 8)? as usize,
        u32_at(b, 12)? as usize,
        u32_at(b, 16)? as usize,
    );
    ensure!(
        at == 32 + code && at.checked_add(data) == Some(b.len()) && code % 8 == 0,
        "YSTB 119 section layout"
    );
    Ok(Script {
        code: b[32..at].to_vec(),
        data: b[at..].to_vec(),
    })
}

/// A 16-byte argument: attribute number, value kind (0 integer, 1 or 2
/// float expression), assignment operator (0 `=`, 1 `+=`, 2 `-=`, 3 `*=`,
/// 4 `/=`), then size and offset. Jump arguments reuse the last two words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Arg {
    pub attr: u32,
    pub kind: u8,
    pub op: u8,
    pub size: u32,
    pub offset: u32,
}
impl Arg {
    /// Jump target fields of GO/GOSUB: script number, byte offset, IF depth.
    pub fn target(&self, raw: &[u8; 16]) -> (u32, u32, u32) {
        let w = |i: usize| u32::from_le_bytes(raw[i..i + 4].try_into().unwrap());
        (w(4), w(8), w(12))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Instr {
    pub op: u8,
    pub args: Vec<(Arg, [u8; 16])>,
    pub next: u32,
}
impl Script {
    pub fn instr(&self, pc: u32) -> Result<Instr> {
        let pc = pc as usize;
        ensure!(pc + 8 <= self.code.len(), "YSTB 119 program counter {pc:#x} out of range");
        let op = self.code[pc];
        let argc = u32_at(&self.code, pc + 4)? as usize;
        ensure!(argc <= 64, "YSTB 119 argument count {argc}");
        let end = pc + 8 + 16 * argc;
        ensure!(end <= self.code.len(), "YSTB 119 arguments out of range");
        let args = (0..argc)
            .map(|i| {
                let raw: [u8; 16] = self.code[pc + 8 + 16 * i..pc + 24 + 16 * i].try_into()?;
                Ok((
                    Arg {
                        attr: u32_at(&raw, 0)?,
                        kind: raw[4],
                        op: raw[5],
                        size: u32_at(&raw, 8)?,
                        offset: u32_at(&raw, 12)?,
                    },
                    raw,
                ))
            })
            .collect::<Result<_>>()?;
        Ok(Instr { op, args, next: end as u32 })
    }
    /// Expression or literal text of an argument, without its terminator.
    pub fn text(&self, a: &Arg) -> Result<&[u8]> {
        let (at, n) = (a.offset as usize, a.size as usize);
        ensure!(n <= 1024, "YSTB 119 argument text too long");
        self.data
            .get(at..at + n)
            .context("YSTB 119 argument text out of range")
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub fn name(s: &str, n: usize) -> Vec<u8> {
        let mut v = s.as_bytes().to_vec();
        v.resize(n, 0);
        v
    }
    /// Assemble a script from (op, [(attr, kind, op, text)]) instructions.
    pub fn assemble(instrs: &[(u8, Vec<(u32, u8, u8, Vec<u8>)>)]) -> Vec<u8> {
        let (mut code, mut data) = (Vec::new(), Vec::<u8>::new());
        for (op, args) in instrs {
            code.extend([*op, 0, 0, 0]);
            code.extend((args.len() as u32).to_le_bytes());
            for (attr, kind, aop, text) in args {
                code.extend(attr.to_le_bytes());
                code.extend([*kind, *aop, 0, 0]);
                code.extend((text.len() as u32).to_le_bytes());
                code.extend((data.len() as u32).to_le_bytes());
                data.extend(text);
            }
        }
        let mut b = b"YSTB".to_vec();
        for v in [VERSION, code.len() as u32, data.len() as u32, 32 + code.len() as u32] {
            b.extend(v.to_le_bytes());
        }
        b.resize(32, 0);
        b.extend(code);
        b.extend(data);
        b
    }

    #[test]
    fn project_files_parse_with_their_fixed_layouts() {
        let mut yst = Vec::new();
        for v in [313, 21, 19, VERSION] {
            yst.extend(u32::to_le_bytes(v));
        }
        assert_eq!(
            project(&yst).unwrap(),
            Project { count: 313, entry: 21, global: 19 }
        );
        let mut cfg = b"YSCF0001".to_vec();
        for v in [0u32, 1, 0, 640, 480, 2] {
            cfg.extend(v.to_le_bytes());
        }
        cfg.extend(name("Kitchen", 256));
        let c = project_config(&cfg).unwrap();
        assert_eq!((c.canvas, c.screen, c.title.as_str()), ([640, 480], 2, "Kitchen"));

        let mut com = 2u32.to_le_bytes().to_vec();
        com.extend(name("BGM", 32));
        com.extend(2u32.to_le_bytes());
        com.extend(name("FILE", 32));
        com.extend(name("PLAY", 32));
        com.extend(name("CHAR", 32));
        com.extend(0u32.to_le_bytes());
        let c = commands(&com).unwrap();
        assert_eq!(c[0].1, ["FILE", "PLAY"]);
        assert!(c[1].1.is_empty());

        let mut ysh = 3u32.to_le_bytes().to_vec();
        ysh.extend(0u32.to_le_bytes());
        ysh.extend([0, 2]);
        ysh.extend(2u32.to_le_bytes());
        ysh.extend(8u32.to_le_bytes());
        ysh.extend(0u32.to_le_bytes());
        ysh.extend(2u32.to_le_bytes());
        ysh.extend([1, 0]);
        ysh.extend(1.5f64.to_le_bytes());
        ysh.extend(1000u32.to_le_bytes());
        ysh.extend([0, 0]);
        ysh.extend((-7i32).to_le_bytes());
        let g = globals(&ysh).unwrap();
        assert_eq!(g[0].dims, [2, 8]);
        assert_eq!(g[1].value, Value::Float(1.5));
        assert_eq!(g[2].value, Value::Int(-7));
    }

    #[test]
    fn instructions_decode_args_and_jump_words() {
        let mut b = assemble(&[(25, vec![(1, 0, 1, b"@01192".to_vec()), (0, 0, 0, b"1".to_vec())])]);
        // A GO with a (script 4, offset 0x388, depth 0) target argument.
        let s = script(&b).unwrap();
        let i = s.instr(0).unwrap();
        assert_eq!(i.op, 25);
        assert_eq!(i.next, 8 + 32);
        assert_eq!((i.args[0].0.attr, i.args[0].0.op), (1, 1));
        assert_eq!(s.text(&i.args[0].0).unwrap(), b"@01192");
        b[8] = 0xff;
        assert!(script(&b).is_err());
        let mut raw = [0u8; 16];
        raw[4..8].copy_from_slice(&4u32.to_le_bytes());
        raw[8..12].copy_from_slice(&0x388u32.to_le_bytes());
        assert_eq!(i.args[0].0.target(&raw), (4, 0x388, 0));
    }
}
