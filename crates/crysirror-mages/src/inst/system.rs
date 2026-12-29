// SPDX-License-Identifier: MPL-2.0
//! The console, saving and arithmetic.

use super::no_such;
use crate::{
    config::QuickSave,
    engine::Engine,
    files::Mount,
    geometry::vec2,
    page::Page,
    scene::{BACKGROUNDS, CHARACTERS, STRIDE},
    sound::Lips,
    ui::MessageBox,
    vars::*,
    vm::{Flow, field},
};
use anyhow::Result;
use std::f64::consts::TAU;

const NONE: i32 = 0xFFFF;

fn sine(angle: i32) -> f64 {
    (f64::from(angle) * TAU / 65536.0).sin()
}

fn cosine(angle: i32) -> f64 {
    (f64::from(angle) * TAU / 65536.0).cos()
}

fn quotient(number: i64, by: i64) -> i32 {
    number.checked_div(by).unwrap_or(i64::from(i32::MAX)) as i32
}

impl Engine {
    pub(super) fn machine_instruction(&mut self, code: u8) -> Result<Flow> {
        match code {
            // ScriptLoad
            0x04 => {
                let [buffer, script] = self.args()?;
                self.load_script(buffer, script)?;
            }
            // PadAct, PadActEx: rumble
            0x25 | 0x4E => {
                self.args::<3>()?;
                return self.left_out("rumble (00 25, 00 4E)");
            }
            // UPLmenuUI, UPLxTitle, SetPlayer, AchievementIcon, ReloadScriptMenu
            0x29 | 0x2D | 0x30 | 0x36 | 0x49 | 0x4A | 0x4B => {
                self.byte()?;
            }
            // SaveOld
            0x2A => return self.saves(),
            // SaveIconLoad, PresenceMO6, SetX360SysMesPos, DebugSetup
            0x2B | 0x2E | 0x42 | 0x4F => {
                self.arg()?;
            }
            // SetAchievement
            0x2F => {
                if self.byte()? == 1 {
                    self.arg()?;
                }
            }
            // VoiceTableLoad
            0x31 => {
                let file = self.arg()?;
                if !self.sounds.lips.is_loaded() {
                    let data = u32::try_from(file)
                        .map_err(Into::into)
                        .and_then(|file| self.files.read(Mount::System, file));
                    match data.and_then(Lips::parse) {
                        Ok(lips) => self.sounds.lips = lips,
                        Err(error) => self.note(format!("mouth movements: {error:#}")),
                    }
                }
            }
            // SetPadCustom, SignIn
            0x32 | 0x35 => {}
            // Terminate
            0x34 => {
                self.quit = true;
                return Ok(Flow::Block);
            }
            // DebugPrint
            0x3D => {
                self.args::<2>()?;
            }
            0x41 => return self.unknown(0, code),
            0x52 => {
                self.arg()?;
                return self.unknown(0, code);
            }
            0x53 | 0x54 => {
                self.args::<2>()?;
                return self.unknown(0, code);
            }
            // GetNowTime
            0x45 => {
                let words = [
                    SW_TIMEYEAR,
                    SW_TIMEMONTH,
                    SW_TIMEDAY,
                    SW_TIMEHOUR,
                    SW_TIMEMINUTE,
                    SW_TIMESECOND,
                    SW_TIMEWEEK,
                ];
                for (word, value) in words.into_iter().zip(self.now) {
                    self.vars[word] = value;
                }
            }
            // GetSystemStatus
            0x46 => {
                let value = match self.arg()? {
                    1 => !self.sounds.is_playing(crate::sound::channel::VOICE),
                    5 => self.vars.flag(SF_MESALLSKIP),
                    10 => self.auto_mode,
                    11 => true,
                    _ => return Ok(Flow::Next),
                };
                self.vm.thread()[field::PARAMETER] = value.into();
            }
            // Reboot, ReloadScript
            0x47 | 0x48 => {
                self.restart = true;
                return Ok(Flow::Block);
            }
            // GlobalSystemMessage
            0x51 => match self.byte()? {
                0 => self.vars[SW_SYSMESALPHA] = self.arg()?,
                1 => self.vars[SW_SYSMESANIMCTCUR] += 8,
                3 => {
                    self.vars[SW_SYSMESANIMCTCUR] -= 8;
                    if self.vars[SW_SYSMESANIMCTCUR] == 0 {
                        self.vars[SW_SYSMESALPHA] = 255;
                    }
                }
                _ => {}
            },
            _ => return no_such(0, code),
        }
        Ok(Flow::Next)
    }

