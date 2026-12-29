// SPDX-License-Identifier: MPL-2.0
//! Never7win_3d.exe, Windows 2008 edition. Group 10 at 0x434b70.
mod album;
use super::{
    Args, Background, Character, Event, Machine, Position, Scripts, Stop, Transition, field,
};
use crate::profile::System;
use anyhow::{Context, Result, ensure};

impl Machine {
    pub(super) fn never7(
        &mut self,
        op: System,
        args: &Args,
        begin: &Position,
        scripts: &dyn Scripts,
    ) -> Result<Option<Stop>> {
        let state = &mut self.state;
        let wait = |state: &mut super::State| {
            state.run.at = begin.clone();
            Ok(Some(Stop::Delay(1)))
        };
        match op {
            // 0x414df0
            System::NewStory => {
                state.scene.background = Background::Fill(0);
                state.scene.characters.clear();
                state.scene.order.clear();
                state.scene.box_hidden = true;
                state.scene.perspective = 0;
                state.scene.music = None;
                state.scene.ambience = None;
                state.scene.effects.clear();
                state.flags.retain(|n| !matches!(n, 6 | 7 | 40..=56 | 600));
                state.memory[1264..1364].fill(0);
                self.events
                    .extend([Event::SoundStop, Event::MusicStop, Event::EffectStop]);
            }
            // 0x415ff0. Track one is data. The script skips another disc track at 20.
            System::CdMusic => {
                let id = args.value(0, state)?;
                ensure!((1..=98).contains(&id), "KID CD music number {id}");
                let track = id + 1 + i32::from(id >= 20);
                if state.scene.music != Some((track, 100)) {
                    state.scene.music = Some((track, 100));
                    self.events.push(Event::Music { track, volume: 100 });
                }
            }
            System::CdSound => {
                let name = args.name(0)?.to_owned();
                let looping = args.value(1, state)? == 0;
                state.scene.ambience = looping.then(|| (name.clone(), 100));
                self.events.push(Event::Sound {
                    name,
                    looping,
                    volume: 100,
                });
            }
            System::SoundWait => {
                if self.playing[0] {
                    return wait(state);
                }
            }
            System::ShowBox => state.scene.box_hidden = false,
            System::ClearBackground => {
                let stop = self.change(args, Some(0))?;
                self.state.scene.background = Background::Fill(0);
                self.clear_characters();
                return Ok(stop);
            }
            // 0x4174d0 and 0x4175c0: slots are zero and one, positions run right to left.
            System::MoveCharacter => {
                let slot = i32::from(args.value(0, state)? != 0);
                let position = args.value(1, state)?;
                if let Some(character) = state.scene.characters.get_mut(&slot) {
                    character.position = position;
                }
                return self.change(args, None);
            }
            System::CharacterPair => {
                let first = args.file(0, &state.run.script)?;
                let position = args.value(1, state)?;
                let second = args.file(2, &state.run.script)?;
                let _look = args.value(3, state)?;
                state.scene.characters.insert(
                    0,
                    Character {
                        file: first,
                        position,
                    },
                );
                state.scene.characters.insert(
                    1,
                    Character {
                        file: second,
                        position: 2 - position,
                    },
                );
                return self.change(args, None);
            }
            System::CalendarPage => {
                let name = args.file(0, &state.run.script)?;
                let file = name.strip_suffix(".cps").unwrap_or(&name).to_owned();
                self.progress.images.insert(file.to_ascii_lowercase());
                state.scene.background = Background::Image { file, view: None };
                state.scene.box_hidden = true;
                self.clear_characters();
                return Ok(Some(Stop::Scene {
                    transition: Transition::Fade,
                    ticks: None,
                }));
            }
            System::SystemData => {
                let code = args.value(0, state)?;
                self.review(code, true, scripts)?;
            }
            System::TitleMenu => {
                let code = args.value(0, state)?;
                self.never_title(code, scripts)?;
            }
            System::NeverSprite => {
                let code = args.value(0, state)?;
                self.never_sprite(code)?;
            }
            System::NeverCursor | System::PromptCursor => {
                let animate = args.value(0, state)? != 0;
                self.never_cursor(op == System::PromptCursor, animate)?;
            }
            System::NeverAlbum => {
                let code = args.value(0, state)?;
                self.never_album(code, scripts)?;
            }
            // 0x419db0 runs again after the two cursor threads have closed.
            System::Prompt => {
                let code = args.value(0, state)?;
                if state.memory[127] != 0 {
                    return wait(state);
                }
                if state.memory[129] != 0 {
                    self.drop_surface(36);
                    return Ok(Some(Stop::Delay(1)));
                }
                self.never_prompt(code, scripts)?;
                return wait(&mut self.state);
            }
            // 0x419390 / 0x419540. Script slots 13..15 own the new pictures.
            System::RestoreBackground => {
                if state.memory[55] != 0 {
                    let bg = state.scene.background.clone();
                    state.memory[8] = state.memory[13];
                    state.memory[13] = 0;
                    state.memory[7] = 0;
                    match bg {
                        Background::Image { file, .. } => {
                            self.load_picture(0, 1, &file, scripts)?
                        }
                        Background::Fill(_) => self.new_surface(0, 800, 600),
                    }
                    self.set_var(55, 0);
                    return Ok(Some(Stop::Delay(1)));
                }
            }
            System::RestoreCharacters => {
                for slot in 0..2 {
                    let id = 1 + slot;
                    if let Some(c) = self.state.scene.characters.get(&slot).cloned() {
                        self.load_picture(id, 0, &c.file, scripts)?;
                        self.set_var(14 + slot as usize, id);
                        self.set_var(65 + slot as usize, c.position);
                    } else {
                        self.set_var(65 + slot as usize, 255);
                    }
                }
            }
            System::NeverScreen => {
                let code = args.value(0, state)?;
                match code {
                    // 0x411750 and 0x412fc0. Each page holds five entries.
                    0 | 1 | 2 | 3 | 11 | 12 | 13 | 15 | 16 | 17 => {
                        self.never_page(code);
                    }
                    4 => {
                        let slot = state.memory[98].clamp(0, 99) as usize;
                        if self.slot_data(slot)?.is_some() {
                            self.restore_slot = Some(slot);
                        }
                    }
                    5 => {
                        let slot = state.memory[98].clamp(0, 99) as usize;
                        self.write_checkpoint(slot)?;
                    }
                    6 => {
                        if let Some((track, volume)) = state.scene.music {
                            self.events.push(Event::Music { track, volume });
                        }
                        return Ok(Some(Stop::Delay(1)));
                    }
                    10 => state.scene.box_hidden = false,
                    14 => {
                        state.memory[135] = i32::try_from(scripts.append_entries().len())?;
                        state.memory[136] = 0;
                    }
                    18 => {
                        if let Some(entry) =
                            scripts.append_entries().get(state.memory[136] as usize)
                        {
                            self.enter(entry, 0, scripts)?;
                            self.state.run.set(7, 1);
                        } else {
                            state.run.set(7, 0);
                        }
                    }
                    // 0x419050 case 9 selects the alternate credits caption.
                    9 => {
                        let surface =
                            state.native.surfaces.get_mut(&24).ok_or_else(|| {
                                anyhow::anyhow!("KID credits surface 24 is missing")
                            })?;
                        if let crate::surface::Cells::Rects(rects) = &mut surface.cells {
                            for rect in rects {
                                if rect[1] >= 1536 && rect[1] < 1584 {
                                    rect[1] += 240;
                                }
                            }
                        }
                    }
                    code => anyhow::bail!("KID Never7 screen 0x419050 command {code}"),
                }
            }
            System::Score => {
                let scores = [args.value(0, state)?, args.value(1, state)?];
                self.events.push(Event::Score(scores));
                return Ok(Some(Stop::Delay(90)));
            }
            // 0x4113e0 combines this run's unlocks with the preceding ones.
            System::SaveProgress => {
                for index in 0..111 {
                    let at = 600 + index;
                    state.memory[at] |= state.memory[1264 + index];
                    self.progress.kept.insert(at as i32, state.memory[at]);
                }
                for at in 200..211 {
                    self.progress.kept.insert(at, state.memory[at as usize]);
                }
            }
            System::ReadProgress => self.recall(),
            // The semantic player suspends until the video ends. Subsequent polls
            // observe the closed graph, exactly as 0x401690 does.
            System::MovieBefore => {
                let limit = args.value(0, state)?;
                // A completed movie has passed the last cue, even if skipped.
                state.run.set(
                    field::RESULT,
                    i32::from(state.native.program.movie_data[0] == 0 && limit > -100),
                );
            }
            System::MovieShow => {
                let show = args.value(0, state)? != 0;
                if !show {
                    self.events.push(Event::MovieClose);
                }
            }
            System::MovieClose => {
                state.native.program.movie_data[0] = 0;
                self.events.push(Event::MovieClose)
            }
            _ => return self.system(op, args, scripts),
        }
        Ok(None)
    }
}

