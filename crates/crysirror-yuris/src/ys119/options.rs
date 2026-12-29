// SPDX-License-Identifier: MPL-2.0
//! Mode 4: the option screen (row 221, `sub_405F8C` case 4 and the image
//! set prepared at boot by `sub_4203E0`).
//!
//! Three 1..5 sliders (music, voice/effects, text speed) each have a knob
//! (`maru`) moved 60 px per step, five gauge hit maps and left/right
//! arrows; button pairs pick the animation speed (three), face, screen,
//! right-click action and skip scope; `back` closes. Every coordinate is
//! an offset from the dialog origin `dword_481D20/24` = (24, 20). Option
//! changes take effect at once: volumes on the playing music, the text
//! speed on the next glyph, the animation speed and face by retyping the
//! message. The screen choice is recorded for `yu-ris.dat`; the window
//! itself belongs to the host.
use super::vm::Machine;
use anyhow::{Result, bail};
use crysirror_core::service::{AudioRequest, HostServices};

const ROW: u16 = 221;
const ORIGIN: (i32, i32) = (24, 20);
/// Slider rows: knob origin y (at x + 248), arrow y.
const SLIDERS: [(i32, i32); 3] = [(80, 75), (119, 114), (158, 153)];
/// Button pairs (base column, image stem, offset), in option order.
const BUTTONS: [(u16, &str, (i32, i32)); 11] = [
    (130, "kouka_kirei", (216, 194)),
    (140, "kouka_futuu", (332, 194)),
    (150, "kouka_kaiteki", (450, 194)),
    (160, "font_gothic", (216, 233)),
    (170, "font_minchou", (412, 233)),
    (180, "gamen_full", (216, 269)),
    (190, "gamen_window", (412, 269)),
    (200, "rclick_close", (216, 306)),
    (210, "rclick_menu", (412, 306)),
    (220, "skip_all", (216, 343)),
    (230, "skip_kidoku", (412, 343)),
];
/// The images faded in and out with the dialog.
const FADED: [u16; 22] = [
    10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 130, 140, 150, 160, 170, 180, 190, 200, 210, 220, 230,
];
/// Hover targets in the engine's order: per slider the left arrow, five
/// gauges and the right arrow (21 items), then `back`.
const TARGETS: [u16; 22] = [32, 22, 23, 24, 25, 26, 42, 62, 52, 53, 54, 55, 56, 72, 92, 82, 83, 84, 85, 86, 102, 112];

fn at(o: (i32, i32)) -> (i32, i32) {
    (ORIGIN.0 + o.0, ORIGIN.1 + o.1)
}
/// Knob x for slider `k` at level `v`.
fn knob_x(v: i32) -> i32 {
    ORIGIN.0 + 248 + 30 * (2 * v - 2)
}

impl Machine {
    fn place(&mut self, c: u16, xy: (i32, i32), mask: Option<u16>) {
        if let Some(l) = self.layer(ROW, c) {
            (l.x, l.y) = xy;
            l.alpha = 0;
            if let Some(m) = mask {
                l.mask = (i32::from(ROW), i32::from(m));
            }
        }
    }

    /// The image set the engine loads at boot (its layers persist hidden).
    fn options_prepare(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let f = |n: &str| format!("cg\\tip\\option\\{n}.bmp");
        for (k, (y, arrow_y)) in SLIDERS.iter().enumerate() {
            let base = 20 + 30 * k as u16;
            self.ui_load(host, &f("maru"), ROW, base)?;
            self.ui_load(host, &f("maru_m"), ROW, base + 1)?;
            self.place(base, (knob_x(self.options[k]), ORIGIN.1 + y), Some(base + 1));
            self.place(base + 1, (0, 0), None);
            for g in 0..5u16 {
                let name = if g == 0 || g == 4 { "gauge2_m" } else { "gauge1_m" };
                self.ui_load(host, &f(name), ROW, base + 2 + g)?;
                let x = if g == 0 { -2 } else { 46 + 60 * (i32::from(g) - 1) };
                self.place(base + 2 + g, at((248 + x, y - 2)), None);
            }
            for (col, side, x) in [(base + 10, "left", 209), (base + 20, "right", 518)] {
                self.ui_load(host, &f(&format!("arrow_{side}_off")), ROW, col)?;
                self.ui_load(host, &f(&format!("arrow_{side}_on")), ROW, col + 1)?;
                self.ui_load(host, &f(&format!("arrow_{side}_m")), ROW, col + 2)?;
                let xy = at((x, *arrow_y));
                self.place(col, xy, Some(col + 2));
                self.place(col + 1, xy, Some(col + 2));
                self.place(col + 2, xy, None);
            }
        }
        for (col, stem, o) in [(110u16, "back", (41, 384))].into_iter().chain(
            BUTTONS[..3].iter().map(|&(c, s, o)| (c, s, o)),
        ) {
            self.ui_load(host, &f(&format!("{stem}_off")), ROW, col)?;
            self.ui_load(host, &f(&format!("{stem}_on")), ROW, col + 1)?;
            self.ui_load(host, &f(&format!("{stem}_m")), ROW, col + 2)?;
            let xy = at(o);
            self.place(col, xy, Some(col + 2));
            self.place(col + 1, xy, Some(col + 2));
            self.place(col + 2, xy, None);
        }
        for &(col, stem, o) in &BUTTONS[3..] {
            self.ui_load(host, &f(&format!("{stem}_off")), ROW, col)?;
            self.ui_load(host, &f(&format!("{stem}_on")), ROW, col + 1)?;
            self.ui_load(host, &f("button1_m"), ROW, col + 2)?;
            let xy = at(o);
            self.place(col, xy, Some(col + 2));
            self.place(col + 1, xy, Some(col + 2));
            self.place(col + 2, xy, None);
        }
        Ok(())
    }

