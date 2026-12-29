// SPDX-License-Identifier: MPL-2.0
//! Thread-driven menu surfaces in the Windows releases.
use super::{Machine, Scripts, field, var};
use anyhow::{Context, Result, ensure};

// 0x44b2a0
const CHIPS: &[[i32; 4]] = &[
    [0, 0, 32, 32],
    [32, 0, 32, 32],
    [64, 0, 32, 32],
    [96, 0, 32, 32],
    [128, 0, 32, 32],
    [160, 0, 32, 32],
    [0, 32, 16, 16],
    [16, 32, 16, 16],
    [32, 32, 16, 16],
    [48, 32, 16, 16],
    [64, 32, 16, 16],
    [80, 32, 16, 16],
    [0, 48, 16, 16],
    [16, 48, 16, 16],
    [32, 48, 16, 16],
    [48, 48, 16, 16],
    [64, 48, 16, 16],
    [80, 48, 16, 16],
    [96, 32, 8, 16],
    [104, 32, 8, 16],
    [112, 32, 8, 16],
    [120, 32, 8, 16],
    [128, 32, 8, 16],
    [96, 48, 8, 16],
    [104, 48, 8, 16],
    [112, 48, 8, 16],
    [120, 48, 8, 16],
    [128, 48, 8, 16],
    [136, 32, 8, 16],
    [136, 48, 8, 16],
    [144, 32, 8, 16],
    [192, 0, 48, 72],
];
// 0x44b4a0
const SAVE: &[[i32; 4]] = &[
    [0, 0, 302, 196],
    [148, 358, 34, 34],
    [118, 363, 13, 12],
    [131, 363, 13, 12],
    [189, 287, 34, 34],
    [245, 287, 34, 34],
    [30, 361, 88, 24],
    [182, 361, 88, 24],
    [6, 202, 256, 32],
    [6, 250, 256, 32],
    [6, 326, 288, 32],
    [22, 288, 32, 32],
    [78, 288, 32, 32],
    [134, 288, 32, 32],
    [190, 288, 32, 32],
    [246, 288, 32, 32],
];
// 0x44b5a0
const LOAD: &[[i32; 4]] = &[
    [0, 0, 302, 196],
    [118, 361, 29, 2],
    [118, 363, 13, 12],
    [131, 363, 13, 12],
    [96, 196, 32, 32],
    [128, 196, 32, 32],
    [30, 361, 88, 24],
    [182, 361, 88, 24],
    [6, 234, 256, 48],
    [6, 326, 288, 32],
];
// 0x449648
const OPTIONS: &[[i32; 4]] = &[
    [0, 0, 24, 16],
    [24, 0, 32, 16],
    [0, 16, 24, 16],
    [24, 16, 32, 16],
    [0, 32, 24, 16],
    [24, 32, 32, 16],
    [0, 48, 24, 16],
    [24, 48, 32, 16],
    [0, 64, 24, 16],
    [24, 64, 32, 16],
    [0, 80, 24, 16],
    [24, 80, 32, 16],
    [0, 96, 24, 16],
    [24, 96, 32, 16],
    [56, 0, 16, 20],
    [72, 0, 16, 20],
    [87, 0, 16, 20],
    [104, 0, 16, 20],
    [56, 20, 76, 20],
    [132, 20, 56, 20],
    [56, 40, 36, 20],
    [92, 40, 52, 20],
    [56, 60, 36, 20],
    [92, 60, 52, 20],
    [56, 80, 16, 20],
    [72, 80, 16, 20],
    [88, 80, 16, 20],
    [104, 80, 16, 20],
    [56, 100, 16, 20],
    [72, 100, 16, 20],
    [88, 100, 16, 20],
    [104, 100, 16, 20],
    [56, 120, 16, 20],
    [72, 120, 16, 20],
    [88, 120, 16, 20],
    [104, 120, 16, 20],
    [56, 140, 16, 20],
    [72, 140, 16, 20],
    [88, 140, 16, 20],
    [104, 140, 16, 20],
    [188, 0, 24, 24],
    [188, 24, 24, 24],
    [188, 48, 24, 24],
    [210, 92, 268, 92],
    [210, 128, 268, 128],
    [210, 164, 268, 164],
    [210, 200, 268, 200],
    [210, 236, 268, 236],
    [210, 272, 268, 272],
    [210, 308, 268, 308],
    [576, 92, 608, 92],
    [639, 92, 669, 92],
    [525, 129, 677, 129],
    [543, 164, 662, 164],
    [544, 201, 662, 201],
    [568, 236, 599, 236],
    [629, 236, 660, 236],
    [569, 309, 600, 309],
    [630, 309, 661, 309],
    [569, 345, 600, 345],
    [630, 345, 661, 345],
    [569, 381, 600, 381],
    [630, 381, 661, 381],
];
// 0x449618
const PREVIEW: &[[i32; 4]] = &[[0, 120, 800, 184], [0, 304, 800, 184], [0, 0, 720, 120]];

