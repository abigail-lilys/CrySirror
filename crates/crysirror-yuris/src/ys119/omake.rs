// SPDX-License-Identifier: MPL-2.0
//! Mode 8: the extras menu (row 205). Six buttons with the title menu's
//! off/on/glow set lead to the CG gallery (13), recollections (14),
//! fantasies (15), the sound room (9), the extra scenario list (12) and
//! back to the title. Each pick fades the music out over 300 ms and closes
//! behind the black curtain 205,256 (32 frames of +8), then raises the
//! target screen's own curtain.
use super::vm::Machine;
use anyhow::{Result, bail};
use crysirror_core::service::{AudioRequest, HostServices};

const ROW: u16 = 205;
/// Button columns, stems and `dword_481B90..` origins; the `on` images sit
/// at (−38, −8) (`back`: (−14, −8)).
const BUTTONS: [(u16, &str, (i32, i32)); 6] = [
    (10, "cg", (230, 164)),
    (50, "kaisou", (230, 209)),
    (90, "mousou", (230, 254)),
    (130, "sound", (230, 299)),
    (170, "another", (230, 344)),
    (210, "back", (260, 397)),
];
/// Closing state per button and the (mode, row) it opens.
const TARGETS: [(i32, i32, u16); 5] = [(7, 13, 208), (9, 14, 210), (8, 15, 209), (5, 9, 207), (6, 12, 206)];

impl Machine {
    fn omake_setup(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.consume_clicks();
        self.ui.hover = [false; 16];
        self.ui_load(host, "cg\\black.bmp", ROW, 256)?;
        self.ui_alpha(ROW, 256, 0);
        self.ui_load(host, "cg\\tip\\omake\\omake_bg.bmp", ROW, 1)?;
        self.ui_load(host, "cg\\tip\\omake\\omake_bg2.bmp", ROW, 2)?;
        self.ui_alpha(ROW, 1, 0);
        self.ui_alpha(ROW, 2, 0);
        for &(c, stem, at) in &BUTTONS {
            for (k, suffix) in ["off", "on", "on_light", "off_m", "on_m", "c"].iter().enumerate() {
                self.ui_load(host, &format!("cg\\tip\\omake\\{stem}_{suffix}.bmp"), ROW, c + k as u16)?;
            }
            let dx = if stem == "back" { 14 } else { 38 };
            self.ui_button(ROW, c, c + 3, at);
            self.ui_button(ROW, c + 1, c + 4, (at.0 - dx, at.1 - 8));
            self.ui_button(ROW, c + 2, c + 4, (at.0 - dx, at.1 - 8));
            self.ui_alpha(ROW, c + 3, 0);
            self.ui_alpha(ROW, c + 4, 0);
            if let Some(l) = self.layer(ROW, c + 5) {
                (l.x, l.y, l.alpha) = (at.0, at.1, 0);
            }
        }
        Ok(())
    }

    /// Mode 8.
    pub(super) fn omake(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.pulse(6);
        let glow = self.ui.pulses[6].0;
        match self.native_state {
            0 => {
                self.omake_setup(host)?;
                self.ui.frames = 0;
                self.native_state = 2;
            }
            2 => {
                for c in [2, 10, 50, 90, 130, 170, 210] {
                    self.ui_fade(ROW, c, 8);
                }
                self.ui.frames += 1;
                if self.ui.frames == 32 {
                    self.ui.frames = 0;
                    self.native_state = 3;
                }
            }
            3 => self.omake_input(host, glow)?,
            4..=9 => {
                self.ui_fade(ROW, 256, 8);
                self.ui.frames += 1;
                if self.ui.frames == 32 {
                    self.ui.frames = 0;
                    self.ui_del_row(ROW);
                    if self.native_state == 4 {
                        // Back to the title over its background.
                        self.ui_load(host, "cg\\bg\\bbell_ex2.bmp", 10, 1)?;
                        self.ui_alpha(10, 1, 256);
                        self.ui_load(host, "cg\\black.bmp", 200, 1)?;
                        self.ui_alpha(200, 1, 256);
                        for l in self.grid.layers.range_mut((195, 0)..(196, 0)).map(|(_, l)| l) {
                            l.alpha = 256;
                        }
                        (self.native, self.native_state, self.ui.from) = (1, 0, 8);
                    } else {
                        let &(_, mode, row) = TARGETS.iter().find(|t| t.0 == self.native_state).unwrap();
                        self.ui_load(host, "cg\\black.bmp", row, 256)?;
                        self.ui_alpha(row, 256, 256);
                        (self.native, self.native_state, self.ui.from) = (mode, 0, 8);
                    }
                }
            }
            99 => {
                self.ui.frames += 1;
                if self.ui.frames == 32 {
                    self.ui.frames = 0;
                    self.native_state = 3;
                }
            }
            s => bail!("YSTB 119 extras menu state {s}"),
        }
        Ok(())
    }

    fn omake_input(&mut self, host: &mut dyn HostServices, glow: i32) -> Result<()> {
        let (left, right) = self.clicked();
        let mut pick = None;
        for (b, &(c, _, _)) in BUTTONS.iter().enumerate() {
            let on = self.ui_hit(host, ROW, c + 5)? == Some(0);
            if on {
                self.ui.hover[b] = true;
                self.ui_alpha(ROW, c, 0);
                self.ui_alpha(ROW, c + 1, 256);
                self.ui_alpha(ROW, c + 2, glow);
                if left {
                    self.ui.hover = [false; 16];
                    pick = Some(b);
                    break;
                }
            } else if self.ui.hover[b] {
                self.ui.hover[b] = false;
                self.ui_alpha(ROW, c, 256);
                self.ui_alpha(ROW, c + 1, 0);
                self.ui_alpha(ROW, c + 2, 0);
            }
        }
        let back = pick == Some(5) || right || self.pad_edge(5);
        if let Some(b) = pick.filter(|&b| b < 5) {
            // Fade the music out over 300 ms from the music option's level.
            host.submit_audio(self.id, AudioRequest::SetGain { channel: super::vm::BGM_CHANNEL, gain: 0.0, fade_ms: 300.0 })?;
            self.bgm_gain = 0.0;
            self.ui_se(host, "dat\\select.wav")?;
            self.ui.frames = 0;
            self.native_state = [7, 9, 8, 5, 6][b];
        } else if back {
            self.ui_se(host, "dat\\cancel.wav")?;
            self.ui.frames = 0;
            self.native_state = 4;
        }
        self.consume_clicks();
        Ok(())
    }
}
