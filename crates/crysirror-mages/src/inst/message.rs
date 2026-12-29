// SPDX-License-Identifier: MPL-2.0
//! Text, choices, tips and the backlog.

use super::no_such;
use crate::{
    engine::Engine,
    files::Mount,
    mo6tw::MODES,
    page::{MODE_NVL, PAGES, Phase, STRIDE, window},
    script::Script,
    sound::channel,
    text::{Advance, Kind, Mode, Text, Token, class},
    tips,
    vars::*,
    vm::{Flow, Location, field},
};
use anyhow::{Context, Result, ensure};

/// Flags and words that name nobody.
const NARRATOR: i32 = 32;
const LAST_CHARACTER: i32 = 31;
/// `SW_TITLE` while no chapter runs.
const NO_CHAPTER: i32 = 0xFFFF;
/// Length of the instructions behind a choice that show its save's icon.
const CHOICE_SAVE: i32 = 12;

impl Engine {
    fn page(&mut self) -> usize {
        self.vm.thread().page
    }

    fn set_page(&mut self) -> Result<usize> {
        let page = self.arg()?;
        let page = usize::try_from(page)
            .ok()
            .filter(|page| *page < PAGES)
            .with_context(|| format!("message page {page}"))?;
        self.vm.thread().page = page;
        Ok(page)
    }

    fn page_mode(&self, page: usize) -> usize {
        let mode = self.vars[SW_MESMODE0 + STRIDE * page];
        usize::try_from(mode).unwrap_or(0).min(MODES - 1)
    }

    pub(super) fn message_instruction(&mut self, code: u8) -> Result<Flow> {
        match code {
            // The pinned reference has no wait condition for MesVoiceWait.
            0x0B => return self.left_out("MesVoiceWait (01 0B)"),
            // Mes
            0x0C => return self.message(),
            // MesMain
            0x0D => {
                let keep = self.byte()? == 1;
                return Ok(self.wait_for_reader(keep));
            }
            // SetMesModeFormat
            0x0E => {
                let id = self.arg()?;
                let at = self.label()?;
                let mode = Mode::read(self.here()?, at)?;
                let slot = usize::try_from(id)
                    .ok()
                    .and_then(|id| self.modes.get_mut(id));
                *slot.with_context(|| format!("text mode {id}"))? = mode;
            }
            // SetNGmoji: characters that must not start or end a line.
            0x0F => {
                for class in [class::CLOSING, class::OPENING] {
                    let at = self.string()?;
                    for token in self.tokens(at)? {
                        if let Token::Glyph(code) = token
                            && let Some(classes) = self.classes.get_mut(usize::from(code))
                        {
                            *classes |= class;
                        }
                    }
                }
            }
            // MesRev
            0x10 => match self.byte()? {
                0 => self.ui.backlog.wanted = true,
                2 => self.ui.backlog.wanted = false,
                _ => {}
            },
            // MessWindow
            0x11 => return self.message_window(),
            // Sel
            0x12 => match self.byte()? {
                0 => {
                    let plain = self.arg()? != 0;
                    self.ui.choice.start(plain);
                }
                kind @ (1 | 2 | 0x81 | 0x82) => {
                    let (_, at) = self.line(kind & 0x80 != 0)?;
                    if kind & 2 != 0 {
                        self.arg()?;
                    }
                    let mut choice = std::mem::take(&mut self.ui.choice);
                    choice.add(self, at);
                    self.ui.choice = choice;
                }
                _ => {}
            },
            // Select
            0x13 => return self.choose(),
            // SysSel, SysSelect
            0x14 => {
                if self.byte()? >= 2 {
                    self.string()?;
                }
                return self.unknown(1, code);
            }
            0x15 => {
                match self.byte()? & 0xF {
                    0 => {
                        self.args::<2>()?;
                    }
                    2 | 3 => {
                        self.arg()?;
                    }
                    _ => {}
                }
                return self.unknown(1, code);
            }
            // SetTextTable
            0x21 => {
                let id = self.arg()?;
                let address = self.label()?;
                let buffer = self.vm.thread()[field::BUFFER] as usize;
                let table = usize::try_from(id)
                    .ok()
                    .and_then(|id| self.vm.text_tables.get_mut(id));
                *table.with_context(|| format!("text table {id}"))? = Location { buffer, address };
            }
            // SetRevMes: a line for the backlog alone.
            0x25 => {
                let kind = self.byte()?;
                let voiced = kind & 1 != 0;
                let (mut voice, mut character) = (None, 0);
                if voiced {
                    voice = Some(self.arg()?);
                    character = self.arg()?;
                    if kind & 2 != 0 {
                        self.arg()?;
                    }
                }
                let (line, at) = self.line(kind & 0x80 != 0)?;
                let script = self.here()?.id as i32;
                self.save.set_line_read(script, line);
                if !self.vars.flag(SF_REVADDDISABLE) {
                    self.log_line(at, voice, character);
                }
            }
            _ => return no_such(1, code),
        }
        Ok(Flow::Next)
    }

