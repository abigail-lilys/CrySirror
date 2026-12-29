// SPDX-License-Identifier: MPL-2.0
//! The remaining extras screens reached from mode 8: the sound room (9,
//! row 207), the extra scenarios (12, `sub_421C10`, row 206) and the CG
//! gallery (13, `sub_422B7C`, row 208). Each opens behind its black
//! curtain (column 256, faded by 8 over 32 frames), and `back` returns to
//! mode 8 with the menu music.
use super::{tables, vm::Machine};
use anyhow::{Result, bail};
use crysirror_core::service::HostServices;

/// `dword_47B040`: the sound room's tracks 1..17 (`@01010(n)` unlocks).
const TRACKS: [&str; 18] = [
    "", "OP", "MorningD", "TanoshiiM", "WorkingM3", "CookingM4", "TokkunD", "ComicalM6", "TownD", "TuujouM", "RoomD",
    "Boukan01M5", "Boukan02M3", "LonelyM", "Kaisou", "H01M", "H02M", "EDM3-2",
];
/// `dword_481C30..`: the track list origin and the stop/prev/play/next and
/// `back` buttons.
const LIST: (i32, i32) = (25, 18);
const TRANSPORT: [(u16, &str, (i32, i32)); 4] =
    [(20, "stop", (402, 398)), (30, "prev", (441, 393)), (40, "play", (489, 381)), (50, "next", (559, 393))];
const SOUND_BACK: (i32, i32) = (2, 420);
/// `dword_481BC0..`: karashi, yori and `back` of the extra scenarios.
const ANOTHER: [(i32, i32); 3] = [(116, 100), (116, 238), (282, 410)];
/// `dword_481BD8..`: CG title, right and left arrows, grid and `back`.
const CG_TITLE: (i32, i32) = (52, 16);
const CG_RIGHT: (i32, i32) = (588, 141);
const CG_LEFT: (i32, i32) = (9, 141);
const CG_GRID: (i32, i32) = (65, 121);
const CG_BACK: (i32, i32) = (275, 432);

impl Machine {
    /// The black curtain of `row`; true once 32 frames have passed.
    fn curtain(&mut self, row: u16, step: i32) -> bool {
        self.ui_fade(row, 256, step);
        self.ui.frames += 1;
        if self.ui.frames == 32 {
            self.ui.frames = 0;
            return true;
        }
        false
    }

    /// Back to the extras menu: menu music, drop the row.
    fn extras_back(&mut self, host: &mut dyn HostServices, row: u16, from: i32) -> Result<()> {
        self.play_menu_bgm(host)?;
        self.ui_del_row(row);
        (self.native, self.native_state, self.ui.from) = (8, 0, from);
        Ok(())
    }

    /// Show an off/on/mask button at `at`.
    fn place_button(&mut self, row: u16, c: u16, mask: u16, at: (i32, i32), alpha: i32) {
        self.ui_button(row, c, mask, at);
        self.ui_alpha(row, c, alpha);
    }

    // ---- mode 9: sound room -------------------------------------------

    fn track_open(&self, t: i32) -> bool {
        (1..=17).contains(&t) && self.var(1010, i64::from(t)) == 1
    }

    fn sound_setup(&mut self, host: &mut dyn HostServices) -> Result<()> {
        const ROW: u16 = 207;
        self.consume_clicks();
        self.ui.sound = (0, 1);
        self.ui.hover = [false; 16];
        let f = |n: &str| format!("cg\\tip\\sound\\{n}.bmp");
        self.ui_load(host, &f("bg"), ROW, 1)?;
        self.ui_load(host, &f("bg_c"), ROW, 2)?;
        self.ui_alpha(ROW, 2, 0);
        self.ui_load(host, &f("00_m"), ROW, 100)?;
        self.ui_alpha(ROW, 100, 0);
        for t in 1..=17u16 {
            self.ui_load(host, &f(&format!("{t:02}_off")), ROW, 100 + t)?;
            self.ui_load(host, &f(&format!("{t:02}_on")), ROW, 120 + t)?;
            let i = i32::from(t) - 1;
            let at = if i < 9 {
                (LIST.0, LIST.1 + if i == 8 { 345 } else { 43 * i })
            } else {
                (LIST.0 + 294, LIST.1 + 43 * (i - 9))
            };
            let open = self.track_open(i32::from(t));
            self.place_button(ROW, 100 + t, 100, at, if open { 256 } else { 0 });
            self.place_button(ROW, 120 + t, 100, at, 0);
        }
        for (k, &(c, stem, at)) in TRANSPORT.iter().enumerate() {
            self.ui_load(host, &f(&format!("{stem}_on")), ROW, c)?;
            self.ui_load(host, &f(&format!("{stem}_on_m")), ROW, c + 1)?;
            self.place_button(ROW, c, c + 1, at, if k == 0 { 256 } else { 0 });
            if let Some(l) = self.layer(ROW, c + 1) {
                (l.x, l.y, l.alpha) = (at.0, at.1, 0);
            }
        }
        self.ui_load(host, "cg\\tip\\option\\back_off.bmp", ROW, 60)?;
        self.ui_load(host, "cg\\tip\\option\\back_on.bmp", ROW, 61)?;
        self.ui_load(host, "cg\\tip\\option\\back_m.bmp", ROW, 62)?;
        self.place_button(ROW, 60, 62, SOUND_BACK, 256);
        self.place_button(ROW, 61, 62, SOUND_BACK, 0);
        if let Some(l) = self.layer(ROW, 62) {
            (l.x, l.y, l.alpha) = (SOUND_BACK.0, SOUND_BACK.1, 0);
        }
        Ok(())
    }