impl Machine {
    fn never_page(&mut self, code: i32) {
        let (at, count) = if code <= 3 {
            (98, 100)
        } else if code <= 13 {
            (132, 69)
        } else {
            (136, self.var(135).clamp(0, 100))
        };
        if count == 0 {
            return;
        }
        let mut slot = self.var(at).clamp(0, count - 1);
        if matches!(code, 2 | 3 | 13 | 17) {
            let [x, y] = self.pointer;
            if (107..693).contains(&x) && (91..405).contains(&y) && (y - 91) % 64 < 58 {
                slot = slot / 5 * 5 + (y - 91) / 64;
            }
            let key = match (x, y, self.buttons & 256 != 0) {
                (48..=95, 96..=143, true) => 1,
                (48..=95, 160..=207, true) => 2,
                _ => self.buttons & 15,
            };
            slot = match key {
                4 => slot / 5 * 5 + (slot + 4) % 5,
                8 => slot / 5 * 5 + (slot + 1) % 5,
                1 | 2 => (slot + if key == 1 { -5 } else { 5 }).rem_euclid((count + 4) / 5 * 5),
                _ => slot,
            };
        }
        slot = slot.min(count - 1);
        self.set_var(at, slot);
        if at != 98 {
            self.set_var(134, slot % 5);
        }
    }