    /// Show the knobs and the chosen button of each pair (state 4).
    fn options_show(&mut self) {
        for k in 0..3 {
            let v = self.options[k];
            if let Some(l) = self.layer(ROW, 20 + 30 * k as u16) {
                l.alpha = 256;
                l.x = knob_x(v);
            }
        }
        let anim = self.options[3];
        for (i, c) in [131u16, 141, 151].into_iter().enumerate() {
            self.ui_alpha(ROW, c, if anim == i as i32 + 1 { 256 } else { 0 });
        }
        for (opt, on1, on2) in [(4usize, 161u16, 171u16), (5, 181, 191), (6, 201, 211), (7, 221, 231)] {
            let first = self.options[opt] == 1;
            self.ui_alpha(ROW, on1, if first { 256 } else { 0 });
            self.ui_alpha(ROW, on2, if first { 0 } else { 256 });
        }
    }

    /// Music level changed: the engine stops a previewing track
    /// (`@01039`) or sets the player volume.
    fn options_music(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.set_var(1008, 0, self.options[0])?;
        if self.var(1039, 0) == 1 {
            host.submit_audio(self.id, AudioRequest::Stop { channel: super::vm::BGM_CHANNEL, fade_ms: 0.0 })?;
            self.bgm_playing = false;
            self.set_var(1039, 0, 0)?;
        } else {
            self.bgm_gain = self.music_gain();
            host.submit_audio(
                self.id,
                AudioRequest::SetGain { channel: super::vm::BGM_CHANNEL, gain: self.bgm_gain, fade_ms: 0.0 },
            )?;
        }
        Ok(())
    }

    fn set_text_speed(&mut self, v: i32) {
        self.options[2] = v;
        self.char_wait = 8 * (-2 * v + 10) - (5 - v);
    }

    /// Mode 4.
    pub(super) fn options_screen(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let (step, frames) = match self.speed() {
            1 => (64, 4),
            2 => (128, 2),
            _ => (256, 1),
        };
        match self.native_state {
            0 => {
                if self.layer(ROW, 20).is_none() {
                    self.options_prepare(host)?;
                }
                self.ui.hover = [false; 16];
                self.ui.option_hover = [false; 22];
                self.ui_load(host, "cg\\tip\\option\\dialog.bmp", ROW, 10)?;
                self.ui_load(host, "cg\\tip\\option\\dialog_m.bmp", ROW, 11)?;
                self.ui_button(ROW, 10, 11, ORIGIN);
                self.ui_alpha(ROW, 11, 0);
                for c in FADED.into_iter().chain([21, 31, 41, 51, 61, 71, 81, 91, 101, 111]) {
                    self.ui_alpha(ROW, c, 0);
                }
                for &(c, _, _) in &BUTTONS {
                    self.ui_alpha(ROW, c + 1, 0);
                }
                for k in 0..3 {
                    let v = self.options[k];
                    if let Some(l) = self.layer(ROW, 20 + 30 * k as u16) {
                        l.x = knob_x(v);
                    }
                }
                self.ui.frames = 0;
                self.native_state = 1;
            }
            1 | 2 => {
                if self.native_state == 1 {
                    self.ui.frames = 0;
                    self.native_state = 2;
                }
                self.ui.frames += 1;
                for c in FADED {
                    self.ui_fade(ROW, c, step);
                }
                if self.ui.frames == frames {
                    self.ui.frames = 0;
                    self.native_state = 3;
                }
            }
            3 => {
                self.redraw = true;
                self.ui.frames = 0;
                self.native_state = 4;
            }
            4 => self.options_input(host)?,
            5 => {
                self.ui.frames += 1;
                let on = [31u16, 41, 61, 71, 91, 101, 131, 141, 151, 161, 171, 181, 191, 201, 211, 221, 231, 111];
                for c in FADED.into_iter().chain(on) {
                    self.ui_fade(ROW, c, -step);
                }
                if self.ui.frames == frames {
                    self.grid.layers.remove(&(ROW, 10));
                    self.grid.layers.remove(&(ROW, 11));
                    self.ui.frames = 0;
                    self.save_system(host)?;
                    match self.ui.from {
                        1 => self.native_state = 6,
                        2 => (self.native, self.native_state, self.ui.from) = (2, 3, 4),
                        f => bail!("YSTB 119 option screen opened from mode {f}"),
                    }
                }
            }
            6 => {
                let (m, n) = self.pace(8);
                self.ui_fade(200, 1, -16 * m);
                self.ui.frames += 1;
                if self.ui.frames == n {
                    self.ui.frames = 0;
                    (self.native, self.native_state, self.ui.from) = (1, 3, 4);
                }
            }
            s => bail!("YSTB 119 option state {s}"),
        }
        self.consume_clicks();
        Ok(())
    }