    /// Light one transport button (stop, prev, play, next).
    fn transport(&mut self, lit: usize) {
        for (k, &(c, _, _)) in TRANSPORT.iter().enumerate() {
            self.ui_alpha(207, c, if k == lit { 256 } else { 0 });
        }
    }

    /// Play track `t` (`sub_421B6C` with the loop flag at music level).
    fn sound_play(&mut self, host: &mut dyn HostServices, t: i32) -> Result<()> {
        for k in 1..=17 {
            self.ui_alpha(207, 120 + k, 0);
        }
        self.ui_alpha(207, 120 + t as u16, 256);
        self.ui.sound.0 = t;
        self.play_track(host, &format!("bgm\\{}.ogg", TRACKS[t as usize]))
    }

    /// Mode 9.
    pub(super) fn sound_room(&mut self, host: &mut dyn HostServices) -> Result<()> {
        const ROW: u16 = 207;
        match self.native_state {
            0 => {
                self.sound_setup(host)?;
                self.ui.frames = 0;
                self.native_state = 1;
            }
            1 | 2 => {
                if self.native_state == 1 {
                    self.stop_bgm(host)?;
                    self.native_state = 2;
                }
                if self.curtain(ROW, -8) {
                    self.native_state = 3;
                }
            }
            3 => self.sound_input(host)?,
            4 => {
                if self.curtain(ROW, 8) {
                    self.extras_back(host, ROW, 9)?;
                }
            }
            5 | 6 => {
                self.ui.frames += 1;
                if self.ui.frames == 16 {
                    self.ui.frames = 0;
                    self.transport(2);
                    let cur = self.ui.sound.0;
                    let t = if self.native_state == 5 {
                        // The next open track, wrapping to the first.
                        let mut t = cur + 1;
                        while t <= 17 && !self.track_open(t) {
                            t += 1;
                        }
                        if t == 18 {
                            t = 1;
                            if cur > 0 {
                                while t <= cur && !self.track_open(t) {
                                    t += 1;
                                }
                            }
                        }
                        t
                    } else {
                        let mut t = cur - 1;
                        while t > 0 && !self.track_open(t) {
                            t -= 1;
                        }
                        if t == 0 {
                            t = 17;
                            while t >= cur && !self.track_open(t) {
                                t -= 1;
                            }
                        }
                        t
                    };
                    // Before any track the engine reads before its table;
                    // only real tracks play here.
                    if (1..=17).contains(&t) {
                        self.sound_play(host, t)?;
                    }
                    self.native_state = 3;
                }
            }
            s => bail!("YSTB 119 sound room state {s}"),
        }
        Ok(())
    }