    // 0x418fa0 / 0x40f570
    fn never_title(&mut self, code: i32, scripts: &dyn Scripts) -> Result<()> {
        match code {
            0 => {
                self.load_picture(0, 3, "title1_bg.cps", scripts)?;
                self.load_picture(24, 3, "title1_menu2.cps", scripts)?;
                self.grid(24, 250, 48);
                for (at, v) in [
                    (0, 0),
                    (23, 0),
                    (8, self.var(13)),
                    (7, 0),
                    (13, 0),
                    (55, 1),
                    (56, 0),
                    (57, 8),
                    (58, 2),
                    (59, 0),
                ] {
                    self.set_var(at, v);
                }
            }
            1 => {
                let selected = self.var(0);
                let run = &mut self.state.run;
                if selected == 0 {
                    run.set(0, 0);
                } else {
                    run.set(34, 140);
                    run.set(32, 76 << 16);
                    run.set(33, (216 + 48 * selected.clamp(1, 6)) << 16);
                    run.set(35, 0x180000 + selected.clamp(1, 6) - 1);
                    run.set(0, 0x20008000);
                }
            }
            2 => {
                let [x, y] = self.pointer;
                let mut row = if (76..326).contains(&x) && (264..552).contains(&y) {
                    1 + (y - 264) / 48
                } else if y == 2000 {
                    self.var(0)
                } else {
                    0
                };
                if self.buttons & 4 != 0 {
                    row = if row <= 1 { 6 } else { row - 1 };
                }
                if self.buttons & 8 != 0 {
                    row = if row >= 6 { 1 } else { row + 1 };
                }
                self.set_var(0, row);
            }
            _ => {}
        }
        Ok(())
    }

