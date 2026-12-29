// SPDX-License-Identifier: MPL-2.0
//! Bounded Sakura2 data initializers. Addresses are guest offsets tagged
//! with a segment number. No address is converted to a host pointer.
use crate::image::Reader;
use anyhow::{Context, Result, bail, ensure};

#[derive(Default)]
pub(crate) struct Segments {
    pub globals: Vec<u8>,
    pub constants: Vec<u8>,
}
impl Segments {
    fn offset(address: u64) -> Result<usize> {
        ensure!(address >> 56 == 4, "Sakura2 write outside guest globals");
        Ok(usize::try_from(address & 0x00ff_ffff_ffff_ffff)?)
    }
    pub fn initialize(&mut self, code: &[u8], entries: &[usize], stack_limit: usize) -> Result<()> {
        let mut remaining = 1_000_000u32;
        for &at in entries {
            let mut r = Reader { data: code, at };
            let mut regs = [0u64; 16];
            let mut stack = Vec::new();
            loop {
                remaining = remaining
                    .checked_sub(1)
                    .context("Sakura2 initializer instruction limit")?;
                let at = r.at;
                let reg = |n: u8| -> Result<usize> {
                    ensure!(n < 16, "Sakura2 register {n}");
                    Ok(n as usize)
                };
                match r.byte()? {
                    0xdc => {
                        ensure!(stack.len() < stack_limit, "Sakura2 initializer stack limit");
                        stack.push(regs[reg(r.byte()?)?]);
                    }
                    0xdd => {
                        regs[reg(r.byte()?)?] =
                            stack.pop().context("Sakura2 initializer stack underflow")?
                    }
                    0x9b => {
                        let target = reg(r.byte()?)?;
                        regs[target] = u64::from_le_bytes(r.take(8)?.try_into()?);
                    }
                    op @ (0x84 | 0x85) => {
                        let desc = r.byte()?;
                        let base = regs[usize::from((desc >> 3) & 15)];
                        let src = regs[reg(r.byte()?)?];
                        let delta = if op == 0x85 { r.word()? as i32 } else { 0 };
                        let offset = Self::offset(base)?
                            .checked_add_signed(delta as isize)
                            .context("Sakura2 address overflow")?;
                        let width = match desc & 7 {
                            0 => 8,
                            1 => 4,
                            2 => 2,
                            3 => 1,
                            _ => bail!("unsupported Sakura2 store format at {at:#x}"),
                        };
                        self.globals
                            .get_mut(offset..)
                            .and_then(|s| s.get_mut(..width))
                            .context("Sakura2 global store out of bounds")?
                            .copy_from_slice(&src.to_le_bytes()[..width]);
                    }
                    0xfe => {}
                    0xd8 => {
                        ensure!(stack.is_empty(), "unbalanced Sakura2 initializer stack");
                        break;
                    }
                    op => bail!("unsupported Sakura2 initializer opcode {op:#04x} at {at:#x}"),
                }
            }
        }
        Ok(())
    }
}