    fn sound_input(&mut self, host: &mut dyn HostServices) -> Result<()> {
        const ROW: u16 = 207;
        let (left, right) = self.clicked();
        let hit = self.ui_hit(host, ROW, 2)?.unwrap_or(-1);
        let mut state = None;
        if left {
            match hit {
                10..=170 if hit % 10 == 0 => {
                    let t = hit / 10;
                    if self.track_open(t) && t != self.ui.sound.0 {
                        self.ui_se(host, "dat\\select.wav")?;
                        self.sound_play(host, t)?;
                        if self.ui.sound.1 == 1 {
                            self.transport(2);
                            self.ui.sound.1 = 3;
                        }
                    }
                }
                276 => {
                    if self.ui.sound.1 == 3 {
                        self.stop_bgm(host)?;
                        self.ui.sound.1 = 1;
                    }
                    self.transport(0);
                }
                286 => {
                    self.transport(1);
                    state = Some(6);
                }
                296 => {
                    let t = self.ui.sound.0;
                    if t > 0 {
                        self.transport(2);
                        if self.ui.sound.1 == 1 {
                            self.ui.sound.1 = 3;
                        }
                        self.sound_play(host, t)?;
                    }
                }
                306 => {
                    self.transport(3);
                    state = Some(5);
                }
                _ => {}
            }
        }
        let on = self.ui_hit(host, ROW, 62)? == Some(0);
        self.ui_alpha(ROW, 61, if on { 256 } else { 0 });
        let back = (on && left) || right || self.pad_edge(5);
        if let Some(s) = state {
            self.ui.frames = 0;
            self.native_state = s;
        }
        if back {
            self.ui_se(host, "dat\\cancel.wav")?;
            self.stop_bgm(host)?;
            self.ui.frames = 0;
            self.native_state = 4;
        }
        self.consume_clicks();
        Ok(())
    }

    // ---- mode 12: extra scenarios -------------------------------------

    fn cleared(&self) -> i32 {
        (1..=6).map(|i| self.var(1003, i)).sum()
    }

    /// Mode 12.
    pub(super) fn another(&mut self, host: &mut dyn HostServices) -> Result<()> {
        const ROW: u16 = 206;
        self.pulse(7);
        let glow = self.ui.pulses[7].0;
        match self.native_state {
            0 => {
                self.consume_clicks();
                self.ui.hover = [false; 16];
                let f = |n: &str| format!("cg\\tip\\another\\{n}.bmp");
                self.ui_load(host, &f("bg"), ROW, 1)?;
                let cleared = self.cleared();
                for (c, stem, need, at) in [(20u16, "karashi", 3, ANOTHER[0]), (10, "yori", 6, ANOTHER[1])] {
                    let name = if cleared < need { format!("{stem}_NA") } else { stem.to_string() };
                    self.ui_load(host, &f(&name), ROW, c)?;
                    self.ui_load(host, &f(&format!("{stem}_m")), ROW, c + 1)?;
                    self.ui_load(host, &f(&format!("{stem}_light")), ROW, c + 2)?;
                    self.place_button(ROW, c, c + 1, at, 256);
                    self.place_button(ROW, c + 2, c + 1, at, 0);
                    if let Some(l) = self.layer(ROW, c + 1) {
                        (l.x, l.y, l.alpha) = (at.0, at.1, 0);
                    }
                }
                self.ui_load(host, "cg\\tip\\option\\back_off.bmp", ROW, 30)?;
                self.ui_load(host, "cg\\tip\\option\\back_m.bmp", ROW, 31)?;
                self.ui_load(host, "cg\\tip\\option\\back_on.bmp", ROW, 32)?;
                self.place_button(ROW, 30, 31, ANOTHER[2], 256);
                self.place_button(ROW, 32, 31, ANOTHER[2], 0);
                if let Some(l) = self.layer(ROW, 31) {
                    (l.x, l.y, l.alpha) = (ANOTHER[2].0, ANOTHER[2].1, 0);
                }
                self.ui.frames = 0;
                self.native_state = 2;
                self.stop_bgm(host)?;
            }
            2 => {
                if self.curtain(ROW, -8) {
                    self.native_state = 3;
                }
            }
            3 => {
                let (left, right) = self.clicked();
                let cleared = self.cleared();
                // yori (6 routes), karashi (3 routes), back.
                let mut pick = None;
                for (k, (hit, light, need)) in [(11u16, 12u16, 6), (21, 22, 3), (31, 32, 0)].into_iter().enumerate() {
                    if cleared < need {
                        continue;
                    }
                    let on = self.ui_hit(host, ROW, hit)? == Some(0);
                    self.ui_alpha(ROW, light, if !on { 0 } else if k == 2 { 256 } else { glow });
                    if on && left {
                        pick = Some(k);
                        break;
                    }
                }
                let back = pick == Some(2) || right || self.pad_edge(5);
                if let Some(k) = pick.filter(|&k| k < 2) {
                    self.ui.picked_scene = if k == 0 { 2 } else { 1 };
                    self.ui_se(host, "dat\\select.wav")?;
                    self.ui.frames = 0;
                    self.native_state = 5;
                } else if back {
                    self.ui_se(host, "dat\\cancel.wav")?;
                    self.ui.frames = 0;
                    self.native_state = 4;
                }
                self.consume_clicks();
            }
            4 => {
                if self.curtain(ROW, 8) {
                    self.extras_back(host, ROW, 12)?;
                }
            }
            5 => {
                if self.curtain(ROW, 8) {
                    self.set_var(1048, 0, 3)?;
                    self.ui_del_row(ROW);
                    self.ui_alpha(200, 1, 0);
                    self.grid.layers.remove(&(255, 1));
                    self.ui_load(host, "cg\\black.bmp", 10, 1)?;
                    let p = self.positions[1];
                    self.resume(host, p)?;
                    self.set_var(1000, 0, 4)?;
                    self.set_var(1000, 3, self.ui.picked_scene)?;
                    (self.native, self.native_state, self.ui.from) = (0, 0, 12);
                }
            }
            s => bail!("YSTB 119 extra scenario state {s}"),
        }
        Ok(())
    }