    // 0x418550 creates a temporary sprite and hands it to the permanent
    // background or character thread. Positions are signed 16.16 values.
    fn never_sprite(&mut self, code: i32) -> Result<()> {
        match code {
            0 | 2 | 3 => {
                let bg = code == 0;
                let id = self.var(if bg { 7 } else { 12 + code as usize });
                let pos = self.var(if bg { 59 } else { 63 + code as usize });
                if !bg && pos == 255 {
                    return Ok(());
                }
                let s = self
                    .state
                    .native
                    .surfaces
                    .get(&id)
                    .context("KID missing display surface")?;
                let (x, y, z) = if bg {
                    (
                        if pos & 1 != 0 { 800 - s.width } else { 0 },
                        if pos & 2 != 0 { 600 - s.height } else { 0 },
                        200,
                    )
                } else {
                    (
                        600 - pos.clamp(0, 2) * 200 - s.width / 2,
                        600 - s.height,
                        if code == 2 { 122 } else { 102 },
                    )
                };
                for (at, v) in [(32, x << 16), (33, y << 16), (34, z), (35, id << 16)] {
                    self.state.run.set(at, v);
                }
            }
            1 | 4 | 5 => {
                let bg = code == 1;
                let index = if bg { 67 } else { 64 + code as usize };
                let visible = bg || self.var(index - 3) != 255;
                let run = &self.state.run;
                let (x, y, cell) = (run.field(32), run.field(33), run.field(35));
                let sprite = self.thread_in(index)?;
                sprite.set(
                    0,
                    if !visible {
                        0
                    } else if bg {
                        0x20000000
                    } else {
                        0x20008000
                    },
                );
                if visible {
                    for (at, v) in [(32, x), (91, x), (33, y), (35, cell)] {
                        sprite.set(at, v);
                    }
                }
                self.state.run.set(0, 0);
                if bg {
                    self.set_var(55, 0);
                    for at in 68..=69 {
                        self.thread_in(at)?.set(0, 0);
                        self.set_var(at + 9, 0);
                    }
                } else {
                    self.set_var(index + 9, i32::from(visible));
                    self.set_var(76, 0);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn never_prompt(&mut self, code: i32, scripts: &dyn Scripts) -> Result<()> {
        ensure!((0..=6).contains(&code), "KID prompt {code}");
        let rows = if code == 1 { 4 } else { 3 };
        self.load_picture(35, 3, &format!("sel{rows}l.cps"), scripts)?;
        let top = 282 - 15 * rows;
        self.state.native.program.prompt_lines = (rows - 2) as usize;
        self.set_var(127, 1);
        self.set_var(128, 2);
        self.set_var(130, 0);
        for row in 0..=rows {
            let thread = self.thread_in(120 + row as usize)?;
            thread.set(0, 0x20008000);
            thread.set(32, if row == 0 { 24 } else { 40 } << 16);
            thread.set(
                33,
                (if row == 0 {
                    top
                } else {
                    top + 16 + 30 * (row - 1)
                }) << 16,
            );
        }
        for (at, x) in [(125, 800), (126, -30)] {
            let thread = self.thread_in(at)?;
            for (index, v) in [
                (32, x << 16),
                (33, 0),
                (85, x << 16),
                (86, 0),
                (87, 1),
                (35, 0x80000),
                (0, 0x30008000),
            ] {
                thread.set(index, v);
            }
        }
        Ok(())
    }

    // 0x418910 and 0x41a000 use the same two moving cursor sprites.
    fn never_cursor(&mut self, prompt: bool, animate: bool) -> Result<()> {
        let (window, first, row, prior, active) = if prompt {
            (120, 125, 129, 130, 127)
        } else {
            (79, 84, 0, 23, 0)
        };
        if animate {
            for at in [first, first + 1] {
                let t = self.thread_in(at)?;
                let dx = (t.field(85) as f64 - t.field(32) as f64) / 65536.;
                let dy = (t.field(86) as f64 - t.field(33) as f64) / 65536.;
                let distance = dx.hypot(dy);
                if distance == 0. && t.field(87) == 0 {
                    t.set(0, 0);
                    continue;
                }
                let speed = if distance > 180. {
                    30.
                } else if distance > 80. {
                    20.
                } else {
                    10.
                };
                if distance < 16. {
                    t.set(32, t.field(85));
                    t.set(33, t.field(86));
                } else {
                    t.set(
                        32,
                        t.field(32)
                            .saturating_add((65536. * speed * dx / distance) as i32),
                    );
                    t.set(
                        33,
                        t.field(33)
                            .saturating_add((65536. * speed * dy / distance) as i32),
                    );
                }
            }
            return Ok(());
        }
        let count = if prompt {
            self.var(128)
        } else {
            self.state
                .choice
                .as_ref()
                .map_or(0, |c| c.options.iter().filter(|o| o.1).count() as i32)
        }
        .clamp(1, 4);
        let mut selected = self.var(row).clamp(0, count);
        let start = window
            + if prompt {
                self.state.native.program.prompt_lines
            } else {
                0
            };
        for i in 1..=count {
            let t = self.thread_in(start + i as usize)?;
            let y = t.field(33) >> 16;
            if (y..y + 30).contains(&self.pointer[1]) {
                selected = i;
            }
        }
        if self.buttons & 4 != 0 {
            selected = if selected <= 1 { count } else { selected - 1 };
        }
        if self.buttons & 8 != 0 {
            selected = if selected >= count { 1 } else { selected + 1 };
        }
        self.set_var(row, selected);
        let confirm = selected != 0 && self.buttons & 0x100 != 0;
        if confirm || self.var(prior) != selected {
            let y = if selected == 0 {
                570
            } else {
                self.thread_in(start + selected as usize)?.field(33) >> 16
            };
            for (at, x) in [(first, 800), (first + 1, -30)] {
                let t = self.thread_in(at)?;
                let x = if confirm || selected == 0 {
                    x
                } else if at == first {
                    740
                } else {
                    30
                };
                t.set(85, x << 16);
                t.set(86, (if confirm { 570 } else { y }) << 16);
                if confirm {
                    t.set(87, 0);
                }
            }
            if confirm {
                for at in window..first {
                    self.thread_in(at)?.set(0, 0);
                }
                if prompt {
                    self.set_var(active, 0);
                }
            }
            self.set_var(prior, selected);
        }
        Ok(())
    }
}
