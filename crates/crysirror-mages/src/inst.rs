// SPDX-License-Identifier: MPL-2.0
//! The instructions, by group and number as in impacto's table for the game.

mod flow;
mod graphics;
mod menus;
mod message;
mod sound;
mod system;

use crate::{engine::Engine, vm::Flow};
use anyhow::{Result, bail};

/// Set in the group byte when operands follow as numbers and not as expressions.
const IMMEDIATE: u8 = 0x80;
const EXPRESSION: u8 = 0xFE;

impl Engine {
    /// Runs the next instruction of the current thread.
    pub fn instruction(&mut self) -> Result<Flow> {
        let group = self.byte()?;
        if group == EXPRESSION {
            self.arg()?;
            return Ok(Flow::Next);
        }
        let immediate = group & IMMEDIATE != 0;
        let group = group & !IMMEDIATE;
        if group != 0 && group != 1 && group != 0x10 {
            return self.leave_data();
        }
        let code = self.byte()?;
        self.vm.seen.insert([group, code]);
        match group {
            0 => self.system_instruction(code, immediate),
            1 => self.graphics_instruction(code),
            _ => self.game_instruction(code),
        }
    }

    /// A thread that ran into data returns, or goes on at the next expression.
    fn leave_data(&mut self) -> Result<Flow> {
        if !self.vm.leave() {
            while self.byte()? != EXPRESSION {}
            self.arg()?;
        }
        Ok(Flow::Next)
    }

    fn system_instruction(&mut self, code: u8, immediate: bool) -> Result<Flow> {
        match code {
            0x00..=0x03 | 0x05..=0x20 | 0x28 | 0x33 | 0x55 => {
                self.flow_instruction(code, immediate)
            }
            0x21..=0x24 | 0x26 | 0x27 | 0x2C | 0x37..=0x3C | 0x3E..=0x40 | 0x4D => {
                self.sound_instruction(code)
            }
            0x43 => self.system_message(),
            0x44 => self.system_menu(),
            0x50 => self.save_icon(),
            _ => self.machine_instruction(code),
        }
    }

    fn graphics_instruction(&mut self, code: u8) -> Result<Flow> {
        match code {
            0x0A => self.calculate(),
            0x0B..=0x15 | 0x21 | 0x25 => self.message_instruction(code),
            0x22..=0x24 | 0x26..=0x2C => self.movie_instruction(code),
            // Without operands; not known.
            0x1F | 0x2D => self.unknown(1, code),
            _ => self.surface_instruction(code),
        }
    }

    fn game_instruction(&mut self, code: u8) -> Result<Flow> {
        match code {
            0x01..=0x08 | 0x0B | 0x0D | 0x0E | 0x16 | 0x17 | 0x30 | 0x36 => {
                self.scene_instruction(code)
            }
            0x27 | 0x32 | 0x33 => self.message_instruction_of_game(code),
            _ => self.menu_instruction(code),
        }
    }

    /// An instruction whose operands are known and whose effect is not. impacto plays the
    /// game without it.
    fn unknown(&mut self, group: u8, code: u8) -> Result<Flow> {
        self.note(format!(
            "instruction {group:02X} {code:02X} is not understood"
        ));
        Ok(Flow::Next)
    }

    /// One whose effect is known and missing.
    fn left_out(&mut self, what: &str) -> Result<Flow> {
        self.note(format!("left out: {what}"));
        Ok(Flow::Next)
    }
}

fn no_such(group: u8, code: u8) -> Result<Flow> {
    bail!("instruction {group:02X} {code:02X} does not exist")
}