impl Machine {
    // 0x420e50 follows the longer axis in whole-pixel steps. Each point
    // emits four child threads without changing the caller's result.
    pub(super) fn choice_sparks(
        &mut self,
        group: i32,
        slot: i32,
        block: u32,
        scripts: &dyn Scripts,
    ) -> Result<()> {
        let cursor = self.thread_in(31)?;
        let (x, y) = (cursor.field(99), cursor.field(100));
        let (dx, dy) = (
            cursor.field(32) as i64 - x as i64,
            cursor.field(33) as i64 - y as i64,
        );
        let steps = (dx.abs().max(dy.abs()) >> 16).max(1);
        let result = self.state.run.field(7);
        for i in 0..steps {
            for (ox, oy) in [(2, 2), (2, 11), (33, 2), (33, 11)] {
                self.start_thread(group, slot, block, scripts)?;
                let child = self.state.others.last_mut().unwrap();
                child.set(32, (x as i64 + dx * i / steps + (ox << 16)) as i32);
                child.set(33, (y as i64 + dy * i / steps + (oy << 16)) as i32);
                child.set(35, 0x3f000a + 17);
            }
        }
        self.state.run.set(7, result);
        Ok(())
    }

    pub(crate) fn review_start(&self) -> Option<usize> {
        self.state.native.program.review
    }

    // 0x421c60 / 0x418f60. The host typesets log lines with the current font.
    pub(in crate::machine) fn review(
        &mut self,
        code: i32,
        never: bool,
        scripts: &dyn Scripts,
    ) -> Result<()> {
        let (at, bg, icon, name, key, size) = if never {
            (94, 28, 30, "review1.cps", "meskey.cps", 30)
        } else {
            (38, 72, 95, "read_bg0.cps", "rd_icon.cps", 32)
        };
        let end = self.log.len().saturating_sub(16) as i32;
        match code {
            0 => {
                self.load_picture(bg, 3, name, scripts)?;
                self.new_surface(bg + 1, 720, 512);
                self.load_picture(icon, 3, key, scripts)?;
                self.grid(icon, size, size);
                self.set_var(at, self.log.len() as i32);
                self.set_var(at + 1, end);
                self.state.native.program.review_row = 0;
            }
            1 => self.state.native.program.review = Some(self.var(at + 1).clamp(0, end) as usize),
            2 => {
                for id in [bg, bg + 1, icon] {
                    self.drop_surface(id);
                }
                self.state.native.program.review = None;
            }
            10 if !never => {
                let row = self.state.native.program.review_row;
                self.state.run.set(32, 0);
                self.state.run.set(33, (62 + 32 * row) << 16);
                self.state.run.set(35, 0x5f0001);
                self.state.native.program.review_row = (row + 1) % 16;
            }
            100 if !never => {
                let delta = match self.keys.repeat & 15 {
                    4 => -1,
                    8 => 1,
                    1 => -16,
                    2 => 16,
                    _ => 0,
                };
                let first = self.var(at + 1).saturating_add(delta).clamp(0, end);
                self.set_var(at + 1, first);
                self.state.native.program.review = Some(first as usize);
            }
            _ => {}
        }
        Ok(())
    }