    // ---- mode 13: CG gallery ------------------------------------------

    fn cg_open(&self, id: u32) -> bool {
        self.var(1016, i64::from(id)) == 1
    }

    /// Show the current page's thumbnails (open slots only).
    fn cg_page(&mut self, host: &mut dyn HostServices) -> Result<()> {
        const ROW: u16 = 208;
        let page = self.ui.cg.0;
        for k in 0..12usize {
            let k16 = k as u16;
            let open = tables::SLOTS[page][k].iter().any(|&id| self.cg_open(id));
            if !open {
                for c in [60 + k16, 80 + k16, 100 + k16] {
                    self.ui_alpha(ROW, c, 0);
                }
                continue;
            }
            let col = (k % 4) as i32;
            let xy = (CG_GRID.0 + 129 * col + if col > 1 { 2 } else { 0 }, CG_GRID.1 + 99 * (k / 4) as i32);
            self.ui_load(host, &format!("cg\\ev_s\\{}.bmp", tables::THUMBS[12 * page + k]), ROW, 60 + k16)?;
            self.ui_load(host, "cg\\ev_s\\ev_s_c.bmp", ROW, 80 + k16)?;
            self.ui_load(host, "cg\\ev_s\\ev_s_light.bmp", ROW, 100 + k16)?;
            for (c, a) in [(60 + k16, 256), (80 + k16, 0), (100 + k16, 0)] {
                if let Some(l) = self.layer(ROW, c) {
                    (l.x, l.y, l.alpha) = (xy.0, xy.1, a);
                }
            }
        }
        Ok(())
    }

