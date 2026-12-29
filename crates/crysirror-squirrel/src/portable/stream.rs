// SPDX-License-Identifier: MPL-2.0
//! SQClosure::Save / SQFunctionProto::Save, vendor/squirrel/sqobject.cpp.
//! Fixed-size reads only. Counts never become unchecked allocation sizes.
use super::*;
const LIMIT: usize = 8 << 20;
struct Out(Vec<u8>, bool, bool);
// KiriKiri's pinned Win32 build stores SQInteger as i32, SQChar as
// UTF-16 and the variadic flag as a single byte. Register offsets and
// child boundaries must be unchanged after lowering.
fn export_op(Op(op, a, b, c, d): Op) -> Result<Op> {
    Ok(match op {
        11 | 13 if a == 255 => Op(op, d, b, c, d),
        0..=16 | 36..=47 | 49..=52 => Op(op, a, b, c, d),
        17..=21 => Op(17, a, b, c, i32::from(b"+-*/%"[(op - 17) as usize])),
        22..=28 | 30 => Op(op - 4, a, b, c, d),
        32 => Op(27, a, b, c, d),
        33 if d == 2 => Op(59, a, b, c, 0),
        33 if d < 2 => Op(30 + d as u8, a, b, 0, 0),
        34 if c == 0 => Op(32, a, b, 0, 0),
        35 => Op(34, a, b, c, d),
        48 => Op(48, a, b, 0, 0),
        53..=57 => Op(op + 1, a, b, c, d),
        58 => Op(60, a, b, c, d),
        59 => Op(33, a, 0, 0, 0),
        60 => Op(24, 0, 0, 0, 0),
        _ => bail!("Squirrel 2.2.4 cannot encode operation {op}"),
    })
}
fn legacy_args(slot: i32, first: i32) -> [Op; 9] {
    // 2.x varargs live outside the register file. Build the array used by
    // 3.x expressions before entering the body (all jumps stay relative).
    let (i, n, t) = (first, first + 1, first + 2);
    [
        Op(31, slot, 0, 0, 0),
        Op(2, i, 0, 0, 0),
        Op(28, n, 0, 0, 0),
        Op(40, t, n, i, 3),
        Op(26, t, 4, 0, 0),
        Op(29, t, i, 0, 0),
        Op(32, slot, t, 0, 0),
        Op(37, i, i, 0, 1),
        Op(24, 0, -6, 0, 0),
    ]
}
impl Out {
    fn word(&mut self, n: u32) {
        self.0.extend(if self.1 {
            n.to_be_bytes()
        } else {
            n.to_le_bytes()
        })
    }
    fn int(&mut self, n: i64) {
        if self.2 {
            return self.word(n as u32);
        }
        self.0.extend(if self.1 {
            n.to_be_bytes()
        } else {
            n.to_le_bytes()
        })
    }
    fn part(&mut self) {
        self.word(u32::from_be_bytes(*b"PART"))
    }
    fn text(&mut self, s: &str) {
        self.word(0x08000010);
        if self.2 {
            self.int(s.encode_utf16().count() as i64);
            self.0.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
            return;
        }
        self.int(s.len() as i64);
        self.0.extend(s.as_bytes())
    }
    fn value(&mut self, v: &V) -> Result<()> {
        match v {
            I(n) => {
                ensure!(
                    !self.2 || i32::try_from(*n).is_ok(),
                    "integer outside Squirrel 2.2 range"
                );
                self.word(0x05000002);
                self.int(*n)
            }
            B(b) => {
                self.word(0x01000008);
                self.int(*b as i64)
            }
            Null => self.word(0x01000001),
            F(n) => {
                self.word(0x05000004);
                self.word((*n as f32).to_bits())
            }
            S(s) => self.text(s),
            _ => bail!("non-literal value"),
        }
        Ok(())
    }
    fn code(&mut self, p: &Code) -> Result<()> {
        self.part();
        self.text("script");
        self.text(&p.name);
        self.part();
        let prelude = self.2 && p.variadic;
        let params = p.params.len() - usize::from(prelude);
        let slots = p.slots + if prelude { 3 } else { 0 };
        ensure!(slots <= 255, "legacy register limit");
        for n in [
            p.pool.len(),
            params,
            p.outer.len(),
            0,
            1,
            p.defaults.len(),
            p.ops.len() + 9 * usize::from(prelude),
            p.children.len(),
        ] {
            self.int(n as i64)
        }
        self.part();
        for v in &p.pool {
            self.value(v)?
        }
        self.part();
        for s in &p.params[..params] {
            self.text(s)
        }
        self.part();
        for (outer, i, s) in &p.outer {
            self.int(if self.2 && *outer { 2 } else { *outer as i64 });
            self.value(&I((*i).into()))?;
            self.text(s)
        }
        self.part();
        self.part();
        self.int(1);
        self.int(0);
        self.part();
        for i in &p.defaults {
            self.int((*i).into())
        }
        self.part();
        if prelude {
            for Op(op, a, b, c, d) in legacy_args(params as i32, p.slots) {
                self.word(b as u32);
                self.0.extend([op, a as u8, c as u8, d as u8]);
            }
        }
        for &insn in &p.ops {
            let Op(op, a, b, c, d) = if self.2 { export_op(insn)? } else { insn };
            for n in [a, c, d] {
                ensure!((-128..=255).contains(&n), "operand range")
            }
            self.word(b as u32);
            self.0.extend([op, a as u8, c as u8, d as u8])
        }
        self.part();
        for child in &p.children {
            self.code(child)?
        }
        self.int(slots.into());
        self.0.push(p.generator.into());
        if self.2 {
            self.0.push(p.variadic.into())
        } else {
            self.int(p.variadic.into());
        }
        ensure!(self.0.len() <= LIMIT, "Squirrel closure limit");
        Ok(())
    }
}
pub(super) fn write(code: &Code, big: bool) -> Result<Vec<u8>> {
    let mut w = Out(vec![0xfa, 0xfa], big, false);
    w.word(u32::from_be_bytes(*b"SQIR"));
    w.word(1);
    w.word(8);
    w.word(4);
    w.code(code)?;
    w.word(u32::from_be_bytes(*b"TAIL"));
    Ok(w.0)
}
pub(super) fn write_legacy(code: &Code, big: bool) -> Result<Vec<u8>> {
    let mut w = Out(vec![0xfa, 0xfa], big, true);
    w.word(u32::from_be_bytes(*b"SQIR"));
    w.word(2);
    w.1 = false;
    w.code(code)?;
    w.1 = big;
    w.word(u32::from_be_bytes(*b"TAIL"));
    Ok(w.0)
}
struct Input<'a> {
    data: &'a [u8],
    big: bool,
    integer: usize,
    float: usize,
    chars: usize,
    legacy: bool,
}
impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (a, b) = self
            .data
            .split_at_checked(n)
            .context("truncated Squirrel stream")?;
        self.data = b;
        Ok(a)
    }
    fn num(&mut self, width: usize) -> Result<u64> {
        let mut v = 0;
        for (i, b) in self.take(width)?.iter().enumerate() {
            v |= u64::from(*b) << (8 * if self.big { width - i - 1 } else { i });
        }
        Ok(v)
    }
    fn int(&mut self) -> Result<i64> {
        let n = self.num(self.integer)?;
        Ok(if self.integer == 4 {
            n as i32 as i64
        } else {
            n as i64
        })
    }
    fn count(&mut self) -> Result<usize> {
        let n = usize::try_from(self.int()?)?;
        ensure!(n <= LIMIT, "Squirrel size limit");
        Ok(n)
    }
    fn part(&mut self) -> Result<()> {
        ensure!(
            self.num(4)? == u32::from_be_bytes(*b"PART") as u64,
            "missing Squirrel part"
        );
        Ok(())
    }
    fn value(&mut self) -> Result<V> {
        Ok(match self.num(4)? & 0xffffff {
            1 => Null,
            2 => I(self.int()?),
            8 => B(self.int()? != 0),
            4 => {
                if self.float == 4 {
                    F(f32::from_bits(self.num(4)? as u32).into())
                } else {
                    F(f64::from_bits(self.num(8)?))
                }
            }
            16 => {
                let n = self.count()?;
                match self.chars {
                    1 => string(std::str::from_utf8(self.take(n)?)?),
                    2 => string(&String::from_utf16(
                        &(0..n)
                            .map(|_| Ok(self.num(2)? as u16))
                            .collect::<Result<Vec<_>>>()?,
                    )?),
                    _ => string(
                        &(0..n)
                            .map(|_| {
                                char::from_u32(self.num(4)? as u32).context("invalid codepoint")
                            })
                            .collect::<Result<String>>()?,
                    ),
                }
            }
            _ => bail!("non-literal Squirrel object"),
        })
    }
    fn name(&mut self) -> Result<String> {
        match self.value()? {
            S(s) => Ok(s.to_string()),
            Null => Ok(String::new()),
            _ => bail!("invalid name"),
        }
    }
    fn code(&mut self, depth: usize) -> Result<Rc<Code>> {
        ensure!(depth < 64, "prototype depth");
        self.part()?;
        self.name()?;
        let mut p = Code {
            name: self.name()?,
            legacy: self.legacy,
            ..Default::default()
        };
        self.part()?;
        let mut sizes = [0; 8];
        for n in &mut sizes {
            *n = self.count()?
        }
        let [pool, params, outer, locals, lines, defaults, ops, children] = sizes;
        ensure!(
            params > 0
                && params <= 255
                && defaults < params
                && outer <= 255
                && ops > 0
                && ops <= 500000
                && pool <= 262144
                && children <= 16384,
            "invalid Squirrel prototype"
        );
        self.part()?;
        for _ in 0..pool {
            p.pool.push(self.value()?)
        }
        self.part()?;
        for _ in 0..params {
            p.params.push(self.name()?)
        }
        self.part()?;
        for _ in 0..outer {
            let ty = self.count()?;
            let src = self.value()?;
            let name = self.name()?;
            match (self.legacy, ty, src) {
                (true, 1, S(sym)) => p.outer.push((false, -1, sym.to_string())),
                (_, 0, I(i)) | (false, 1, I(i)) | (true, 2, I(i)) if (0..255).contains(&i) => {
                    p.outer.push((ty != 0, i as i32, name))
                }
                _ => bail!("invalid capture"),
            }
        }
        self.part()?;
        for _ in 0..locals {
            self.name()?;
            self.take(3 * self.integer)?;
        }
        self.part()?;
        self.take(lines * 2 * self.integer)?;
        self.part()?;
        for _ in 0..defaults {
            p.defaults.push(self.count()?.try_into()?)
        }
        self.part()?;
        for _ in 0..ops {
            let b = self.num(4)? as i32;
            let x = self.take(4)?;
            ensure!(x[0] <= 0x3c, "unknown Squirrel opcode");
            let op = Op(x[0], x[1].into(), b, x[2].into(), x[3].into());
            p.ops.push(if self.legacy { legacy_op(op)? } else { op });
        }
        self.part()?;
        for _ in 0..children {
            p.children.push(self.code(depth + 1)?)
        }
        let slots = self.count()?;
        ensure!((params..=255).contains(&slots), "invalid stack size");
        p.slots = slots as i32;
        p.generator = self.num(1)? != 0;
        p.variadic = if self.legacy {
            self.num(1)? != 0
        } else {
            self.int()? != 0
        };
        ensure!(
            !p.variadic || ((self.legacy || params >= 2) && defaults == 0),
            "invalid vargv"
        );
        Ok(Rc::new(p))
    }
}
// Normalize 2.2.4 operands without inserting instructions. Jump offsets
// and exception targets therefore survive the conversion unchanged.
fn legacy_op(Op(op, a, b, c, d): Op) -> Result<Op> {
    let arithmetic = || -> Result<u8> {
        Ok(match d as u8 {
            b'+' => 17,
            b'-' => 18,
            b'*' => 19,
            b'/' => 20,
            b'%' => 21,
            _ => bail!("invalid arithmetic"),
        })
    };
    let mut out = Op(op, a, b, c, d);
    out.0 = match op {
        0..=16 | 36..=47 | 49..=52 => op,
        17 => arithmetic()?,
        18..=24 | 26 => op + 4,
        25 => 61,
        27 => 32,
        28 => 62,
        29 => 63,
        30 | 31 => return Ok(Op(33, a, b, 0, i32::from(op - 30))),
        32 => return Ok(Op(34, a, b, (d != 0) as i32, 0)),
        33 => 64,
        34 => 35,
        35 => return Ok(Op(65, a, b, c, arithmetic()?.into())),
        48 => return Ok(Op(48, a, b, 255, 0)),
        53 => 66,
        54..=58 => op - 1,
        59 => return Ok(Op(33, a, b, c, 2)),
        60 => 58,
        _ => bail!("invalid opcode"),
    };
    Ok(out)
}
pub(super) fn read(data: &[u8]) -> Result<Rc<Code>> {
    ensure!(
        data.len() <= LIMIT && data.starts_with(&[250, 250]),
        "invalid Squirrel header"
    );
    let mut r = Input {
        data: &data[2..],
        big: false,
        integer: 0,
        float: 0,
        chars: 0,
        legacy: false,
    };
    r.big = match r.take(4)? {
        b"SQIR" => true,
        b"RIQS" => false,
        _ => bail!("Squirrel stream magic"),
    };
    r.chars = r.num(4)? as usize;
    // krkr2 dec49af9 squirrel/sqobject.cpp:347 swaps the header and tail
    // but omits reverseByte when calling the prototype writer. On Win32
    // that leaves the whole prototype little endian even for export mode 2.
    let envelope = r.big;
    if r.data.starts_with(b"TRAP") || r.data.starts_with(b"PART") {
        r.legacy = true;
        r.big = r.data.starts_with(b"PART");
        r.integer = 4;
        r.float = 4;
    } else {
        r.integer = r.num(4)? as usize;
        r.float = r.num(4)? as usize;
    }
    ensure!(
        matches!(r.chars, 1 | 2 | 4) && matches!(r.integer, 4 | 8) && matches!(r.float, 4 | 8),
        "unsupported Squirrel ABI"
    );
    let p = r.code(0)?;
    r.big = envelope;
    ensure!(
        p.outer.is_empty()
            && p.defaults.is_empty()
            && r.num(4)? == u32::from_be_bytes(*b"TAIL") as u64
            && r.data.is_empty(),
        "invalid closure trailer"
    );
    Ok(p)
}