    /// The number of a line and where it is.
    pub(super) fn line(&mut self, by_expression: bool) -> Result<(i32, Location)> {
        let line = if by_expression {
            self.arg()?
        } else {
            self.short()?.into()
        };
        Ok((line, self.string_at(u16::try_from(line)?)?))
    }

    fn message(&mut self) -> Result<Flow> {
        let start = self.vm.start;
        let id = self.page();
        // After loading a save the window has to come back.
        if self.pages[id].fade.is_out() && self.vars.flag(SF_MESWINDOW0OPENFL + id) {
            self.pages[id].fade.restart();
        }
        let kind = self.byte()?;
        let voice = (kind & 1 != 0).then(|| self.arg()).transpose()?;
        let mut character = self.arg()?;
        let acting = (kind & 2 != 0).then(|| self.arg()).transpose()?;
        if character == NARRATOR {
            character = 0;
        }
        let (line, at) = self.line(kind & 0x80 != 0)?;
        let script = self.here()?.id;
        if !self.window_has(id, window::NO_SKIP_CHECK) {
            let read = self.save.line_read(script as usize, line as usize);
            self.vars.set_flag(SF_MESREAD, read);
            self.check_skip();
        }
        self.vars[SW_LINEID + 2 * id] = line;
        self.vars[SW_SCRIPTID + 2 * id] = script as i32;
        let skipping = self.vars.flag(SF_MESALLSKIP);
        if skipping {
            self.sounds.stop(channel::VOICE, 0.0);
        }
        if self.vars.flag(SF_MESCLEAR0 + id) {
            self.vars.set_flag(SF_MESCLEAR0 + id, false);
            self.pages[id].clear();
        }
        self.set_text(id, at, voice)?;
        let page = &mut self.pages[id];
        page.character = acting.unwrap_or(character).min(LAST_CHARACTER);
        self.vars[SW_ANIME0CHANO + id] = character;

        if self.vars.flag(SF_MESSAVEPOINT_SSP + id) {
            self.vars.set_flag(SF_MESSAVEPOINT_SSP + id, false);
        } else if !self.window_has(id, window::NO_AUTOSAVE) && self.vars[SW_TITLE] != NO_CHAPTER {
            // A save begins with this line.
            let next = std::mem::replace(&mut self.vm.thread()[field::ADDRESS], start as i32);
            self.keep_state();
            self.vm.thread()[field::ADDRESS] = next;
            self.vars.set_flag(SF_SAVECAPTURE, true);
            self.vars.set_flag(SF_AUTOSAVEENABLE, true);
        }
        self.vars.set_flag(SF_CHAANIME + id, true);
        if let Some(voice) = voice
            && !skipping
            && self.has(Mount::Voice, voice)
        {
            self.sounds.play(channel::VOICE, Mount::Voice, voice, false);
        }
        self.vars.set_flag(SF_SYSTEMMENUDISABLE2, false);
        Ok(Flow::Next)
    }

