// SPDX-License-Identifier: MPL-2.0
//! Listing of *Remember11* scenario files (unpacked `BIP`), the console generation of
//! the scenario bytecode. It decodes operands; nothing here runs a script.

use crate::{
    bytes::{self, Cursor},
    text,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

const HEADER: &[u8; 4] = b"\x09\x0f\x06\0";
const RECORD: usize = 48;

/// `b` byte, `w` word, `v` value (top three bits select a memory segment, zero for a
/// constant), `j` jump target, `t` text offset, digit and `(n)`: raw bytes, `.`: ends.
/// Repeated groups are handled in [`listing`].
fn layout(code: u8) -> Option<&'static str> {
    Some(match code {
        0x00 => "",
        0x02 => "bjvvw",
        0x03 => "bj.",
        0x04 => "(13)",
        0x06 => ".",
        0x09 => "bvv",
        0x0b => "1w",
        0x0c | 0x2e | 0x2f | 0x30 | 0x44 | 0x45 | 0x6f => "3",
        0x0f => "bww",
        0x12 | 0x2c | 0x35 | 0x37 | 0x3b | 0x67 | 0x68 | 0x84 => "5",
        0x01
        | 0x0a
        | 0x13
        | 0x16
        | 0x38
        | 0x3a
        | 0x3c..=0x3e
        | 0x49
        | 0x4a
        | 0x53
        | 0x60
        | 0x62
        | 0x64
        | 0x6d
        | 0x6e
        | 0x70
        | 0x71
        | 0x7f
        | 0x83
        | 0x85
        | 0x86 => "b",
        0x1f => "1tww",
        0x34 => "bvwwww",
        0x3f | 0x40 | 0x42 => "bw",
        0x41 => "bv",
        0x4b | 0x61 | 0x82 => "(11)",
        0x54 => "3wwww",
        0x55 => "4",
        0x63 | 0x81 => "(15)",
        0x65 => "(37)",
        0x69 => "(21)",
        0x73 => "1twww",
        0x25 | 0x33 | 0x74 => "?",
        _ => return None,
    })
}

fn string(data: &[u8], at: u16) -> Result<String> {
    Ok(text::decode(
        Cursor::new(data, at.into()).string()?,
        text::Encoding::Japanese,
    ))
}

struct Reader<'a> {
    data: &'a [u8],
    input: Cursor<'a>,
    line: String,
    targets: Vec<u16>,
}

impl Reader<'_> {
    fn word(&mut self, kind: u8) -> Result<()> {
        let value = self.input.u16()?;
        match kind {
            b't' => write!(self.line, " {:?}", string(self.data, value)?)?,
            b'j' => {
                write!(self.line, " ->{value:04x}")?;
                if value != 0xffff {
                    self.targets.push(value);
                }
            }
            b'v' if value >> 13 != 0 => {
                write!(self.line, " mem{}[{}]", value >> 13, value & 0x1fff)?
            }
            _ => write!(self.line, " {value}")?,
        }
        Ok(())
    }

    fn raw(&mut self, count: usize) -> Result<()> {
        for byte in self.input.take(count)? {
            write!(self.line, " {byte:02x}")?;
        }
        Ok(())
    }

    fn operands(&mut self, layout: &str) -> Result<bool> {
        let mut parts = layout.bytes();
        while let Some(kind) = parts.next() {
            match kind {
                b'b' => self.raw(1)?,
                b'.' => return Ok(true),
                b'(' => {
                    let count = parts.by_ref().take_while(|c| *c != b')');
                    self.raw(count.fold(0, |sum, digit| sum * 10 + usize::from(digit - b'0')))?;
                }
                b'0'..=b'9' => self.raw((kind - b'0').into())?,
                kind => self.word(kind)?,
            }
        }
        Ok(false)
    }

    /// One instruction; true when nothing follows it.
    fn step(&mut self) -> Result<bool> {
        let code = self.input.u8()?;
        write!(self.line, "{code:02x}")?;
        let layout = layout(code).with_context(|| format!("instruction {code:02x} is unknown"))?;
        if layout != "?" {
            let local = self.input.peek() == Some(0);
            let ends = self.operands(layout)?;
            if matches!(code, 2 | 3) && !local {
                // The target is not in this file's code.
                self.targets.clear();
            }
            return Ok(ends);
        }
        let count = self.input.u8()?;
        // A choice: result address, then text, jump target and two words per option.
        let (first, each) = match code {
            0x25 => ("v", "tjww"),
            0x74 => ("v2", "tjww"),
            _ => ("", "bwbwbbww"),
        };
        self.operands(first)?;
        for _ in 0..count {
            self.operands(each)?;
        }
        Ok(false)
    }
}

/// Lists everything reachable from the file's start points, and how many of the
/// followed paths stopped at something unknown.
pub fn listing(data: &[u8]) -> Result<(String, usize)> {
    let mut out = String::new();
    let mut pending = Vec::new();
    if data.starts_with(HEADER) {
        pending.push(bytes::u16(data, 6)?);
    } else {
        for record in data.chunks_exact(RECORD) {
            let [first, second, start] = [
                bytes::u16(record, 0)?,
                bytes::u16(record, 2)?,
                bytes::u16(record, 4)?,
            ];
            if first == 0 {
                break;
            }
            writeln!(
                out,
                "entry {:?} {:?} ->{start:04x}",
                string(data, first)?,
                string(data, second)?
            )?;
            pending.push(start);
        }
    }
    ensure!(!pending.is_empty(), "not a KID console scenario file");
    let mut lines = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut failed = 0;
    while let Some(start) = pending.pop() {
        let mut at = usize::from(start);
        while seen.insert(at) {
            let mut reader = Reader {
                data,
                input: Cursor::new(data, at),
                line: String::new(),
                targets: Vec::new(),
            };
            let result = reader.step();
            pending.append(&mut reader.targets);
            let ends = match result {
                Ok(ends) => ends,
                Err(error) => {
                    failed += 1;
                    write!(reader.line, " FAILED {error:#}")?;
                    true
                }
            };
            lines.insert(at, reader.line);
            at = reader.input.at;
            if ends {
                break;
            }
        }
    }
    for (at, line) in lines {
        writeln!(out, "{at:04x} {line}")?;
    }
    Ok((out, failed))
}