    /// Mode 13.
    pub(super) fn cg_gallery(&mut self, host: &mut dyn HostServices) -> Result<()> {
        const ROW: u16 = 208;
        self.pulse(4);
        let glow = self.ui.pulses[4].0;
        match self.native_state {
            0 => {
                self.consume_clicks();
                self.ui.hover = [false; 16];
                self.ui_load(host, "cg\\tip\\cgmode\\bg.bmp", ROW, 10)?;
                self.ui_load(host, "cg\\tip\\cgmode\\cg.bmp", ROW, 20)?;
                self.ui_load(host, "cg\\tip\\cgmode\\cg_m.bmp", ROW, 21)?;
                self.place_button(ROW, 20, 21, CG_TITLE, 256);
                self.ui_alpha(ROW, 21, 0);
                for (c, stem, at) in [(30u16, "arrow_right", CG_RIGHT), (40, "arrow_left", CG_LEFT)] {
                    self.ui_load(host, &format!("cg\\tip\\cgmode\\{stem}.bmp"), ROW, c)?;
                    self.ui_load(host, &format!("cg\\tip\\cgmode\\{stem}_m.bmp"), ROW, c + 1)?;
                    self.place_button(ROW, c, c + 1, at, 0);
                    if let Some(l) = self.layer(ROW, c + 1) {
                        (l.x, l.y, l.alpha) = (at.0, at.1, 0);
                    }
                }
                self.ui_load(host, "cg\\tip\\option\\back_off.bmp", ROW, 50)?;
                self.ui_load(host, "cg\\tip\\option\\back_on.bmp", ROW, 51)?;
                self.ui_load(host, "cg\\tip\\option\\back_m.bmp", ROW, 52)?;
                self.place_button(ROW, 50, 52, CG_BACK, 256);
                self.place_button(ROW, 51, 52, CG_BACK, 0);
                if let Some(l) = self.layer(ROW, 52) {
                    (l.x, l.y, l.alpha) = (CG_BACK.0, CG_BACK.1, 0);
                }
                let all = tables::SLOTS.iter().flatten().flat_map(|s| s.iter()).filter(|&&id| self.cg_open(id)).count();
                self.percent_digits(host, ROW, (100 * all / tables::PICTURES.len()) as u16)?;
                self.cg_page(host)?;
                self.ui.frames = 0;
                self.native_state = 1;
            }
            1 | 2 => {
                if self.native_state == 1 {
                    self.stop_bgm(host)?;
                    self.native_state = 2;
                }
                if self.curtain(ROW, -8) {
                    self.native_state = 3;
                }
            }
            3 => self.cg_input(host, glow)?,
            4 => {
                if self.curtain(ROW, 8) {
                    self.extras_back(host, ROW, 13)?;
                }
            }
            5 => {
                // Load the slot's open pictures into 230.. (`dword_574344`).
                let (page, slot) = (self.ui.cg.0, self.ui.cg.1);
                let mut index = tables::PAGE_BASE[page] + tables::SLOTS[page][..slot].iter().map(|s| s.len()).sum::<usize>();
                let mut n = 0u16;
                for &id in tables::SLOTS[page][slot] {
                    if self.cg_open(id) {
                        self.ui_load(host, &format!("cg\\ev\\{}.bmp", tables::PICTURES[index]), ROW, 230 + n)?;
                        self.ui_alpha(ROW, 230 + n, 0);
                        n += 1;
                    }
                    index += 1;
                }
                self.ui.cg.2 = (0, n);
                self.ui.frames = 0;
                self.native_state = 6;
            }
            6 => {
                let (shown, _) = self.ui.cg.2;
                self.ui_fade(ROW, 230 + shown, 16);
                self.ui.frames += 1;
                if self.ui.frames == 16 {
                    if shown > 0 {
                        self.grid.layers.remove(&(ROW, 229 + shown));
                    }
                    self.ui.frames = 0;
                    self.native_state = 7;
                }
            }
            7 => {
                if self.clicked().0 {
                    let (shown, total) = self.ui.cg.2;
                    self.ui.cg.2.0 = shown + 1;
                    self.ui.frames = 0;
                    self.native_state = if shown + 1 == total { 8 } else { 6 };
                }
                self.consume_clicks();
            }
            8 => {
                let (shown, _) = self.ui.cg.2;
                self.ui_fade(ROW, 229 + shown, -16);
                self.ui.frames += 1;
                if self.ui.frames == 16 {
                    // The engine then frees column 229, leaving the faded
                    // last picture in place until the row goes.
                    self.grid.layers.remove(&(ROW, 229));
                    self.ui.frames = 0;
                    self.ui.cg.2 = (0, 0);
                    self.native_state = 3;
                }
            }
            s => bail!("YSTB 119 CG gallery state {s}"),
        }
        Ok(())
    }

    fn cg_input(&mut self, host: &mut dyn HostServices, glow: i32) -> Result<()> {
        const ROW: u16 = 208;
        let (left, right) = self.clicked();
        let page = self.ui.cg.0;
        let mut action = None;
        for k in 0..15usize {
            let (hit, light, lit) = match k {
                0..=11 => {
                    if !tables::SLOTS[page][k].iter().any(|&id| self.cg_open(id)) {
                        continue;
                    }
                    (80 + k as u16, 100 + k as u16, glow)
                }
                12 => (31, 30, 256),
                13 => (41, 40, 256),
                _ => (52, 51, 256),
            };
            let on = self.ui_hit(host, ROW, hit)? == Some(0);
            self.ui_alpha(ROW, light, if on { lit } else { 0 });
            if on && left {
                action = Some(k);
                break;
            }
        }
        let back = action == Some(14) || right || self.pad_edge(5);
        match action {
            Some(k @ 0..=11) => {
                self.ui.cg.1 = k;
                self.ui_se(host, "dat\\select.wav")?;
                self.ui_alpha(ROW, 100 + k as u16, 0);
                self.ui.frames = 0;
                self.native_state = 5;
            }
            Some(k @ (12 | 13)) => {
                self.ui_se(host, "dat\\select.wav")?;
                self.ui.cg.0 = if k == 12 { (page + 1) % 7 } else { (page + 6) % 7 };
                self.cg_page(host)?;
            }
            _ if back => {
                self.ui_se(host, "dat\\cancel.wav")?;
                self.ui.frames = 0;
                self.native_state = 4;
            }
            _ => {}
        }
        self.consume_clicks();
        Ok(())
    }
}
