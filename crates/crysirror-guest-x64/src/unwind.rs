// SPDX-License-Identifier: MPL-2.0
//! Windows x64 structured exception dispatch and stack unwinding.
use crate::machine::*;
use icicle_vm::cpu::ValueSource;

#[derive(Clone)]
pub struct Context {
    pub gpr: [u64; 16],
    pub xmm: [u128; 16],
    pub rip: u64,
}
pub struct Frame {
    pub control: u64,
    pub establisher: u64,
    pub handler: Option<(u64, u64)>,
    pub entry: u64,
}

impl Context {
    pub fn capture(m: &mut Machine) -> Self {
        Context {
            gpr: std::array::from_fn(|i| m.reg(i)),
            xmm: std::array::from_fn(|i| {
                let v = m.xmm[i];
                m.vm.cpu.read_var::<u128>(v)
            }),
            rip: m.vm.cpu.read_pc(),
        }
    }
    /// The state right after the current import returns.
    pub fn caller(m: &mut Machine) -> Res<Self> {
        let mut c = Self::capture(m);
        c.rip = m.r64(c.gpr[4])?;
        c.gpr[4] += 8;
        Ok(c)
    }
    pub fn load(m: &mut Machine, at: u64) -> Res<Self> {
        let b = m.read(at, 0x4d0)?;
        let q = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        Ok(Context {
            gpr: std::array::from_fn(|i| q(0x78 + 8 * i)),
            rip: q(0xf8),
            xmm: std::array::from_fn(|i| {
                u128::from_le_bytes(b[0x1a0 + 16 * i..][..16].try_into().unwrap())
            }),
        })
    }
    pub fn store(&self, m: &mut Machine, at: u64) -> Res<()> {
        let mut b = vec![0u8; 0x4d0];
        b[0x30..0x34].copy_from_slice(&0x10_000fu32.to_le_bytes());
        b[0x34..0x38].copy_from_slice(&0x1f80u32.to_le_bytes());
        for i in 0..16 {
            b[0x78 + 8 * i..][..8].copy_from_slice(&self.gpr[i].to_le_bytes());
            b[0x1a0 + 16 * i..][..16].copy_from_slice(&self.xmm[i].to_le_bytes());
        }
        b[0xf8..0x100].copy_from_slice(&self.rip.to_le_bytes());
        m.write(at, &b)
    }
    pub fn resume(&self, m: &mut Machine) {
        for i in 0..16 {
            m.set(i, self.gpr[i]);
            let v = m.xmm[i];
            m.vm.cpu.write_var::<u128>(v, self.xmm[i]);
        }
        m.vm.cpu.write_pc(self.rip);
    }
}
/// The RUNTIME_FUNCTION covering an address.
pub fn lookup(m: &mut Machine, pc: u64) -> Res<Option<u64>> {
    let (base, size) = m.image;
    if pc < base || pc >= base + size {
        return Ok(None);
    }
    let rva = (pc - base) as u32;
    let (at, len) = m.pdata;
    let (mut lo, mut hi) = (0, len / 12);
    while lo < hi {
        let mid = (lo + hi) / 2;
        let e = at + 12 * mid;
        if rva < m.r32(e)? {
            hi = mid
        } else if rva >= m.r32(e + 4)? {
            lo = mid + 1
        } else {
            return Ok(Some(e));
        }
    }
    Ok(None)
}
/// Unwinds one frame, reporting its handler for the wanted phase.
pub fn step(m: &mut Machine, c: &mut Context, unwinding: bool) -> Res<Frame> {
    if c.rip == CONSOLIDATED
        && let Some(&(_, saved)) = m
            .consolidated
            .iter()
            .rev()
            .find(|(sp, _)| *sp + 8 == c.gpr[4])
    {
        let control = c.rip;
        let establisher = c.gpr[4];
        *c = Context::load(m, saved)?;
        return Ok(Frame {
            control,
            establisher,
            handler: None,
            entry: 0,
        });
    }
    let base = m.image.0;
    let control = c.rip;
    let Some(entry) = lookup(m, control)? else {
        let establisher = c.gpr[4];
        c.rip = m.r64(c.gpr[4])?;
        c.gpr[4] += 8;
        return Ok(Frame {
            control,
            establisher,
            handler: None,
            entry: 0,
        });
    };
    let mut entry_now = entry;
    let mut handler = None;
    let mut establisher = c.gpr[4];
    let mut first = true;
    loop {
        let begin = base + m.r32(entry_now)? as u64;
        let info = base + (m.r32(entry_now + 8)? & !1) as u64;
        let h = m.read(info, 4)?;
        let (flags, prolog, count, freg) =
            (h[0] >> 3, h[1] as u64, h[2] as usize, (h[3] & 15) as usize);
        let foff = (h[3] >> 4) as u64 * 16;
        let offset = if first { control - begin } else { u64::MAX };
        let codes = m.read(info + 4, count * 2)?;
        let slot = |i: usize| u16::from_le_bytes([codes[2 * i], codes[2 * i + 1]]) as u64;
        if first {
            establisher = c.gpr[4];
            if freg != 0 {
                let set = (0..count)
                    .find(|&i| codes[2 * i + 1] & 15 == 3)
                    .is_none_or(|i| offset >= codes[2 * i] as u64);
                if set {
                    establisher = c.gpr[freg] - foff;
                }
            }
        }
        let mut i = 0;
        let mut machine = false;
        while i < count {
            let at = codes[2 * i] as u64;
            let (op, arg) = (codes[2 * i + 1] & 15, (codes[2 * i + 1] >> 4) as usize);
            let run = offset >= at;
            let n = match op {
                0 | 2 | 3 | 10 => 1,
                1 => {
                    if arg == 0 {
                        2
                    } else {
                        3
                    }
                }
                4 | 8 => 2,
                5 | 9 => 3,
                6 => 2,
                _ => return bad(format!("unwind code {op}")),
            };
            if run {
                match op {
                    0 => {
                        let sp = c.gpr[4];
                        c.gpr[arg] = m.r64(sp)?;
                        if arg != 4 {
                            c.gpr[4] = sp + 8;
                        }
                    }
                    1 => {
                        c.gpr[4] += if arg == 0 {
                            slot(i + 1) * 8
                        } else {
                            slot(i + 1) | slot(i + 2) << 16
                        }
                    }
                    2 => c.gpr[4] += arg as u64 * 8 + 8,
                    3 => c.gpr[4] = c.gpr[freg] - foff,
                    4 => c.gpr[arg] = m.r64(establisher + slot(i + 1) * 8)?,
                    5 => c.gpr[arg] = m.r64(establisher + (slot(i + 1) | slot(i + 2) << 16))?,
                    8 => {
                        c.xmm[arg] = u128::from_le_bytes(
                            m.read(establisher + slot(i + 1) * 16, 16)?
                                .try_into()
                                .unwrap(),
                        )
                    }
                    9 => {
                        c.xmm[arg] = u128::from_le_bytes(
                            m.read(establisher + (slot(i + 1) | slot(i + 2) << 16), 16)?
                                .try_into()
                                .unwrap(),
                        )
                    }
                    10 => {
                        machine = true;
                        let sp = c.gpr[4] + 8 * arg as u64;
                        c.rip = m.r64(sp)?;
                        c.gpr[4] = m.r64(sp + 24)?;
                    }
                    _ => {}
                }
            }
            i += n;
        }
        let tail = info + 4 + 2 * ((count as u64 + 1) & !1);
        if flags & 4 != 0 {
            entry_now = tail;
            first = false;
            continue;
        }
        if flags & if unwinding { 2 } else { 1 } != 0 && offset >= prolog {
            handler = Some((base + m.r32(tail)? as u64, tail + 4));
        }
        if !machine {
            c.rip = m.r64(c.gpr[4])?;
            c.gpr[4] += 8;
        }
        return Ok(Frame {
            control,
            establisher,
            handler,
            entry,
        });
    }
}
fn invoke(
    m: &mut Machine,
    f: &Frame,
    rec: u64,
    ctx: u64,
    after: &Context,
    target: u64,
) -> Res<u64> {
    let (h, data) = f.handler.unwrap();
    let block = m.alloc(0x60 + 0x4d0 + 16)?;
    let inner = (block + 0x6f) & !15;
    after.store(m, inner)?;
    for (o, v) in [
        (0, f.control),
        (8, m.image.0),
        (16, f.entry),
        (24, f.establisher),
        (32, target),
        (40, inner),
        (48, h),
        (56, data),
        (64, 0),
        (72, 0),
    ] {
        m.w64(block + o, v)?;
    }
    // The handler's own stack continues at the state it is handling.
    let sp = (m.reg(4) - 0x100 - 32) & !15;
    m.consolidated.push((sp - 8, ctx));
    let r = m.call_to(h, &[rec, f.establisher, ctx, block], CONSOLIDATED);
    m.consolidated.retain(|x| x.0 != sp - 8);
    m.dealloc(block);
    Ok(r? & 0xffff_ffff)
}
pub fn raise(m: &mut Machine, code: u32, flags: u32, info: &[u64]) -> Res<Out> {
    let start = Context::caller(m)?;
    let rec = m.alloc(0x98)?;
    let ctx = m.alloc(0x4e0)?;
    m.w32(rec, code)?;
    m.w32(rec + 4, flags & 1)?;
    m.w64(rec + 16, start.rip)?;
    m.w32(rec + 24, info.len() as u32)?;
    for (i, v) in info.iter().enumerate() {
        m.w64(rec + 32 + 8 * i as u64, *v)?;
    }
    start.store(m, ctx)?;
    let mut c = start;
    loop {
        if c.rip == RETURN || c.rip == 0 {
            return bad(format!(
                "unhandled guest exception {code:#x}\n{}",
                m.backtrace()
            ));
        }
        let f = step(m, &mut c, false)?;
        if f.handler.is_some() && invoke(m, &f, rec, ctx, &c, 0)? == 0 {
            let c = Context::load(m, ctx)?;
            c.resume(m);
            return Ok(Out::Jumped);
        }
    }
}
pub fn unwind(m: &mut Machine, target: u64, ip: u64, rec: u64, value: u64) -> Res<Out> {
    let mut c = Context::caller(m)?;
    let rec = if rec == 0 {
        let r = m.alloc(0x98)?;
        m.w32(r, 0xc000_0027)?;
        r
    } else {
        rec
    };
    let flags = m.r32(rec + 4)? | 2 | if target == 0 { 4 } else { 0 };
    let ctx = m.alloc(0x4e0)?;
    loop {
        if c.rip == RETURN || c.rip == 0 {
            return bad("unwind passed its target");
        }
        let before = c.clone();
        let f = step(m, &mut c, true)?;
        let hit = f.establisher == target;
        if f.handler.is_some() {
            m.w32(rec + 4, flags | if hit { 0x20 } else { 0 })?;
            before.store(m, ctx)?;
            invoke(m, &f, rec, ctx, &c, ip)?;
        }
        if !hit {
            continue;
        }
        let mut t = before;
        t.rip = ip;
        t.gpr[0] = value;
        if m.r32(rec)? == 0x8000_0029 {
            // The callback runs the catch block; the frames below stay
            // reachable through the saved target state.
            let saved = m.alloc(0x4e0)?;
            t.store(m, saved)?;
            let callback = m.r64(rec + 32)?;
            let sp = (m.reg(4) - 0x100 - 32) & !15;
            m.consolidated.push((sp - 8, saved));
            let r = m.call_to(callback, &[rec], CONSOLIDATED);
            m.consolidated.retain(|x| x.0 != sp - 8);
            t.rip = r?;
        }
        t.resume(m);
        return Ok(Out::Jumped);
    }
}
