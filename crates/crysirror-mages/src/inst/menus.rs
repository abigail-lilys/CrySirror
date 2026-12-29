// SPDX-License-Identifier: MPL-2.0
//! Menus, loading and what belongs to the game as a whole.

use super::no_such;
use crate::{
    engine::Engine,
    input::pad,
    ui::{Purpose, files},
    vars::*,
    vm::Flow,
};
use anyhow::{Context, Result};

/// `SW_TITLECUR1` before anything was chosen.
const NO_ENTRY: i32 = 0xFF;

impl Engine {
    pub(super) fn menu_instruction(&mut self, code: u8) -> Result<Flow> {
        match code {
            0x00 => return self.initialize(),
            // SaveSlot
            0x09 => {
                self.args::<2>()?;
            }
            // SystemMain, AllClear, AchChkTitle, ChkClearFlag: without operands.
            0x0A | 0x1E | 0x2D | 0x2F => {}
            // GameInfoInit, ClearFlagChk, Option, SystemDataReset, DebugData,
            // AchievementMenu, SoundMenu, Album, MovieMode, ClistInit: the menus follow
            // the shared words.
            0x0C | 0x12..=0x15 | 0x1C | 0x1D | 0x1F..=0x21 => {
                self.byte()?;
            }
            // Of this game alone.
            0x0F => {
                self.byte()?;
                self.args::<3>()?;
                return self.unknown(0x10, code);
            }
            0x10 => {
                self.byte()?;
                self.args::<2>()?;
                return self.unknown(0x10, code);
            }
            0x11 => {
                self.byte()?;
                let kind = self.byte()?;
                if kind != 2 {
                    self.args::<3>()?;
                }
                if kind != 0 && kind != 2 {
                    self.args::<4>()?;
                }
                return self.unknown(0x10, code);
            }
            // Help: manuals need no loading.
            0x1B => {
                if self.byte()? == 0 {
                    self.vars.set_flag(SF_MANUALLOAD, false);
                    self.vars.set_flag(SF_MANUALLOAD_COMPLETE, true);
                    self.vars.set_flag(SF_MANUALLOAD_END, false);
                }
            }
            0x22 => return self.auto_save(),
            // SaveMenuOld
            0x23 => return self.save_menu(),
            // LoadDataOld
            0x24 => {
                let slot = usize::try_from(self.arg()?)?;
                let entry = files::entry(self, self.ui.files.purpose, slot).cloned();
                let entry = entry.with_context(|| format!("save {slot} is empty"))?;
                entry.restore(&mut self.vars, &mut self.vm)?;
                if self.vars[SW_MESWINDOW_COLOR] == 0 {
                    self.vars[SW_MESWINDOW_COLOR] = 0xFF_FFFF;
                }
            }
            // SetPlayMode
            0x28 => {
                let mode = self.arg()?;
                (self.auto_mode, self.skip_mode) = match mode {
                    4 => (false, true),
                    _ => (mode & 4 != 0, mode & 3 != 0),
                };
            }
            // SetEVflag
            0x29 => {
                let picture = self.arg()?;
                self.save.unlock_picture(picture);
            }
            // SetCutin
            0x2A => {
                self.byte()?;
                self.args::<3>()?;
                return self.left_out("cut-ins (10 2A)");
            }
            // SetSceneViewFlag
            0x2E => {
                self.arg()?;
            }
            // TitleMenuOld
            0x34 => return Ok(self.title_menu()),
            // For later games of the engine.
            0x37..=0x3A => return self.other_games(code),
            _ => return no_such(0x10, code),
        }
        Ok(Flow::Next)
    }

    /// Tells the script of a choice with the button that it waits for.
    fn confirm(&mut self) {
        self.input.pressed |= pad::A;
    }

    pub(super) fn system_menu(&mut self) -> Result<Flow> {
        if self.byte()? == 1 && std::mem::take(&mut self.ui.system.chosen) {
            self.confirm();
        }
        Ok(Flow::Next)
    }

    fn save_menu(&mut self) -> Result<Flow> {
        match self.byte()? {
            0 => {
                let purpose = self.byte()?;
                let purpose = Purpose::from_script(purpose)
                    .with_context(|| format!("save menu {purpose}"))?;
                self.ui.files.purpose = purpose;
                self.vars[SW_SAVEFILESTATUS] = 0;
                return Ok(Flow::retry_if(self.ui.files.fade.moving()));
            }
            1 => {
                if std::mem::take(&mut self.ui.files.chosen) {
                    self.confirm();
                }
            }
            2 => self.ui.files.stale = true,
            10 => {
                self.byte()?;
            }
            _ => {}
        }
        Ok(Flow::Next)
    }

    /// Waits until something was chosen or the player went back.
    fn title_menu(&mut self) -> Flow {
        if self.vars[SW_TITLECUR1] == NO_ENTRY {
            self.vars[SW_TITLECUR1] = 0;
        }
        if std::mem::take(&mut self.ui.title.chosen) {
            self.confirm();
            return Flow::Next;
        }
        Flow::retry_if(!self.input.any(pad::B))
    }

    fn other_games(&mut self, code: u8) -> Result<Flow> {
        let kind = self.byte()?;
        match (code, kind) {
            (0x37, 0 | 1) => {
                self.byte()?;
                self.arg()?;
            }
            (0x37, 2 | 3) => {
                self.byte()?;
                self.arg()?;
                self.short()?;
            }
            (0x37, 4) => {
                for _ in 0..6 {
                    self.short()?;
                }
            }
            (0x37, 15) | (0x39, 4..=7 | 10 | 11) => {
                self.arg()?;
            }
            (0x37, 18) | (0x3A, 0) => {
                self.args::<2>()?;
            }
            (0x38, 0) => {
                self.short()?;
            }
            (0x39, 0) => {
                self.short()?;
                self.short()?;
            }
            (0x39, 2 | 3) => {
                self.arg()?;
                self.short()?;
            }
            _ => {}
        }
        self.unknown(0x10, code)
    }
}