    // 0x421d40. 0x418800 uses the same grid for save and load.
    pub(super) fn save_screen(&mut self, code: i32, scripts: &dyn Scripts) -> Result<()> {
        match code {
            0 | 6 => {
                self.state.native.program.load_menu = code == 6;
                let (bg, popup, cells) = if code == 0 {
                    ("save_bg.cps", "save_popup.cps", SAVE)
                } else {
                    ("load_bg.cps", "load_popup.cps", LOAD)
                };
                for (id, file) in [
                    (40, "messwin03.cps"),
                    (92, bg),
                    (98, popup),
                    (94, "syschip.cps"),
                    (95, "sysicon.cps"),
                ] {
                    self.load_picture(id, 3, file, scripts)?;
                }
                self.rect_cells(98, cells);
                self.rect_cells(94, CHIPS);
                self.grid(95, 20, 20);
                self.new_surface(93, 720, 360);
                self.new_surface(97, 720, 150);
                self.new_surface(96, 416, 288);
                self.rect_cells(96, &[[0, 0, 416, 144], [0, 144, 416, 144]]);
            }
            1 => {
                let alpha = self.state.run.field(36).clamp(0, 255);
                let full = [0, 3, 2, 0, 2, 1, 0, 0, 0, 0];
                for (i, mode) in full.into_iter().enumerate() {
                    let flags = match alpha {
                        0 => 0,
                        255 if i == 3 => 0x20008000,
                        255 => 0x20000000 | (mode << 16),
                        _ => match i {
                            1 | 2 | 4 => 0x20030000,
                            3 => 0x20004000,
                            _ => 0x20010000,
                        },
                    };
                    let param = match i {
                        1 => alpha.min(self.var(var::BOX_ALPHA)),
                        5 => (alpha + 1) / 2,
                        _ => alpha,
                    };
                    self.set_field_of(100 + i, field::FLAGS, flags)?;
                    self.set_field_of(100 + i, 36, param)?;
                }
                let style = self.var(590);
                if alpha == 0 && (0..=2).contains(&style) {
                    self.load_picture(40, 3, &format!("messwin0{style}.cps"), scripts)?;
                }
            }
            2 => {
                let [x, y] = self.pointer;
                let mut slot = self.state.native.program.save_slot as i32;
                let hit = (40..760).contains(&x) && (46..406).contains(&y);
                if hit {
                    slot = (y - 46) / 72 * 15 + (x - 40) / 48;
                } else if x == 2000 {
                    let step = match self.keys.repeat & 15 {
                        1 => -1,
                        2 => 1,
                        4 => -15,
                        8 => 15,
                        _ => 0,
                    };
                    slot = (slot + step).rem_euclid(75);
                }
                self.state.native.program.save_slot = slot as usize;
                self.set_var(86, if hit || x == 2000 { 100 + slot } else { 0 });
                self.set_field_of(105, 32, (40 + slot % 15 * 48) << 16)?;
                self.set_field_of(105, 33, (46 + slot / 15 * 72) << 16)?;
                // Slot 70 onwards belongs to the automatic saves.
                let result = if self.buttons & 32 != 0 {
                    2
                } else if self.buttons & 0x110 != 0
                    && (hit || x == 2000)
                    && if self.state.native.program.load_menu {
                        self.slot_data(slot as usize)?.is_some()
                    } else {
                        slot < 70 && self.checkpoint.is_some()
                    }
                {
                    1
                } else {
                    0
                };
                self.state.run.set(7, result);
            }
            // 0x41a9b0 and 0x41b5f0 share the popup and cursor threads.
            3 | 7 | 19 => {
                if code == 19 {
                    self.state.native.program.save_slot = self.var(50).clamp(0, 74) as usize;
                }
                self.state.native.program.confirmation = 1;
                for index in 112..=118 {
                    if self.var(index) == 0 {
                        continue;
                    }
                    self.set_field_of(
                        index,
                        0,
                        match index {
                            112 | 117 => 0x20020000,
                            114 if code == 7 => 0,
                            _ => 0x20008000,
                        },
                    )?;
                }
                if self.var(112) != 0 {
                    self.set_field_of(112, 32, 255 << 16)?;
                    self.set_field_of(112, 33, 234 << 16)?;
                }
                if code == 19 {
                    self.state
                        .run
                        .set(7, self.state.native.program.save_slot as i32);
                }
            }
            4 | 8 | 12 | 23 => {
                let mut choice = self.state.native.program.confirmation;
                let [x, y] = self.pointer;
                if x == 2000 {
                    if self.buttons & 3 != 0 {
                        choice = if choice == 1 { 2 } else { 1 };
                    }
                } else {
                    choice = match (x, y) {
                        (279..=366, 367..=390) => 1,
                        (431..=518, 367..=390) => 2,
                        _ => 0,
                    };
                }
                self.state.native.program.confirmation = choice;
                let index = if code < 12 { 116 } else { 137 };
                if self.var(index) != 0 {
                    self.set_field_of(index, 0, if choice != 0 { 0x20020000 } else { 0 })?;
                    self.set_field_of(index, 32, (if choice == 1 { 279 } else { 431 }) << 16)?;
                    self.set_field_of(index, 33, 367 << 16)?;
                }
                let result = if self.buttons & 0x220 != 0 {
                    2
                } else if self.buttons & 0x100 != 0 {
                    choice
                } else {
                    0
                };
                if result != 0 {
                    let range = if code < 12 { 112..=118 } else { 135..=137 };
                    for at in range {
                        if self.var(at) != 0 {
                            self.set_field_of(at, 0, 0)?;
                        }
                    }
                }
                self.state.run.set(7, result);
            }
            5 | 16 => {
                let slot = if code == 5 {
                    self.state.native.program.save_slot
                } else {
                    self.var(50).clamp(0, 74) as usize
                };
                self.write_checkpoint(slot)?;
            }
            9 | 18 => {
                self.restore_slot = Some(if code == 9 {
                    self.state.native.program.save_slot
                } else {
                    self.var(50).clamp(0, 74) as usize
                });
            }
            10 => {
                let track = self.state.native.program.music;
                if (0..255).contains(&track) {
                    self.play_music(track);
                }
            }
            11 | 13 | 22 => {
                self.load_picture(
                    100,
                    3,
                    if code == 22 {
                        "syssv_popup.cps"
                    } else {
                        "etc_popup.cps"
                    },
                    scripts,
                )?;
                self.rect_cells(100, if code == 22 { SYSTEM_SAVE } else { ETC });
                self.state.native.program.confirmation = 1;
                self.set_field_of(135, 0, 0x20020000)?;
                self.set_field_of(136, 0, 0x20008000)?;
            }
            // Automatic saves rotate from 70 to 74.
            14 => {
                for slot in 70..75 {
                    if let Some(store) = &self.native_store {
                        store.write(&self.slot_name(slot), &[])?;
                    }
                }
            }
            15 => {
                for slot in (70..74).rev() {
                    let data = self.slot_data(slot)?.unwrap_or_default();
                    if let Some(store) = &self.native_store {
                        store.write(&self.slot_name(slot + 1), &data)?;
                    }
                }
                self.write_checkpoint(70)?;
            }
            17 | 20 => {
                let slot = if code == 17 {
                    self.var(50).clamp(0, 74) as usize
                } else {
                    self.state.native.program.save_slot
                };
                self.state
                    .run
                    .set(7, i32::from(self.slot_data(slot)?.is_some()));
            }
            21 => {
                for id in 92..=98 {
                    self.drop_surface(id);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl Machine {
    // 0x4108a0 draws only fields enabled by the debug display setting.
    pub(super) fn extra_overlay(&mut self) {
        let mask = self.var(301);
        let mut lines = Vec::new();
        if mask & 1 != 0 {
            lines.push(self.state.run.at.script.clone());
        }
        if mask & 2 != 0 {
            lines.push(format!("{} ({:6})", self.var(var::SCENE), self.var(551)));
        }
        if mask & 8 != 0 {
            lines.push(format!(
                "{:02} {:02} {:02}",
                self.var(1206),
                self.var(1207),
                self.var(1208)
            ));
        }
        if mask & 4 != 0 {
            lines.push(format!("{}", self.progress.images.len()));
        }
        self.state.native.program.extra = lines;
    }

    pub(crate) fn screen_text(&self) -> Vec<(i32, i32, String)> {
        let program = &self.state.native.program;
        let mut lines: Vec<_> = program
            .extra
            .iter()
            .enumerate()
            .map(|(i, line)| (0, i as i32 * 24, line.clone()))
            .collect();
        if !program.credits.is_empty() {
            let pixels = self.credit_pixels();
            for (index, (line, center)) in program.credits.iter().enumerate() {
                let y = 600 + 45 * index as i32 - pixels;
                if (-30..600).contains(&y) {
                    let x = if *center {
                        200 - 5 * line.chars().count() as i32
                    } else {
                        40
                    };
                    lines.push((x, y, line.clone()));
                }
            }
        }
        lines
    }

    fn credit_pixels(&self) -> i32 {
        let p = &self.state.native.program;
        let ms = match p.music {
            31 => 297000,
            16 => 214000,
            _ => 205000,
        };
        (self
            .now
            .saturating_sub(p.credit_start)
            .saturating_mul(45 * p.credits.len() as u64 + 225)
            / ms)
            .min(i32::MAX as u64) as i32
    }
    pub(super) fn credits(&mut self, code: i32, scripts: &dyn Scripts) -> Result<bool> {
        match code {
            0 => {
                let rows = scripts.credit_rows(self.var(89) as usize, self.encoding)?;
                let p = &mut self.state.native.program;
                p.credit_start = self.now;
                p.credit_fade = 0;
                p.credits = rows;
                self.new_surface(91, 800, 600);
                self.grid(91, 800, 30);
            }
            1 => {
                let p = &self.state.native.program;
                let more = !p.credits.is_empty()
                    && self.credit_pixels() < 45 * p.credits.len() as i32 + 255;
                self.state.run.set(7, i32::from(more));
            }
            2 => {
                let parent = self.state.run.field(7).wrapping_neg();
                let index = self.state.other(parent)?.field(85);
                self.state
                    .native
                    .program
                    .credit_threads
                    .insert(index, self.state.run.id);
            }
            3 => {
                let p = &mut self.state.native.program;
                let tick = p.credit_fade;
                p.credit_fade += 1;
                let threads = p.credit_threads.clone();
                if tick >= 47 {
                    p.credits.clear();
                }
                for (index, id) in threads {
                    let alpha = match index {
                        0 if tick >= 32 => 768 - tick * 16,
                        1 if tick <= 16 => tick * 16,
                        1 => 512 - tick * 16,
                        2.. => 256 - tick * 16,
                        _ => continue,
                    };
                    let thread = self.state.other(id)?;
                    thread.set(
                        0,
                        if alpha <= 0 {
                            0
                        } else if alpha >= 255 {
                            0x20000000
                        } else {
                            0x20010000
                        },
                    );
                    thread.set(36, alpha.clamp(0, 255));
                }
                return Ok(tick < 47);
            }
            _ => {}
        }
        Ok(false)
    }

    // 0x411cb0, 0x411db0 and 0x411d90.
    pub(super) fn options(&mut self, code: i32, scripts: &dyn Scripts) -> Result<()> {
        match code {
            0 => {
                self.load_picture(92, 3, "op_bg.cps", scripts)?;
                self.load_picture(93, 3, "op_menu.cps", scripts)?;
                self.rect_cells(93, OPTIONS);
                self.new_surface(97, 800, 488);
                self.rect_cells(97, PREVIEW);
                self.set_var(98, 0);
                self.set_var(99, 0);
                let speed = self.var(307).wrapping_sub(10);
                self.set_var(96, speed);
                self.set_var(97, speed);
                self.set_var(95, speed.wrapping_add(2048) << 21);
                self.state.native.program.option_row = 1;
            }
            1 => {
                let mut row = self.state.native.program.option_row;
                match self.keys.repeat & 15 {
                    4 => row = (row + 13).rem_euclid(15) + 1,
                    8 => row = row.rem_euclid(15) + 1,
                    _ => {}
                }
                self.state.native.program.option_row = row;
                let step = if self.keys.repeat & 1 != 0 {
                    -1
                } else if self.keys.repeat & 2 != 0 {
                    1
                } else {
                    0
                };
                if step != 0 {
                    match row {
                        1..=7 => self.set_flag(511 + row, !self.flag(511 + row)),
                        8 => self.set_var(302, self.var(302).wrapping_add(step).rem_euclid(4)),
                        9..=11 => self.set_var(300, self.var(300) ^ (1 << (row - 9))),
                        12..=15 => {
                            let (at, values): (usize, &[i32]) = if row == 12 {
                                (303, &[103, 154, 205, 255])
                            } else {
                                (361 + row as usize, &[0, 85, 90, 95, 100])
                            };
                            let current =
                                values.iter().position(|v| *v == self.var(at)).unwrap_or(0) as i32;
                            let value =
                                values[(current + step).rem_euclid(values.len() as i32) as usize];
                            self.set_var(at, value);
                            if at == 374 && self.state.native.program.music >= 0 {
                                self.announce_music(self.state.native.program.music);
                            }
                        }
                        _ => {}
                    }
                }
            }
            2 => {
                for id in [92, 93, 97] {
                    self.drop_surface(id);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

// 0x44b690
const ETC: &[[i32; 4]] = &[
    [0, 0, 302, 196],
    [30, 361, 88, 24],
    [182, 361, 88, 24],
    [6, 280, 288, 64],
];

// 0x44b6d0
const SYSTEM_SAVE: &[[i32; 4]] = &[
    [0, 0, 302, 196],
    [30, 361, 88, 24],
    [182, 361, 88, 24],
    [6, 280, 288, 64],
];

impl Machine {
    // Keep these separate from both the semantic player's slots and the
    // original installation. Saves are scoped to the client's save mount.
    fn slot_name(&self, slot: usize) -> String {
        format!("{}-program-{slot:02}.sav", self.profile.name)
    }
    pub(in crate::machine) fn slot_data(&self, slot: usize) -> Result<Option<Vec<u8>>> {
        ensure!(slot < 100, "KID save slot {slot}");
        let Some(store) = &self.native_store else {
            return Ok(None);
        };
        Ok(store
            .read(&self.slot_name(slot))?
            .filter(|data| !data.is_empty()))
    }
    pub(in crate::machine) fn write_checkpoint(&self, slot: usize) -> Result<()> {
        ensure!(slot < 100, "KID save slot {slot}");
        let store = self
            .native_store
            .as_ref()
            .context("KID save storage unavailable")?;
        let data = self
            .checkpoint
            .as_ref()
            .context("KID has no dialogue checkpoint")?;
        store.write(&self.slot_name(slot), data)
    }
    pub(crate) fn restore_checkpoint(&mut self, slot: usize, scripts: &dyn Scripts) -> Result<()> {
        let data = self.slot_data(slot)?.context("KID save slot empty")?;
        self.load(&data, scripts)?;
        self.checkpoint = Some(data);
        Ok(())
    }
}

impl Machine {
    fn screen_sprite(&mut self, index: i32, fields: &[(i32, i32)]) -> Result<()> {
        let Some(&handle) = self.state.native.program.screen_threads.get(&index) else {
            return Ok(());
        };
        let thread = self.state.other(handle.wrapping_neg())?;
        for &(field, value) in fields {
            thread.set(field, value);
        }
        Ok(())
    }
    // 0x423d00. Screens share the thread registry at 0x7fdd60.
    pub(super) fn extra_screen(
        &mut self,
        code: i32,
        parameter: i32,
        scripts: &dyn Scripts,
    ) -> Result<()> {
        match code {
            1 | 201 => {
                let id = self.state.run.id.wrapping_neg();
                self.state
                    .native
                    .program
                    .screen_threads
                    .insert(parameter, id);
            }
            0 | 100 | 500 | 800 | 900 | 1000 | 1010 | 1100 | 1110 | 1200 => {
                let p = &mut self.state.native.program;
                p.menu_index = 0;
                let (files, surfaces, grids): (
                    &[(i32, &str)],
                    &[(i32, i32, i32)],
                    &[(i32, i32, i32)],
                ) = match code {
                    // 0x405ba0, 0x407a60
                    0 => (
                        &[(95, "udlr_cur.cps")],
                        &[(98, 800, 600), (93, 800, 600), (97, 800, 600)],
                        &[(93, 146, 111), (95, 16, 16)],
                    ),
                    100 => (
                        &[(87, "album_bg.cps"), (89, "album_menu.cps")],
                        &[(98, 800, 600), (97, 800, 600)],
                        &[(89, 153, 168)],
                    ),
                    // 0x408170, 0x4088d0, 0x409330
                    500 => (
                        &[(92, "scut_bg.cps"), (95, "scut_menu.cps")],
                        &[(93, 720, 360), (97, 800, 150), (96, 416, 288)],
                        &[(95, 224, 24)],
                    ),
                    800 => (
                        &[
                            (92, "music_bg.cps"),
                            (89, "music_popup.cps"),
                            (93, "udlr_cur.cps"),
                        ],
                        &[(97, 800, 150), (87, 800, 256), (88, 800, 150)],
                        &[(93, 16, 16)],
                    ),
                    900 => (
                        &[
                            (92, "append.cps"),
                            (98, "scut_popup.cps"),
                            (95, "append_menu.cps"),
                        ],
                        &[(93, 720, 360), (97, 800, 260), (96, 416, 288)],
                        &[(95, 168, 28)],
                    ),
                    // 0x40abe0, 0x40b5f0
                    1000 => (
                        &[(87, "sysvoice_bg.cps"), (89, "sysvoice_menu.cps")],
                        &[(98, 800, 600), (93, 720, 360), (97, 800, 150)],
                        &[(89, 204, 168)],
                    ),
                    1010 => (
                        &[(94, "sysvoice_cur.cps"), (95, "udlr_cur.cps")],
                        &[(97, 800, 600)],
                        &[(95, 16, 16)],
                    ),
                    // 0x409750, 0x409ec0, 0x40c450
                    1100 => (
                        &[(87, "saver_bg.cps")],
                        &[(98, 800, 600), (93, 800, 600), (97, 800, 150)],
                        &[],
                    ),
                    1110 => (&[], &[(98, 800, 600), (93, 800, 600)], &[]),
                    _ => (
                        &[
                            (87, "clist_bg.cps"),
                            (89, "clist_menu1.cps"),
                            (90, "clist_menu2.cps"),
                            (95, "udlr_cur.cps"),
                        ],
                        &[(97, 700, 600)],
                        &[(95, 16, 16)],
                    ),
                };
                if matches!(code, 100 | 500 | 800 | 900 | 1000 | 1100) {
                    self.load_picture(40, 3, "messwin03.cps", scripts)?;
                }
                for &(id, file) in files {
                    self.load_picture(id, 3, file, scripts)?;
                }
                for &(id, w, h) in surfaces {
                    self.new_surface(id, w, h);
                }
                for &(id, w, h) in grids {
                    self.grid(id, w, h);
                }
                if matches!(code, 500 | 900) {
                    self.rect_cells(96, &[[0, 0, 416, 144], [0, 144, 416, 144]]);
                }
                if code == 800 {
                    for flag in 34..=36 {
                        self.set_flag(flag, false);
                    }
                }
            }
            // 0x405f30 and 0x408240
            3 | 503 | 903 | 803 | 1103 | 1113 | 1013 | 1203 => {
                let (first, count, columns, left, top, dx, dy, surface) = match code {
                    3 => (3, 20, 5, 25, 100, 150, 120, 93),
                    503 => (4, 32, 3, 32, 50, 256, 32, 95),
                    903 => (2, 19, 3, 100, 80, 200, 32, 95),
                    803 => (6, 1, 1, 0, 141, 0, 32, 89),
                    1013 | 1203 => (7, 0, 1, 0, 0, 0, 0, 95),
                    _ => (3, 20, 5, 25, 100, 150, 120, 93),
                };
                for i in 0..count {
                    let (col, row, cell) = match code {
                        503 => (i / 11, i % 11, 2 * i + 1),
                        903 => (i / 7, i % 7, 2 * i),
                        _ => (i % columns, i / columns, i),
                    };
                    self.screen_sprite(
                        first + i,
                        &[
                            (32, (left + col * dx) << 16),
                            (33, (top + row * dy) << 16),
                            (35, (surface << 16) + cell),
                        ],
                    )?;
                }
                let arrows: &[(i32, i32, i32, i32)] = match code {
                    3 => &[(30, 30, 80, 6), (31, 750, 80, 9)],
                    1013 | 1203 => &[
                        (7, 30, 80, 6),
                        (8, 750, 80, 9),
                        (9, 392, 80, 0),
                        (10, 392, 570, 3),
                    ],
                    _ => &[],
                };
                for &(at, x, y, cell) in arrows {
                    self.screen_sprite(
                        at,
                        &[
                            (32, x << 16),
                            (33, y << 16),
                            (35, 0x5f0000 + cell),
                            (38, 65280),
                        ],
                    )?;
                }
            }
            7 | 107 | 507 | 807 | 907 | 1007 | 1017 | 1107 | 1117 | 1207 => {
                let alpha = parameter.clamp(0, 255);
                let indices: Vec<_> = self
                    .state
                    .native
                    .program
                    .screen_threads
                    .keys()
                    .copied()
                    .collect();
                for i in indices {
                    let mode = match (alpha, i) {
                        (0, _) => 0,
                        (255, 0) => 0x20000000,
                        (255, 2) => 0x20020000,
                        (255, 3) => 0x20008000,
                        (_, 0) => 0x20010000,
                        _ => 0x20030000,
                    };
                    let level = if i == 1 {
                        (alpha * self.var(var::BOX_ALPHA).clamp(0, 255) + 127) / 255
                    } else if i == 3 {
                        alpha / 2
                    } else {
                        alpha
                    };
                    self.screen_sprite(i, &[(0, mode), (36, level)])?;
                }
            }
            200 => {
                self.state.native.program.menu_index = 0;
                self.set_var(170, 0);
            }
            202 => {
                if self.buttons & 256 != 0 {
                    self.set_var(170, 1);
                }
                self.screen_sprite(0, &[(0, 0x20408000)])?;
            }
            9 | 10 | 11 | 15 | 105 | 505 | 805 | 905 | 1005 | 1015 | 1105 | 1115 | 1119 | 1205 => {
                self.extra_input(code)?
            }
            // 0x423d00 has no default handler, including selector 109.
            _ => {}
        }
        Ok(())
    }

    fn extra_input(&mut self, code: i32) -> Result<()> {
        // Number of entries, horizontal and vertical strides, and the
        // origin, pitch and active rectangle of the first button.
        let (count, h, v, left, top, dx, dy, w, hgt) = match code {
            105 => (7, 1, 4, 58, 46, 177, 192, 153, 168),
            505 => (32, 11, 1, 32, 50, 256, 32, 224, 24),
            805 => (28, 8, 1, 0, 141, 800, 32, 800, 32),
            905 => (19, 7, 1, 100, 80, 200, 32, 168, 28),
            1005 => (6, 1, 3, 68, 50, 230, 180, 204, 168),
            1015 => (30, 1, 5, 25, 100, 150, 120, 146, 111),
            1105 | 1119 => (17, 1, 5, 25, 100, 150, 120, 146, 111),
            _ => (20, 1, 5, 25, 100, 150, 120, 146, 111),
        };
        let mut index = self.state.native.program.menu_index.clamp(0, count - 1);
        let [x, y] = self.pointer;
        let step = match self.keys.repeat & 15 {
            1 => -h,
            2 => h,
            4 => -v,
            8 => v,
            _ => 0,
        };
        if step != 0 {
            index = (index + step).rem_euclid(count);
        } else if x != 2000 {
            for i in 0..count {
                let (col, row) = if h == 1 {
                    (i % v, i / v)
                } else {
                    (i / h, i % h)
                };
                let x0 = left + col * dx + if code == 105 && row == 1 { 89 } else { 0 };
                let y0 = top + row * dy;
                if (x0..x0 + w).contains(&x) && (y0..y0 + hgt).contains(&y) {
                    index = i;
                    break;
                }
            }
        }
        self.state.native.program.menu_index = index;
        match code {
            105 | 1005 => {
                let row = index / v;
                let x = left + index % v * dx + if code == 105 && row == 1 { 89 } else { 0 };
                self.screen_sprite(
                    29,
                    &[
                        (0, 0x20020000),
                        (32, x << 16),
                        (33, (top + row * dy) << 16),
                        (35, 0x590000 + index),
                    ],
                )?;
            }
            505 | 905 => {
                self.set_var(170, index);
                let base = if code == 505 { 4 } else { 2 };
                for i in 0..count {
                    self.screen_sprite(
                        base + i,
                        &[(35, 0x5f0000 + 2 * i + i32::from(i == index))],
                    )?;
                }
            }
            805 => {
                // 0x43f4e0
                let track = match index {
                    0..=21 => 1 + index,
                    22 => 24,
                    23 => 25,
                    _ => 53 - index,
                };
                self.screen_sprite(6, &[(33, (141 + 32 * (index % 8)) << 16)])?;
                if self.buttons & 256 != 0 {
                    self.set_var(154, track);
                    self.set_flag(34, true);
                    self.play_music(track);
                }
                if self.buttons & 32 != 0 {
                    self.set_flag(36, true);
                }
            }
            _ => {
                let x = left + (index % v) * dx;
                let y = top + (index / v) * dy;
                self.screen_sprite(27, &[(32, x << 16), (33, y << 16), (0, 0x20008000)])?;
                if self.buttons & 256 != 0 {
                    self.set_var(149, index);
                }
            }
        }
        Ok(())
    }
}