    /// Sets a string onto a page and starts to show it.
    fn set_text(&mut self, id: usize, at: Location, voice: Option<i32>) -> Result<()> {
        let words = self.tokens(at)?;
        for token in &words {
            if let Token::Evaluate(Some(_)) = token {
                self.note("a line works out a value, which is not used");
            }
        }
        let mut text: Text = std::mem::take(&mut self.pages[id].text);
        let first = text.glyphs.len();
        let setting = self.setting(Kind::Dialogue, self.page_mode(id));
        let notes = setting.set(&words, &mut text)?;
        let named = !text.name.is_empty();
        let page = &mut self.pages[id];
        page.text = text;
        page.name_shown = named;
        page.advance = notes.advance;
        page.source = Some(at);
        page.voice = voice;
        page.play(first, notes.parallel);
        for tip in notes.tips {
            self.open_tip(tip.into());
        }
        Ok(())
    }

    /// Waits until the text was read, and takes it off the page.
    fn wait_for_reader(&mut self, keep: bool) -> Flow {
        let id = self.page();
        let phase = self.pages[id].phase();
        let (skip, skip_all) = (self.vars.flag(SF_MESSKIP), self.vars.flag(SF_MESALLSKIP));
        let advance = self.pages[id].advance;
        match phase {
            Phase::Initial | Phase::Showing => {
                if skip_all {
                    self.pages[id].typing.run.finish_in();
                } else if skip {
                    self.pages[id].typing.hurry = true;
                }
                return Flow::Retry;
            }
            Phase::Hiding => return Flow::Retry,
            Phase::Hidden => {
                self.log_page(id);
                self.vars.set_flag(SF_MESCLEAR0 + id, true);
                self.mark_read(id);
                return Flow::Next;
            }
            Phase::Shown => {}
        }
        if !matches!(advance, Advance::Auto | Advance::AutoWithVoice) {
            self.vars.set_flag(SF_SYSMENUDISABLE, false);
            if advance == Advance::Skip && !keep {
                self.log_page(id);
                return Flow::Next;
            }
            self.vars.set_flag(SF_SHOWWAITICON + id, true);
        }
        let skip_voice = self.config.skip_voice;
        if skip && !self.vars.flag(SF_UIHIDDEN) {
            self.pages[id].wait = 0.0;
            if skip_voice {
                self.sounds.stop(channel::VOICE, 0.0);
            }
        }
        let speaks = self.sounds.playing[channel::VOICE].is_some();
        if self.pages[id].wait > 0.0 || speaks && !skip {
            return Flow::Retry;
        }
        if skip_voice {
            self.sounds.stop(channel::VOICE, 0.0);
        }
        self.vars.set_flag(SF_CHAANIME + id, false);
        self.vars.set_flag(SF_SHOWWAITICON + id, false);
        self.vars.set_flag(SF_SYSMENUDISABLE, true);
        // Lines of a full page stay until one says to clear it.
        let stays = advance != Advance::WaitAndClear
            && !keep
            && self.vars[SW_MESMODE0 + STRIDE * id] == MODE_NVL;
        if stays || matches!(advance, Advance::WaitAndKeep | Advance::Auto) {
            if !stays {
                self.vars.set_flag(SF_MESCLEAR0 + id, true);
            }
            self.mark_read(id);
            self.log_page(id);
            return Flow::Block;
        }
        if skip_all {
            self.pages[id].typing.run.finish_out();
        } else {
            self.pages[id].typing.run.end();
        }
        Flow::Retry
    }

