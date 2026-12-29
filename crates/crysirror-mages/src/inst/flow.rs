// SPDX-License-Identifier: MPL-2.0
//! Threads, jumps, flags and waiting.

use super::no_such;
use crate::{
    engine::Engine,
    vars::*,
    vm::{Flow, GROUPS, THREADS, field, state},
};
use anyhow::{Context, Result, ensure};

/// Marks the thread number that a thread asks of itself.
const SELF: i32 = i32::MIN;
const NO_LOOP: i32 = 0xFFFF;

impl Engine {
    pub(super) fn flow_instruction(&mut self, code: u8, immediate: bool) -> Result<Flow> {
        match code {
            // End
            0x00 => {
                self.vm.thread()[field::FLAGS] = state::DESTROY;
                return Ok(Flow::Block);
            }
            // CreateThread
            0x01 => {
                let [group, buffer] = self.args()?;
                let address = self.far_label(buffer)?;
                let parent = self.vm.current;
                let child = self.vm.create(group, buffer, address)?;
                self.vm.thread()[field::PARAMETER] = child as i32;
                if let Some(thread) = &mut self.vm.threads[child] {
                    thread[field::PARAMETER] = parent as i32;
                }
                self.run_thread(child)?;
            }
            // KillThread
            0x02 => {
                let id = self.arg()? & !SELF;
                if let Some(Some(thread)) = self.vm.threads.get_mut(id as usize) {
                    thread[field::FLAGS] |= state::DESTROY;
                }
                if id as usize == self.vm.current {
                    return Ok(Flow::Block);
                }
            }
            // Reset, Vsync
            0x03 | 0x1C => return Ok(Flow::Block),
            // Wait
            0x05 => {
                let frames = self.arg()?;
                return Ok(self.wait(frames));
            }
            // Halt
            0x06 => {
                self.vm.thread()[field::FLAGS] |= state::PAUSE;
                return Ok(Flow::Retry);
            }
            // Jump
            0x07 => {
                let address = self.label()?;
                self.go(address);
            }
            // JumpTable
            0x08 => {
                let index = usize::try_from(self.arg()?)?;
                let table = self.label()?;
                let script = self.here()?;
                let label = script.u16(table + 2 * index)?;
                let address = script.label(label.into())?;
                self.go(address);
            }
            // GetLabelAdr: not known to take operands.
            0x09 => return self.unknown(0, code),
            // If
            0x0A => {
                let wanted = self.byte()? != 0;
                let value = self.arg()? != 0;
                let address = self.label()?;
                self.go_if(wanted == value, address);
            }
            // Call
            0x0B => {
                let address = self.label()?;
                let buffer = self.vm.thread()[field::BUFFER];
                self.vm.call(buffer, address)?;
            }
            // JumpFar, CallFar
            0x0C | 0x0D => {
                let buffer = self.arg()?;
                let address = self.far_label(buffer)?;
                if code == 0x0C {
                    self.vm.jump(buffer, address);
                } else {
                    self.vm.call(buffer, address)?;
                }
            }
            // Return
            0x0E => {
                ensure!(self.vm.leave(), "return without a call");
            }
            // Loop
            0x0F => {
                let label = i32::from(self.short()?);
                let count = self.arg()?;
                let address = self.here()?.label(label as usize)?;
                let thread = self.vm.thread();
                if thread[field::LOOP_LABEL] != label {
                    thread[field::LOOP_LABEL] = label;
                    thread[field::LOOP_COUNT] = count;
                }
                thread[field::LOOP_COUNT] = thread[field::LOOP_COUNT].wrapping_sub(1);
                if thread[field::LOOP_COUNT] != 0 {
                    thread[field::ADDRESS] = address as i32;
                } else {
                    thread[field::LOOP_LABEL] = NO_LOOP;
                }
            }
            // FlagOnJump
            0x10 => {
                let wanted = self.byte()? != 0;
                let flag = self.arg()?;
                let address = self.label()?;
                self.go_if(self.vars.script_flag(flag) == wanted, address);
            }
            // FlagOnWait
            0x11 => {
                let wanted = self.byte()? != 0;
                let flag = self.arg()?;
                return Ok(Flow::retry_if(self.vars.script_flag(flag) == wanted));
            }
            // SetFlag, ResetFlag
            0x12 | 0x13 => {
                let flag = self.arg()?;
                self.vars.set_script_flag(flag, code == 0x12);
            }
            // CopyFlag
            0x14 => {
                let [from, to] = self.args()?;
                let value = self.vars.script_flag(from);
                self.vars.set_script_flag(to, value);
            }
            // KeyOnJump
            0x15 => {
                let pressed = self.key_test()?;
                let address = self.label()?;
                self.go_if(pressed, address);
            }
            // KeyWait
            0x16 => return Ok(Flow::retry_if(!self.key_test()?)),
            // KeyWaitTimer
            0x17 => {
                let kind = self.byte()?;
                let [frames, buttons, state] = self.args()?;
                let pressed = self.input.test(kind, buttons, state);
                let wait = &mut self.vm.thread()[field::WAIT];
                *wait = match *wait {
                    _ if pressed => 0,
                    ..=0 => frames.saturating_add(1),
                    left => left - 1,
                };
                return Ok(Flow::retry_if(*wait > 0));
            }
            // MemberWrite
            0x18 => {
                let (index, value) = if immediate {
                    (self.byte()?.into(), self.long()?)
                } else {
                    let [index, value] = self.args()?;
                    (index, value)
                };
                *self.member(index)? = value;
            }
            // ThreadControl
            0x19 => {
                let [group, control] = self.args()?;
                let group = usize::try_from(group)
                    .ok()
                    .filter(|group| *group < GROUPS)
                    .with_context(|| format!("thread group {group} is out of range"))?;
                let flags = &mut self.vm.groups[group];
                match control {
                    0 => *flags |= state::DESTROY,
                    1 => *flags |= state::PAUSE,
                    2 => *flags &= !state::PAUSE,
                    3 => *flags &= !state::DISPLAY,
                    4 => *flags |= state::DISPLAY,
                    _ => {}
                }
            }
            // GetSelfPointer
            0x1A => {
                let id = self.vm.current as i32;
                self.vm.thread()[field::PARAMETER] = id | SELF;
            }
            // LoadJump
            0x1B => {
                let script = self.arg()?;
                let label = self.short()?;
                let buffer = self.vm.thread()[field::BUFFER];
                self.load_script(buffer, script)?;
                let address = self.here()?.label(label.into())?;
                self.go(address);
            }
            // Test: works out a value for nothing.
            0x1D => {
                self.arg()?;
            }
            // ThreadControlStore
            0x1E => {
                self.byte()?;
                return self.unknown(0, code);
            }
            // Switch
            0x1F => self.vm.switch = self.arg()?,
            // Case
            0x20 => {
                let value = self.arg()?;
                let address = self.label()?;
                self.go_if(self.vm.switch == value, address);
            }
            // CopyThreadWork
            0x28 => {
                let [from, to, first, count] = self.args()?;
                let own = self.vm.current;
                let thread = |id: i32| match id & !SELF {
                    0 => own,
                    id => (id as usize).min(THREADS - 1),
                };
                let first = field::VARIABLES + usize::try_from(first)?;
                let range = first..first + usize::try_from(count)?;
                ensure!(range.end <= field::COUNT, "thread variables {range:?}");
                let values = self.vm.threads[thread(from)]
                    .as_ref()
                    .map(|from| from.fields[range.clone()].to_vec());
                if let (Some(values), Some(to)) = (values, &mut self.vm.threads[thread(to)]) {
                    to.fields[range].copy_from_slice(&values);
                }
            }
            // Mwait: skipped together with the text.
            0x33 => {
                let [frames, _] = self.args()?;
                if self.vars.flag(SF_MESALLSKIP) {
                    self.vm.thread()[field::WAIT] = 0;
                    return Ok(Flow::Next);
                }
                return Ok(self.wait(frames));
            }
            // ReturnIfFlag
            0x55 => {
                let wanted = self.byte()? != 0;
                let flag = self.arg()?;
                if self.vars.script_flag(flag) == wanted {
                    self.vm.leave();
                }
            }
            _ => return no_such(0, code),
        }
        Ok(Flow::Next)
    }

    fn go(&mut self, address: usize) {
        self.vm.thread()[field::ADDRESS] = address as i32;
    }

    fn go_if(&mut self, condition: bool, address: usize) {
        if condition {
            self.go(address);
        }
    }

    fn wait(&mut self, frames: i32) -> Flow {
        let wait = &mut self.vm.thread()[field::WAIT];
        if *wait <= 0 {
            *wait = frames.saturating_add(1);
        }
        *wait -= 1;
        Flow::retry_if(*wait > 0)
    }

    fn key_test(&mut self) -> Result<bool> {
        let kind = self.byte()?;
        let [buttons, state] = self.args()?;
        Ok(self.input.test(kind, buttons, state))
    }
}
