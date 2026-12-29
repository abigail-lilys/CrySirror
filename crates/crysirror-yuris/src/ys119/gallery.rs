// SPDX-License-Identifier: MPL-2.0
//! Modes 14 (recollection, `sub_425540`, row 210) and 15 (fantasy,
//! `sub_426D00`, row 209): a 4×3 grid of the scenes unlocked in
//! `@01018`/`@01019` (index 1..12), the completion percentage in digit
//! images, and `back`.
//!
//! ZZZ_KAISOU/ZZZ_MOUSOU enter at state 1000, which rewinds the program to
//! the POSITION_004 point and raises a black curtain; ZZZ_MOUSOU2 (2000)
//! fades the curtain in first. A pick fades out, restarts the scripts at
//! POSITION_002 with `@01000(0)` = 3 or 2 and `@01000(3)` = the scene;
//! `back` returns to the extras menu (mode 8, with its music), except that
//! the fantasy list reached from the story (`@01000(10)` ≠ 1) resumes it
//! with `@01000(0)` = 5.
use super::vm::Machine;
use anyhow::{Result, bail};
use crysirror_core::service::HostServices;

pub(super) struct Gallery {
    row: u16,
    title: &'static str,
    unlocked: u32,
    /// `@01048` after a pick and `@01000(0)` for the scripts.
    context: i32,
    start: i32,
    /// `dword_7505B0` after a pick or `back`.
    from_pick: i32,
    from_back: i32,
    clears_backlog: bool,
    thumbs: [&'static str; 12],
}

const KAISOU: Gallery = Gallery {
    row: 210,
    title: "kaisou",
    unlocked: 1018,
    context: 2,
    start: 3,
    from_pick: 13,
    from_back: 14,
    clears_backlog: false,
    thumbs: [
        "nanami_sh1a", "nanami_fh1a", "neko_sh1a", "neko_fh1a", "kaya_sh1", "kaya_fh1a", "yoshino_sh1a", "yoshino_fh1a",
        "miki_sh1a", "miki_fh1a", "iku_sh1a", "iku_fh1a",
    ],
};
const MOUSOU: Gallery = Gallery {
    row: 209,
    title: "mousou",
    unlocked: 1019,
    context: 1,
    start: 2,
    from_pick: 15,
    from_back: 15,
    clears_backlog: true,
    thumbs: [
        "nanami_lh1a", "nanami_lh2a", "nanami_sh1b", "nanami_sh2", "nanami_sh3a", "nanami_fh1a", "nanami_fh2b1",
        "nanami_fh3a", "nanami_k1", "nanami_k2", "nanami_ed", "neko_ev1",
    ],
};
/// `dword_481C00..`/`481C18..`: title, first thumbnail and `back`.
const TITLE: (i32, i32) = (52, 16);
const GRID: (i32, i32) = (65, 121);
const BACK: (i32, i32) = (275, 432);

impl Machine {
    fn gallery(&self) -> &'static Gallery {
        if self.native == 14 { &KAISOU } else { &MOUSOU }
    }

    /// Place digit `d` image/mask pair at digit position `pos`.
    fn digit(&mut self, host: &mut dyn HostServices, row: u16, pos: u16, d: u16, x: i32) -> Result<()> {
        let (image, mask) = (150 + 20 * pos + d, 160 + 20 * pos + d);
        self.ui_load(host, &format!("cg\\tip\\cgmode\\{d}.bmp"), row, image)?;
        self.ui_load(host, &format!("cg\\tip\\cgmode\\{d}_m.bmp"), row, mask)?;
        self.ui_button(row, image, mask, (x, 48));
        self.ui_alpha(row, image, 256);
        self.ui_alpha(row, mask, 0);
        Ok(())
    }
    /// The completion percentage of the gallery screens in digit images.
    pub(super) fn percent_digits(&mut self, host: &mut dyn HostServices, row: u16, percent: u16) -> Result<()> {
        match percent {
            100.. => {
                self.digit(host, row, 0, 1, 465)?;
                self.digit(host, row, 1, 0, 493)?;
                self.digit(host, row, 2, 0, 527)
            }
            10.. => {
                self.digit(host, row, 0, percent / 10, 480)?;
                self.digit(host, row, 1, percent % 10, 514)
            }
            _ => self.digit(host, row, 0, percent, 495),
        }
    }

    fn gallery_setup(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let g = self.gallery();
        let row = g.row;
        self.ui.hover = [false; 16];
        self.ui_load(host, "cg\\tip\\cgmode\\bg2.bmp", row, 10)?;
        self.ui_load(host, &format!("cg\\tip\\cgmode\\{}.bmp", g.title), row, 20)?;
        self.ui_load(host, &format!("cg\\tip\\cgmode\\{}_m.bmp", g.title), row, 21)?;
        self.ui_button(row, 20, 21, TITLE);
        self.ui_alpha(row, 20, 256);
        self.ui_alpha(row, 21, 0);
        self.ui_load(host, "cg\\tip\\option\\back_off.bmp", row, 30)?;
        self.ui_load(host, "cg\\tip\\option\\back_on.bmp", row, 31)?;
        self.ui_load(host, "cg\\tip\\option\\back_m.bmp", row, 32)?;
        self.ui_button(row, 30, 32, BACK);
        self.ui_button(row, 31, 32, BACK);
        self.ui_alpha(row, 30, 256);
        if let Some(l) = self.layer(row, 32) {
            (l.x, l.y, l.alpha) = (BACK.0, BACK.1, 0);
        }
        let open: Vec<bool> = (1..=12).map(|i| self.var(g.unlocked, i) == 1).collect();
        let percent = 100 * open.iter().filter(|&&o| o).count() as u16 / 12;
        self.percent_digits(host, row, percent)?;
        for (k, &on) in open.iter().enumerate() {
            if !on {
                continue;
            }
            let k16 = k as u16;
            let col = (k % 4) as i32;
            let xy = (GRID.0 + 129 * col + if col > 1 { 2 } else { 0 }, GRID.1 + 99 * (k / 4) as i32);
            self.ui_load(host, &format!("cg\\ev_s\\{}.bmp", g.thumbs[k]), row, 40 + k16)?;
            self.ui_load(host, "cg\\ev_s\\ev_s_c.bmp", row, 60 + k16)?;
            self.ui_load(host, "cg\\ev_s\\ev_s_light.bmp", row, 80 + k16)?;
            for (c, a) in [(40 + k16, 256), (60 + k16, 0), (80 + k16, 0)] {
                if let Some(l) = self.layer(row, c) {
                    (l.x, l.y, l.alpha) = (xy.0, xy.1, a);
                }
            }
        }
        Ok(())
    }

