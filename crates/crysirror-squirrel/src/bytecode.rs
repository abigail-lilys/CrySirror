// SPDX-License-Identifier: MPL-2.0
//! Byte-order conversion of our own sq_writeclosure output only. See
//! vendor/squirrel/sqobject.cpp (WriteObject, SQFunctionProto::Save) and
//! sqopcodes.h. This module does not deserialize or execute external code.
use anyhow::{Context, Result, bail, ensure};

struct Stream<'a> {
    bytes: &'a mut [u8],
    pos: usize,
    integer: usize,
    float: usize,
}
impl Stream<'_> {
    fn take(&mut self, n: usize) -> Result<&mut [u8]> {
        let start = self.pos;
        self.pos = start.checked_add(n).context("closure length overflow")?;
        self.bytes
            .get_mut(start..self.pos)
            .context("truncated Squirrel closure")
    }
    fn scalar(&mut self, width: usize) -> Result<u64> {
        let b = self.take(width)?;
        let n = match width {
            4 => u32::from_ne_bytes((&*b).try_into()?) as u64,
            8 => u64::from_ne_bytes((&*b).try_into()?),
            _ => bail!("unexpected Squirrel scalar width"),
        };
        b.reverse();
        Ok(n)
    }
    fn count(&mut self) -> Result<usize> {
        let n = usize::try_from(self.scalar(self.integer)?)?;
        ensure!(n <= self.bytes.len(), "Squirrel count exceeds stream");
        Ok(n)
    }
    fn tag(&mut self, name: &[u8; 4]) -> Result<()> {
        ensure!(
            self.scalar(4)? == u64::from(u32::from_be_bytes(*name)),
            "unexpected closure tag"
        );
        Ok(())
    }
    fn object(&mut self) -> Result<()> {
        match self.scalar(4)? & 0x00ff_ffff {
            1 => (),
            2 | 8 => {
                self.scalar(self.integer)?;
            }
            4 => {
                self.scalar(self.float)?;
            }
            16 => {
                let n = self.count()?;
                self.take(n)?;
            }
            _ => bail!("unsupported Squirrel literal"),
        }
        Ok(())
    }
    fn function(&mut self, depth: u32) -> Result<()> {
        ensure!(depth < 256, "Squirrel prototype depth");
        self.tag(b"PART")?;
        self.object()?;
        self.object()?;
        self.tag(b"PART")?;
        let mut counts = [0usize; 8];
        for n in &mut counts {
            *n = self.count()?;
        }
        let [
            literals,
            params,
            outers,
            locals,
            lines,
            defaults,
            instructions,
            children,
        ] = counts;
        for count in [literals, params] {
            self.tag(b"PART")?;
            for _ in 0..count {
                self.object()?;
            }
        }
        self.tag(b"PART")?;
        for _ in 0..outers {
            self.scalar(self.integer)?;
            self.object()?;
            self.object()?;
        }
        self.tag(b"PART")?;
        for _ in 0..locals {
            self.object()?;
            for _ in 0..3 {
                self.scalar(self.integer)?;
            }
        }
        for n in [lines * 2, defaults] {
            self.tag(b"PART")?;
            for _ in 0..n {
                self.scalar(self.integer)?;
            }
        }
        self.tag(b"PART")?;
        for _ in 0..instructions {
            self.scalar(4)?; // _arg1
            self.take(4)?; // op, _arg0, _arg2, _arg3
        }
        self.tag(b"PART")?;
        for _ in 0..children {
            self.function(depth + 1)?;
        }
        self.scalar(self.integer)?;
        self.take(1)?; // _bgenerator
        self.scalar(self.integer)?;
        Ok(())
    }
}
pub(crate) fn swap(bytes: &mut [u8]) -> Result<()> {
    let mut s = Stream {
        bytes,
        pos: 0,
        integer: 0,
        float: 0,
    };
    ensure!(s.take(2)? == [0xfa, 0xfa], "missing Squirrel stream tag");
    s.tag(b"SQIR")?;
    ensure!(s.scalar(4)? == 1, "expected UTF-8 Squirrel VM");
    s.integer = s.scalar(4)? as usize;
    s.float = s.scalar(4)? as usize;
    s.function(0)?;
    s.tag(b"TAIL")?;
    ensure!(s.pos == s.bytes.len(), "trailing Squirrel data");
    Ok(())
}