    /// The save file. Reading and writing it end within the instruction.
    fn saves(&mut self) -> Result<Flow> {
        match self.byte()? {
            0 | 13 => self.save.store_system(&self.vars),
            2 => self.load_system_save()?,
            16 => {
                let slot = self.vars[SW_SAVEFILENO] as usize;
                self.save.store(slot, self.now);
                self.ui.files.stale = true;
            }
            30 => {
                self.vars.set_flag(SF_SAVEICON, true);
                self.write_saves();
            }
            kind @ (32 | 34) => {
                self.vars.set_flag(SF_SAVEICON, true);
                self.mount_saves(kind == 32);
            }
            50 => self.vars.set_flag(SF_SAVEICON, true),
            31 | 33 | 35 | 51 => self.vars.set_flag(SF_SAVEICON, false),
            // Steps of the console's save dialogs.
            1 | 3..=5 | 10..=12 | 20 | 21 | 36 | 37 | 52 | 53 => {}
            kind => return self.left_out(&format!("save step {kind} (00 2A)")),
        }
        Ok(Flow::Next)
    }

    /// SystemMes: the box that the running thread shows.
    pub(super) fn system_message(&mut self) -> Result<Flow> {
        let kind = self.byte()?;
        let by_expression = kind & 0x80 != 0;
        let kind = kind & 0x3F;
        let kind = if kind > 0x10 { kind - 0x10 } else { kind };
        let id = self.vm.current;
        let boxes = &mut self.ui.boxes;
        match kind {
            0 | 1 => {
                boxes.insert(id, MessageBox::default());
            }
            2 => {
                self.arg()?;
                if let Some(message) = self.ui.boxes.get(&id) {
                    self.vars[SW_SYSMESANIMCTF] = 2 * message.line_count() as i32 + 33;
                }
            }
            3 | 4 => {
                if by_expression && self.byte()? == 1 {
                    self.arg()?;
                }
                let (_, at) = self.line(by_expression)?;
                let text = MessageBox::text(self, at);
                if let Some(message) = self.ui.boxes.get_mut(&id) {
                    if kind == 3 {
                        message.add_line(text);
                    } else {
                        message.add_answer(text);
                    }
                }
            }
            5 => {
                let Some(message) = boxes.get(&id) else {
                    return Ok(Flow::Next);
                };
                let done = if message.has_answers() {
                    message.answered
                } else {
                    self.input.any(crate::input::pad::A)
                };
                return Ok(Flow::retry_if(!done));
            }
            6 => {
                let mode = self.modes[crate::mo6tw::MODE_SYSTEM];
                let Some(message) = boxes.get_mut(&id) else {
                    return Ok(Flow::Next);
                };
                if message.fade.hidden() {
                    message.show(mode.size + mode.line_gap);
                }
                return Ok(Flow::retry_if(!message.fade.shown()));
            }
            7 => {
                let Some(message) = boxes.get_mut(&id) else {
                    return Ok(Flow::Next);
                };
                if message.fade.shown() {
                    message.fade.hide();
                }
                if !message.fade.hidden() {
                    return Ok(Flow::Retry);
                }
                boxes.remove(&id);
            }
            _ => {}
        }
        Ok(Flow::Next)
    }

    /// PressStart, which shows the save icon in this game.
    pub(super) fn save_icon(&mut self) -> Result<Flow> {
        match self.byte()? {
            0 => {
                let [x, y] = self.args()?;
                self.ui.icons.show_save(Some(vec2(x as f32, y as f32)));
            }
            1 | 6 | 7 => self.ui.icons.hide_save(),
            2 => {
                self.args::<3>()?;
            }
            3 => {
                self.arg()?;
            }
            4 => self.ui.icons.show_save(None),
            5 => {
                self.args::<2>()?;
            }
            _ => {}
        }
        Ok(Flow::Next)
    }

