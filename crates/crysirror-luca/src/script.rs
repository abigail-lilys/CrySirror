// SPDX-License-Identifier: MPL-2.0
//! Harmonia FHD Win64. Fetch at RVA 0x17D5D0, names at 0x452DE0,
//! message and log dispatch at 0x189E40, strings at 0x1AAB70.
use anyhow::{Context, Result, ensure};

#[derive(Debug)]
pub struct Record<'a> {
    pub pc: usize,
    pub next: usize,
    pub opcode: u8,
    pub flags: u8,
    pub line: Option<i16>,
    pub point: Option<u16>,
    pub operands: &'a [u8],
}

impl<'a> Record<'a> {
    /// Byte PCs. Odd record sizes exclude the alignment byte.
    /// A zero size covers the remainder of the current script buffer.
    pub fn at(bytes: &'a [u8], pc: usize) -> Result<Self> {
        ensure!(pc % 2 == 0, "unaligned LUCA PC {pc}");
        let rest = bytes.get(pc..).context("LUCA PC outside chapter")?;
        let mut body = rest;
        let declared = word(&mut body)? as i16;
        ensure!(declared >= 0, "negative LUCA instruction size at {pc}");
        let size = if declared == 0 {
            rest.len()
        } else {
            declared as usize
        };
        ensure!(
            (4..=rest.len()).contains(&size),
            "invalid LUCA instruction size at {pc}"
        );
        let opcode = rest[2];
        let flags = rest[3];
        ensure!(
            flags & !7 == 0,
            "unknown LUCA record flags {flags:#x} at {pc}"
        );
        let mut body = &rest[4..size];
        let line = if flags & 1 != 0 {
            Some(word(&mut body)? as i16)
        } else {
            None
        };
        let point = if flags & 2 != 0 {
            Some(word(&mut body)?)
        } else {
            None
        };
        let next = if declared == 0 {
            bytes.len()
        } else {
            pc + size.next_multiple_of(2)
        };
        ensure!(
            next <= bytes.len(),
            "missing LUCA instruction padding at {pc}"
        );
        Ok(Self {
            pc,
            next,
            opcode,
            flags,
            line,
            point,
            operands: body,
        })
    }

    /// Decodes text-bearing commands only. Other instructions still require
    /// their own execution handlers.
    pub fn dialogue(&self) -> Result<Option<Dialogue>> {
        let mut body = self.operands;
        let kind = match self.opcode {
            0x24 => Kind::Message,
            0x2b => Kind::Log(byte(&mut body)? as i8),
            _ => return Ok(None),
        };
        let voice = word(&mut body)?;
        let text = [string(&mut body)?, string(&mut body)?, string(&mut body)?];
        let control = byte(&mut body)?;
        let value = if matches!(kind, Kind::Message) {
            Some(u32::from_le_bytes(
                body.split_off(..4)
                    .context("truncated LUCA message suffix")?
                    .try_into()?,
            ))
        } else {
            None
        };
        ensure!(
            body.is_empty(),
            "unknown LUCA dialogue layout at {}",
            self.pc
        );
        Ok(Some(Dialogue {
            kind,
            voice,
            text,
            control,
            value,
        }))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    Message,
    Log(i8),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Dialogue {
    pub kind: Kind,
    pub voice: u16,
    /// Japanese, English and Simplified Chinese, in native operand order.
    pub text: [String; 3],
    pub control: u8,
    pub value: Option<u32>,
}

impl Dialogue {
    pub(crate) fn empty_finish(&self) -> bool {
        self.kind == Kind::Message
            && self.control == 11
            && self.voice == 0
            && self.text.iter().all(String::is_empty)
    }

    pub fn localized(&self, language: crate::Language) -> &str {
        &self.text[language as usize]
    }
}

pub(crate) fn word(body: &mut &[u8]) -> Result<u16> {
    Ok(u16::from_le_bytes(
        body.split_off(..2)
            .context("truncated LUCA word")?
            .try_into()?,
    ))
}

fn byte(body: &mut &[u8]) -> Result<u8> {
    Ok(*body.split_off_first().context("truncated LUCA byte")?)
}

pub(crate) fn string(body: &mut &[u8]) -> Result<String> {
    let count = word(body)? as i16;
    if count == 0 {
        return Ok(String::new());
    }
    let n = usize::from(count.unsigned_abs());
    if count < 0 {
        let data = body
            .split_off(..n)
            .context("truncated LUCA narrow string")?;
        ensure!(byte(body)? == 0, "LUCA narrow terminator");
        return Ok(std::str::from_utf8(data)?.to_owned());
    }
    let data = body
        .split_off(..n * 2)
        .context("truncated LUCA wide string")?;
    ensure!(word(body)? == 0, "LUCA wide terminator");
    Ok(char::decode_utf16(
        data.chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]])),
    )
    .collect::<Result<_, _>>()?)
}