    /// The black curtain on column 256 of the screen's row.
    fn gallery_curtain(&mut self, step: i32) -> bool {
        let row = self.gallery().row;
        self.ui_fade(row, 256, step);
        self.ui.frames += 1;
        if self.ui.frames == 32 {
            self.ui.frames = 0;
            return true;
        }
        false
    }

    /// Modes 14 and 15.
    pub(super) fn gallery_screen(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.pulse(5);
        let glow = self.ui.pulses[5].0;
        let g = self.gallery();
        let row = g.row;
        match self.native_state {
            1000 | 1010 => {
                if self.native_state == 1000 {
                    self.set_var(1048, 0, 0)?;
                    self.set_var(1017, 0, 0)?;
                    let p = self.positions[3];
                    self.resume(host, p)?;
                }
                self.ui_load(host, "cg\\black.bmp", row, 256)?;
                self.ui_alpha(row, 256, 256);
                self.ui.frames = 0;
                self.native_state = 0;
            }
            2000 | 2010 => {
                if self.native_state == 2000 {
                    self.ui_load(host, "cg\\black.bmp", row, 256)?;
                    self.ui_alpha(row, 256, 0);
                    self.ui.frames = 0;
                    self.native_state = 2010;
                }
                if self.gallery_curtain(8) {
                    self.native_state = 0;
                }
            }
            0 => {
                self.consume_clicks();
                self.gallery_setup(host)?;
                self.ui.frames = 0;
                self.native_state = 1;
            }
            1 | 2 => {
                if self.native_state == 1 {
                    self.stop_bgm(host)?;
                    self.native_state = 2;
                }
                if self.gallery_curtain(-8) {
                    self.native_state = 3;
                }
            }
            3 => self.gallery_input(host, glow)?,
            4 => {
                if self.gallery_curtain(8) {
                    self.ui_del_row(row);
                    if self.native == 15 {
                        self.set_var(1048, 0, 0)?;
                    }
                    if self.native == 14 || self.var(1000, 10) != 1 {
                        self.play_menu_bgm(host)?;
                        (self.native, self.native_state, self.ui.from) = (8, 0, g.from_back);
                    } else {
                        self.ui_load(host, "cg\\black.bmp", 255, 1)?;
                        self.ui_alpha(255, 1, 256);
                        let p = self.positions[1];
                        self.resume(host, p)?;
                        self.set_var(1000, 0, 5)?;
                        self.set_var(1000, 3, 0)?;
                        (self.native, self.native_state, self.ui.from) = (0, 0, g.from_back);
                    }
                }
            }
            5 => {
                if self.gallery_curtain(8) {
                    self.set_var(1048, 0, g.context)?;
                    self.ui_del_row(row);
                    self.ui_alpha(200, 1, 0);
                    self.grid.layers.remove(&(255, 1));
                    self.ui_load(host, "cg\\black.bmp", 10, 1)?;
                    if g.clears_backlog {
                        self.backlog.clear(false);
                    }
                    let p = self.positions[1];
                    self.resume(host, p)?;
                    self.set_var(1000, 0, g.start)?;
                    self.set_var(1000, 3, self.ui.picked_scene)?;
                    (self.native, self.native_state, self.ui.from) = (0, 0, g.from_pick);
                }
            }
            s => bail!("YSTB 119 gallery state {s}"),
        }
        Ok(())
    }

    fn gallery_input(&mut self, host: &mut dyn HostServices, glow: i32) -> Result<()> {
        let g = self.gallery();
        let row = g.row;
        let (left, right) = self.clicked();
        let mut close = false;
        for k in 0..13usize {
            let hit = if k < 12 { 60 + k as u16 } else { 32 };
            let on = self.ui_hit(host, row, hit)? == Some(0);
            let light = if k < 12 { 80 + k as u16 } else { 31 };
            if on {
                self.ui.gallery_hover[k] = true;
                self.ui_alpha(row, light, if k < 12 { glow } else { 256 });
                if left {
                    self.ui.gallery_hover = [false; 13];
                    if k == 12 {
                        close = true;
                    } else if self.var(g.unlocked, k as i64 + 1) == 1 {
                        self.ui.picked_scene = k as i32 + 1;
                        self.ui_se(host, "dat\\select.wav")?;
                        self.ui.frames = 0;
                        self.native_state = 5;
                    }
                    break;
                }
            } else if self.ui.gallery_hover[k] {
                self.ui.gallery_hover[k] = false;
                self.ui_alpha(row, light, 0);
            }
        }
        if right || self.pad_edge(5) {
            close = true;
        }
        if close && self.native_state == 3 {
            self.ui_se(host, "dat\\cancel.wav")?;
            self.ui.frames = 0;
            self.native_state = 4;
        }
        self.consume_clicks();
        Ok(())
    }
}