    /// Calc
    pub(super) fn calculate(&mut self) -> Result<Flow> {
        let kind = self.byte()?;
        let (target, value) = match kind {
            0 | 1 => {
                let [target, angle] = self.args()?;
                let part = if kind == 0 {
                    sine(angle)
                } else {
                    cosine(angle)
                };
                (target, (part * 65536.0) as i32)
            }
            2 => {
                let [target, x, y] = self.args()?;
                let angle = f64::from(y).atan2(x.into()) / std::f64::consts::PI;
                (target, (angle * 16384.0) as i32)
            }
            3 | 4 => {
                let [target, base, angle, offset] = self.args()?;
                let part = if kind == 3 {
                    sine(angle)
                } else {
                    cosine(angle)
                };
                let part = (part * 65536.0) as i32;
                (target, offset.wrapping_add(base.wrapping_mul(part)))
            }
            // To the nearest whole number.
            5 => {
                let [target, value, by, divisor] = self.args()?.map(i64::from);
                let exact = (by * value) as f64 * 10.0 / divisor as f64;
                (target as i32, ((exact + 5.0) / 10.0) as i32)
            }
            // Slows down toward the end.
            6 => {
                let [target, value, step, steps] = self.args()?;
                let [x, a, b] = [value, step, steps].map(i64::from);
                let value = if steps >= 2 {
                    let whole = quotient(20 * a * x, b);
                    let back = quotient(i64::from(quotient(10 * a * a * x, b)), b);
                    (whole + 5 - back) / 10
                } else {
                    value
                };
                (target, value)
            }
            _ => return self.unknown(1, 0x0A),
        };
        *self.vars.word(target)? = value;
        Ok(Flow::Next)
    }

    /// MSinit: clears what belongs to a game, a title or everything.
    pub(super) fn initialize(&mut self) -> Result<Flow> {
        let kind = self.arg()?;
        if kind == 0 {
            self.vars.flags[..500].fill(0);
            self.vars.work[..6000].fill(0);
            self.vars[SW_SYSMESALPHA] = 255;
        }
        if kind == 2 {
            for range in [0..100, 150..225, 300..400] {
                self.vars.flags[range].fill(0);
            }
            for range in [0..600, 1000..1700, 2300..2320, 2328..3600] {
                self.vars.work[range].fill(0);
            }
        }
        if kind == 2 || kind == 5 {
            self.ui.backlog.clear();
        }
        if kind <= 1 {
            self.vars[SW_GAMESTATE] = 0;
            for id in 0..BACKGROUNDS {
                let base = SW_BG1POSX + STRIDE * id;
                self.vars.work[base..base + STRIDE].fill(0);
                self.vars.set_flag(SF_BG1DISP + id, false);
            }
            for id in 0..self.pages.len() {
                self.pages[id] = Page::new();
                self.vars.set_flag(SF_MESWINDOW0OPENFL + id, false);
            }
        }
        if kind == 1 {
            self.vars.set_flag(SF_MESREVDISABLE, false);
            self.vars[SW_BGLINK] = 0;
            self.vars[SW_BGLINK2] = 0;
        }
        for id in 0..BACKGROUNDS {
            self.vars[SW_BG1SURF + id] = id as i32;
            self.vars[SW_BG1ALPHA + STRIDE * id] = 256;
            self.vars[SW_BG1NO + STRIDE * id] = NONE;
        }
        for id in 0..CHARACTERS {
            self.vars[SW_CHA1SURF + id] = id as i32;
            self.vars[SW_CHA1ALPHA + STRIDE * id] = 256;
        }
        self.vars[SW_MESWINDOW_COLOR] = 0xFF_FFFF;
        self.vars[SW_BGMREQNO] = NONE;
        self.vars[SW_BGMVOL] = 100;
        for channel in 0..3 {
            self.vars[SW_SEREQNO + channel] = NONE;
            self.vars[SW_SEVOL + channel] = 100;
        }
        self.vars[SW_MOVIEALPHA] = 256;
        self.vars[SW_SINSTALL_ALL] = 100;
        (self.skip_mode, self.auto_mode) = (false, false);
        Ok(Flow::Next)
    }

    /// AutoSaveOld
    pub(super) fn auto_save(&mut self) -> Result<Flow> {
        let kind = self.byte()?;
        let wanted = if self.vars.flag(SF_SAVEDISABLE) {
            QuickSave::Never
        } else {
            self.config.quick_save
        };
        // Loading a save must not at once make the same one again.
        let restart = self.vars[SW_AUTOSAVERESTART];
        let quick = match kind {
            0 => matches!(wanted, QuickSave::Scenes | QuickSave::Both) && restart != 1,
            1 => matches!(wanted, QuickSave::Triggers | QuickSave::Both) && restart != 3,
            3 => true,
            _ => false,
        };
        match kind {
            0 | 1 | 5 => {
                self.keep_state();
                self.vars.set_flag(SF_AUTOSAVEENABLE, true);
                self.vars[SW_AUTOSAVERESTART] = 0;
            }
            3 => {
                self.vars.set_flag(SF_AUTOSAVEENABLE, false);
            }
            10 => {
                self.vars.set_flag(SF_SAVECAPTURE, true);
                return Ok(Flow::Block);
            }
            20 | 0xFF => return Ok(Flow::Block),
            _ => {}
        }
        if quick {
            self.quick_save();
        }
        Ok(Flow::Next)
    }
}