    fn message_window(&mut self) -> Result<Flow> {
        let kind = self.byte()?;
        let id = match kind {
            5..=7 => self.set_page()?,
            _ => self.page(),
        };
        let open = SF_MESWINDOW0OPENFL + id;
        let hidden = self.vars[SW_MESWINDOW0ALPHA + id] == 0;
        let page = &mut self.pages[id];
        match kind {
            // Close
            0 | 5 if !page.fade.is_out() => {
                page.fade.end();
                if kind == 5 {
                    page.text.name.clear();
                }
                self.vars.set_flag(open, false);
                return Ok(Flow::Block);
            }
            // Open
            1 | 6 if !page.fade.is_in() => {
                page.clear();
                page.fade.start();
                if hidden {
                    page.name_shown = false;
                }
                if kind == 1 {
                    self.vars.set_flag(SF_SYSTEMMENUDISABLE2, true);
                }
                self.vars.set_flag(open, true);
                return Ok(Flow::Block);
            }
            // Wait for either.
            2 | 3 => {
                let fading = page.fade.playing;
                self.vars.set_flag(SF_SYSTEMMENUDISABLE2, fading);
                return Ok(Flow::retry_if(fading));
            }
            // Close at once.
            4 => {
                page.fade.finish_out();
                page.clear();
                self.vars.set_flag(open, false);
            }
            7 => {
                page.fade.finish_out();
                page.text.name.clear();
                self.vars.set_flag(open, false);
                self.vars[SW_MESWINDOW0ALPHA + id] = 0;
            }
            _ => {}
        }
        Ok(Flow::Next)
    }

    fn choose(&mut self) -> Result<Flow> {
        match self.byte()? {
            0 => {
                self.ui.choice.show();
                let id = self.page();
                self.vars.set_flag(SF_CHAANIME + id, false);
                if self.vars[SW_AUTOSAVERESTART] == 2 {
                    self.vm.thread()[field::ADDRESS] += CHOICE_SAVE;
                    return Ok(Flow::Next);
                }
                self.keep_state();
                if !self.vars.flag(SF_SAVEDISABLE) {
                    self.quick_save();
                }
                self.vars[SW_AUTOSAVERESTART] = 0;
                self.vars.set_flag(SF_SYSMENUDISABLE, false);
            }
            1 => {
                let choice = &mut self.ui.choice;
                if choice.chosen.is_some() && choice.fade.open() {
                    choice.fade.hide();
                }
                if !choice.fade.hidden() {
                    return Ok(Flow::Retry);
                }
                return Ok(Flow::Block);
            }
            2 => {
                let target = self.arg()?;
                *self.vars.word(target)? = self.ui.choice.chosen.unwrap_or(0) as i32;
            }
            _ => {}
        }
        Ok(Flow::Next)
    }

    fn open_tip(&mut self, id: i32) {
        let Some(id) = usize::try_from(id).ok().filter(|id| *id < self.tips.len()) else {
            self.note(format!("tip {id} does not exist"));
            return;
        };
        let mut state = self.save.tip(id);
        if state.unlocked {
            return;
        }
        state.unlocked = true;
        self.save.set_tip(id, state);
        self.ui.tips.stale = true;
        if self.config.announce_tips {
            self.ui.notice.add(id);
        }
    }

    pub(super) fn message_instruction_of_game(&mut self, code: u8) -> Result<Flow> {
        match code {
            // Encyclopedia
            0x27 => {
                let tip = self.arg()?;
                self.open_tip(tip);
            }
            // NameID: names by number, which the lines of this game bring themselves.
            0x32 => match self.byte()? {
                0 => {
                    self.args::<3>()?;
                }
                1 => {
                    self.label()?;
                }
                _ => {}
            },
            // Tips
            0x33 => match self.byte()? {
                0 => {
                    let label = self.short()?;
                    let buffer = self.vm.thread()[field::BUFFER] as usize;
                    let script: &Script = self.here()?;
                    self.tips = tips::read(script, buffer, label.into())?;
                    ensure!(!self.tips.is_empty(), "no tips");
                }
                1 | 4 | 5 => self.ui.tips.stale = true,
                _ => {}
            },
            _ => return no_such(0x10, code),
        }
        Ok(Flow::Next)
    }
}
