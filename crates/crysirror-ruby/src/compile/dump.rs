// SPDX-License-Identifier: MPL-2.0
//! RITE 0400 writer, the inverse of [`crate::rite::parse`] (mruby `src/dump.c`): one IREP
//! section holding the record tree, then LVAR (local names) and DBG (flat line maps).

use alloc::{string::String, vec::Vec};

use crate::rite::{CatchType, Pool};

/// One compiled instruction sequence and the constants it names.
#[derive(Default)]
pub struct IrepOut {
    pub nlocals: u16,
    pub nregs: u16,
    pub iseq: Vec<u8>,
    pub catch: Vec<(CatchType, u32, u32, u32)>,
    pub pool: Vec<Pool>,
    pub syms: Vec<Vec<u8>>,
    pub reps: Vec<IrepOut>,
    /// Names of registers 1..nlocals; empty for an unnamed slot.
    pub lv: Vec<Vec<u8>>,
    /// `(start_pc, line)` whenever the line changes.
    pub lines: Vec<(u32, u16)>,
}

fn u16be(out: &mut Vec<u8>, v: u16) { out.extend_from_slice(&v.to_be_bytes()); }
fn u32be(out: &mut Vec<u8>, v: u32) { out.extend_from_slice(&v.to_be_bytes()); }

fn record(out: &mut Vec<u8>, irep: &IrepOut) -> Result<(), String> {
    let start = out.len();
    u32be(out, 0);
    u16be(out, irep.nlocals);
    u16be(out, irep.nregs);
    u16be(out, u16::try_from(irep.reps.len()).map_err(|_| "too many nested scopes")?);
    u16be(out, u16::try_from(irep.catch.len()).map_err(|_| "too many handlers")?);
    u32be(out, irep.iseq.len() as u32);
    out.extend_from_slice(&irep.iseq);
    for &(kind, begin, end, target) in &irep.catch {
        out.push(kind as u8);
        u32be(out, begin);
        u32be(out, end);
        u32be(out, target);
    }
    u16be(out, u16::try_from(irep.pool.len()).map_err(|_| "too many literals")?);
    for p in &irep.pool {
        match p {
            Pool::Str(s) => {
                out.push(0);
                u16be(out, u16::try_from(s.len()).map_err(|_| "string literal too long")?);
                out.extend_from_slice(s);
                out.push(0);
            }
            Pool::Int(i) => {
                if let Ok(v) = i32::try_from(*i) {
                    out.push(1);
                    u32be(out, v as u32);
                } else {
                    out.push(3);
                    u32be(out, (*i as u64 >> 32) as u32);
                    u32be(out, *i as u64 as u32);
                }
            }
            Pool::Float(f) => {
                out.push(5);
                out.extend_from_slice(&f.to_le_bytes());
            }
            Pool::BigInt { base, digits } => {
                out.push(7);
                out.push(u8::try_from(digits.len()).map_err(|_| "integer too big")?);
                out.push(*base as u8);
                out.extend_from_slice(digits);
            }
        }
    }
    u16be(out, u16::try_from(irep.syms.len()).map_err(|_| "too many symbols")?);
    for s in &irep.syms {
        let n = u16::try_from(s.len()).ok().filter(|n| *n != 0xffff).ok_or("symbol name too long")?;
        u16be(out, n);
        out.extend_from_slice(s);
        out.push(0);
    }
    let size = (out.len() - start) as u32;
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
    for r in &irep.reps {
        record(out, r)?;
    }
    Ok(())
}

fn section(out: &mut Vec<u8>, ident: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(ident);
    u32be(out, (body.len() + 8) as u32);
    out.extend_from_slice(body);
}

fn lv_names<'a>(irep: &'a IrepOut, names: &mut Vec<&'a [u8]>) {
    for n in &irep.lv {
        if !n.is_empty() && !names.iter().any(|m| *m == n.as_slice()) {
            names.push(n);
        }
    }
    for r in &irep.reps {
        lv_names(r, names);
    }
}

fn lv_record(out: &mut Vec<u8>, irep: &IrepOut, names: &[&[u8]]) {
    for i in 1..irep.nlocals as usize {
        match irep.lv.get(i - 1).filter(|n| !n.is_empty()) {
            Some(n) => u16be(out, names.iter().position(|m| *m == n.as_slice()).unwrap_or(0) as u16),
            None => u16be(out, 0xffff),
        }
    }
    for r in &irep.reps {
        lv_record(out, r, names);
    }
}

fn dbg_record(out: &mut Vec<u8>, irep: &IrepOut) {
    let start = out.len();
    u32be(out, 0);
    u16be(out, 1);
    u32be(out, 0);
    u16be(out, 0);
    u32be(out, irep.lines.len() as u32);
    out.push(1);
    for &(pc, line) in &irep.lines {
        u32be(out, pc);
        u16be(out, line);
    }
    let size = (out.len() - start) as u32;
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
    for r in &irep.reps {
        dbg_record(out, r);
    }
}

/// The binary the VM loads with [`Vm::load`](crate::Vm::load).
pub fn dump(root: &IrepOut, filename: &[u8], debug: bool) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    out.extend_from_slice(b"RITE0400");
    u32be(&mut out, 0);
    out.extend_from_slice(b"MATZ0000");
    let mut body = b"0300".to_vec();
    record(&mut body, root)?;
    section(&mut out, b"IREP", &body);
    let mut names = Vec::new();
    lv_names(root, &mut names);
    let mut lv = Vec::new();
    u32be(&mut lv, names.len() as u32);
    for n in &names {
        u16be(&mut lv, n.len() as u16);
        lv.extend_from_slice(n);
    }
    lv_record(&mut lv, root, &names);
    section(&mut out, b"LVAR", &lv);
    if debug {
        let mut dbg = Vec::new();
        u16be(&mut dbg, 1);
        u16be(&mut dbg, filename.len() as u16);
        dbg.extend_from_slice(filename);
        dbg_record(&mut dbg, root);
        section(&mut out, b"DBG\0", &dbg);
    }
    out.extend_from_slice(b"END\0");
    u32be(&mut out, 8);
    let total = out.len() as u32;
    out[8..12].copy_from_slice(&total.to_be_bytes());
    Ok(out)
}