    fn options_input(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.options_show();
        let (left, right) = self.clicked();
        let mut close = false;
        let mut picked = None;
        for (i, &c) in TARGETS.iter().enumerate() {
            let on = self.ui_hit(host, ROW, c)? == Some(0);
            // Arrows and `back` light their `on` image while hovered.
            let lit = match i {
                0 => Some(30u16),
                6 => Some(40),
                7 => Some(60),
                13 => Some(70),
                14 => Some(90),
                20 => Some(100),
                21 => Some(110),
                _ => None,
            };
            if on != self.ui.option_hover[i] {
                self.ui.option_hover[i] = on;
                if let Some(b) = lit {
                    self.ui_alpha(ROW, b, if on { 0 } else { 256 });
                    self.ui_alpha(ROW, b + 1, if on { 256 } else { 0 });
                }
            }
            if on && left {
                picked = Some(i);
                break;
            }
        }
        if let Some(i) = picked {
            self.ui.option_hover = [false; 22];
            let (slider, item) = (i / 7, i % 7);
            if i == 21 {
                close = true;
            } else {
                let cur = self.options[slider];
                let new = match item {
                    0 => (cur - 1).max(1),
                    6 => (cur + 1).min(5),
                    g => g as i32,
                };
                if new != cur || (1..=5).contains(&item) {
                    match slider {
                        0 => {
                            self.options[0] = new;
                            self.options_music(host)?;
                        }
                        1 => self.options[1] = new,
                        _ => self.set_text_speed(new),
                    }
                    self.native_state = 3;
                }
                self.ui_se(host, "dat\\select.wav")?;
            }
        }
        // The engine tests every button each frame, so the hit maps are
        // ready before the first click.
        let mut hits = [false; BUTTONS.len()];
        for (b, &(c, _, _)) in BUTTONS.iter().enumerate() {
            hits[b] = self.ui_hit(host, ROW, c + 2)? == Some(0);
        }
        if picked.is_none() && left {
            for b in 0..BUTTONS.len() {
                if !hits[b] {
                    continue;
                }
                self.ui_se(host, "dat\\select.wav")?;
                self.ui.option_hover = [false; 22];
                self.native_state = 3;
                match b {
                    0..=2 => {
                        self.options[3] = b as i32 + 1;
                        self.set_var(1007, 0, b as i32 + 1)?;
                        self.retype_message();
                    }
                    3 | 4 => {
                        let face = b as i32 - 2;
                        if self.options[4] != face {
                            self.options[4] = face;
                            self.select_face(host)?;
                            self.retype_message();
                        }
                    }
                    5 | 6 => self.options[5] = b as i32 - 4,
                    7 | 8 => self.options[6] = b as i32 - 6,
                    9 => {
                        self.options[7] = 1;
                        self.set_var(1006, 0, 1)?;
                    }
                    _ => {
                        self.options[7] = 2;
                        let read = i32::from(self.read_before);
                        self.set_var(1006, 0, read)?;
                    }
                }
                break;
            }
        }
        if right || self.pad_edge(5) {
            close = true;
        }
        if close {
            self.ui_se(host, "dat\\cancel.wav")?;
            self.ui.frames = 0;
            self.native_state = 5;
            if self.ui.from == 1 {
                self.ui_alpha(196, 160, 256);
                self.ui_alpha(196, 161, 0);
                self.ui_alpha(196, 162, 0);
            }
        }
        Ok(())
    }
}
