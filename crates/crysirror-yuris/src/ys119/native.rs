// SPDX-License-Identifier: MPL-2.0
//! The engine's built-in screens (`sub_405F8C`), selected by the ZZZ_*
//! commands: mode 1 is the title menu, which runs beside the script.
//!
//! Screens are drawn with ordinary grid layers on reserved rows (196 title
//! buttons, 222 dialogs, 200 the script's fade curtain) and talk to the
//! scripts through global variables (`@01000(n)` results, `@01007` the
//! animation speed 1..3). Buttons use an off/on/glow image set with black
//! masks and a hit map whose black pixels are the button area.
use super::{
    gfx::{self, Layer, Picture},
    vm::Machine,
};
use anyhow::{Context, Result, bail};
use crysirror_core::{
    image_processing::{ImageInput, ImageJob, ImageProcessState, ImageResource},
    path::{Mount, VfsPath},
    service::{AudioAsset, AudioParameters, AudioRequest, HostServices},
};
use std::{collections::BTreeMap, sync::Arc};

const SE_CHANNEL: u32 = 0x7920;
/// `dword_481C68..`: end-check dialog, yes and no button positions.
const END_DIALOG: [(i32, i32); 3] = [(100, 130), (224, 270), (336, 270)];
/// Title buttons: grid column base and image stem.
const TITLE: [(u16, &str); 5] = [(10, "start"), (60, "continue"), (160, "option"), (110, "omake"), (210, "exit")];

/// The pending SELECT: result slot `@01004(@01005, id)`, choices, pick.
#[derive(Clone, Debug, Default)]
pub(super) struct Choice {
    pub id: i32,
    pub count: i32,
    pub texts: Vec<String>,
    pub picked: i32,
}

#[derive(Default)]
pub(super) struct Ui {
    pub choice: Choice,
    /// Option screen hover flags (`dword_486900`).
    pub(super) option_hover: [bool; 22],
    /// Sound room: current track and player state (1 stopped, 3 playing).
    pub(super) sound: (i32, i32),
    /// CG gallery: page, slot and (picture shown, pictures loaded).
    pub(super) cg: (usize, usize, (u16, u16)),
    /// Gallery hover flags and the scene picked (`dword_4871E8/487248`).
    pub(super) gallery_hover: [bool; 13],
    pub(super) picked_scene: i32,
    /// Save and load screens (modes 6/7).
    pub slots: super::slots::Slots,
    /// Choice screen glow (`dword_486B44/40`, kept by the engine).
    pub(super) choice_glow: i32,
    pub(super) choice_glow_down: bool,
    /// Window origin y of the choice screen (`dword_677480`).
    pub(super) choice_y: i32,
    /// `dword_486884/80`: the hover glow pulse, 0..128 and back.
    pub(super) glow: i32,
    pub(super) glow_down: bool,
    /// `dword_7505AC`: frames in the current state.
    pub(super) frames: i32,
    /// `dword_7505B0`: which screen returned to this one.
    pub from: i32,
    /// `dword_486840`: per-button hover flags.
    pub(super) hover: [bool; 16],
    /// Title button origins (`dword_750584..`).
    pub(super) origins: [(i32, i32); 5],
    /// Per-screen glow pulses (value, falling).
    pub(super) pulses: [(i32, bool); 8],
    /// ZZZ_MENU's own glow pulse (`dword_48725C/58`) and hover flags.
    pub(super) menu_glow: i32,
    pub(super) menu_glow_down: bool,
    pub(super) menu_hover: [bool; 16],
    pub(super) pixels: BTreeMap<String, Arc<dyn ImageResource>>,
    pub(super) decoding: BTreeMap<String, ImageJob>,
}

impl Machine {
    pub(super) fn layer(&mut self, no: u16, no2: u16) -> Option<&mut Layer> {
        self.grid.layers.get_mut(&(no, no2))
    }
    /// `sub_46952C`: replace a slot with a bitmap.
    pub(super) fn ui_load(&mut self, host: &mut dyn HostServices, file: &str, no: u16, no2: u16) -> Result<()> {
        let path = self.resolve(host, file)?;
        let size = host.image_size(self.id, &path)?.map(|v| v as i32);
        self.grid.insert((no, no2), Layer::new(Picture::Image(path), size))?;
        self.redraw = true;
        Ok(())
    }
    pub(super) fn ui_del_row(&mut self, no: u16) {
        self.grid.layers.retain(|&(n, _), _| n != no);
        self.redraw = true;
    }
    /// Place a button image at `at`, masked by `mask`, hidden.
    pub(super) fn ui_button(&mut self, no: u16, no2: u16, mask: u16, at: (i32, i32)) {
        if let Some(l) = self.layer(no, no2) {
            l.mask = (i32::from(no), i32::from(mask));
            l.alpha = 0;
            (l.x, l.y) = at;
        }
    }
    pub(super) fn ui_alpha(&mut self, no: u16, no2: u16, a: i32) {
        if let Some(l) = self.layer(no, no2) {
            l.alpha = a;
        }
        self.redraw = true;
    }
    /// Raise (or with a negative step lower) a layer's opacity within 0..256.
    pub(super) fn ui_fade(&mut self, no: u16, no2: u16, step: i32) {
        if let Some(l) = self.layer(no, no2) {
            let a = l.alpha + step;
            if (0..=256).contains(&a) {
                l.alpha = a;
            }
        }
        self.redraw = true;
    }
    /// `sub_42F2A0`: the hit map's color under the pointer, or -1 outside;
    /// None while the shared decoder prepares the map.
    pub(super) fn ui_hit(&mut self, host: &mut dyn HostServices, no: u16, no2: u16) -> Result<Option<i32>> {
        let Some(l) = self.grid.layers.get(&(no, no2)) else {
            return Ok(Some(-1));
        };
        let (x, y) = (self.pointer.0 - l.x, self.pointer.1 - l.y);
        if x < 0 || y < 0 || x >= l.w || y >= l.h {
            return Ok(Some(-1));
        }
        let (Picture::Image(asset) | Picture::Generated(asset)) = l.picture.clone() else {
            return Ok(Some(0));
        };
        if let Some(image) = self.ui.pixels.get(&asset) {
            let [r, g, b, _] = image.pixel_at([x as u32, y as u32])?.context("YSTB 119 hit map pixel")?;
            return Ok(Some(i32::from_be_bytes([0, r, g, b])));
        }
        self.decode(host, &asset)?;
        Ok(None)
    }
    pub(super) fn decode(&mut self, host: &mut dyn HostServices, asset: &str) -> Result<()> {
        if let Some(job) = self.ui.decoding.get_mut(asset) {
            match job.poll()? {
                ImageProcessState::Pending => {}
                ImageProcessState::Failed(e) => bail!("YSTB 119 hit map {asset}: {e}"),
                ImageProcessState::Ready(image) => {
                    self.ui.decoding.remove(asset);
                    if self.ui.pixels.len() >= 64 {
                        self.ui.pixels.pop_first();
                    }
                    self.ui.pixels.insert(asset.to_owned(), image);
                }
            }
            return Ok(());
        }
        let images = host.image_metadata(self.id)?;
        let size = images.size(asset)?;
        let fingerprint = images.fingerprint(asset)?;
        let job = images.begin_process(
            ImageInput::Asset { path: asset.into(), size, fingerprint: Some(fingerprint) },
            Arc::from(&b"[]"[..]),
        )?;
        self.ui.decoding.insert(asset.to_owned(), job);
        Ok(())
    }
    /// `sub_41FEF0(2, file)`: a menu sound on the effect channel.
    pub(super) fn ui_se(&mut self, host: &mut dyn HostServices, file: &str) -> Result<()> {
        let path = self.resolve(host, file)?;
        // `sub_41FEF0` sets system sounds to the music option's level.
        let gain = self.effect_gain(0);
        self.play(
            host,
            AudioRequest::PlayAsset {
                channel: SE_CHANNEL,
                source: AudioAsset { path: VfsPath::new(Mount::Asset, &path)?, frame_limit: None },
                intro: None,
                parameters: AudioParameters { gain, ..Default::default() },
            },
            vec![],
        )?;
        Ok(())
    }
    /// `sub_421BE8`: stop the music player.
    pub(super) fn stop_bgm(&mut self, host: &mut dyn HostServices) -> Result<()> {
        host.submit_audio(self.id, AudioRequest::Stop { channel: super::vm::BGM_CHANNEL, fade_ms: 0.0 })?;
        self.bgm_playing = false;
        Ok(())
    }
    /// The extras menus' `bgm\OP2.ogg`, looped at the music option's level.
    pub(super) fn play_menu_bgm(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.play_track(host, "bgm\\OP2.ogg")
    }
    /// Play a music file looped at the music option's level (`sub_421B6C`).
    pub(super) fn play_track(&mut self, host: &mut dyn HostServices, file: &str) -> Result<()> {
        self.stop_bgm(host)?;
        let path = self.resolve(host, file)?;
        self.bgm = Some(path.clone());
        self.bgm_loop = true;
        self.bgm_gain = self.music_gain();
        self.play(
            host,
            AudioRequest::PlayAsset {
                channel: super::vm::BGM_CHANNEL,
                source: AudioAsset { path: VfsPath::new(Mount::Asset, &path)?, frame_limit: None },
                intro: None,
                parameters: AudioParameters { gain: self.bgm_gain, looping: true, ..Default::default() },
            },
            vec![],
        )?;
        self.bgm_playing = true;
        Ok(())
    }
    pub(super) fn var(&self, id: u32, index: i64) -> i32 {
        let ix = if self.store.dims(id).is_ok_and(|d| d.is_empty()) { vec![] } else { vec![index] };
        self.store.int(id, &ix).unwrap_or(0) as i32
    }
    pub(super) fn set_var(&mut self, id: u32, index: i64, v: i32) -> Result<()> {
        let ix = if self.store.dims(id)?.is_empty() { vec![] } else { vec![index] };
        self.store.assign(id, &ix, 0, i64::from(v), 0.0)
    }
    /// `@01007`: the configured animation speed, 1 (slow) to 3.
    pub(super) fn speed(&self) -> i32 {
        self.var(1007, 0).clamp(1, 3)
    }
    /// A fade of `frames` ticks at speed 1, shortened by the speed setting:
    /// returns (step multiplier, ticks).
    pub(super) fn pace(&self, frames: i32) -> (i32, i32) {
        match self.speed() {
            1 => (1, frames),
            2 => (2, frames / 2),
            _ => (4, frames / 4),
        }
    }

    /// One native-screen tick. Returns false while a hit map decodes.
    pub fn native_tick(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let pending: Vec<String> = self.ui.decoding.keys().cloned().collect();
        for asset in pending {
            self.decode(host, &asset)?;
        }
        match self.native {
            1 => self.title(host)?,
            2 => self.side_menu(host)?,
            3 => self.hide_window()?,
            5 => self.choice(host)?,
            6 | 7 => self.slots(host)?,
            4 => self.options_screen(host)?,
            8 => self.omake(host)?,
            9 => self.sound_room(host)?,
            10 => self.backlog_screen(host)?,
            12 => self.another(host)?,
            13 => self.cg_gallery(host)?,
            14 | 15 => self.gallery_screen(host)?,
            n => bail!("YSTB 119 native screen {n} (state {}) is not implemented yet", self.native_state),
        }
        Ok(())
    }

    /// Advance glow pulse `i` by 6 between 0 and 128.
    pub(super) fn pulse(&mut self, i: usize) {
        let (g, down) = &mut self.ui.pulses[i];
        if *down {
            if *g - 6 <= 0 {
                *g = 0;
                *down = false;
            } else {
                *g -= 6;
            }
        } else if *g + 6 < 128 {
            *g += 6;
        } else {
            *g = 128;
            *down = true;
        }
    }
    pub(super) fn glow(&mut self) {
        if self.ui.glow_down {
            if self.ui.glow - 6 <= 0 {
                self.ui.glow = 0;
                self.ui.glow_down = false;
            } else {
                self.ui.glow -= 6;
            }
        } else if self.ui.glow + 6 < 128 {
            self.ui.glow += 6;
        } else {
            self.ui.glow = 128;
            self.ui.glow_down = true;
        }
    }

    /// Hover a button set at column `c` of `row` by its hit map `hit`;
    /// returns whether the pointer is on it.
    pub(super) fn hover(&mut self, host: &mut dyn HostServices, i: usize, row: u16, c: [u16; 3], hit: u16) -> Result<bool> {
        let on = self.ui_hit(host, row, hit)? == Some(0);
        if !on {
            if self.ui.hover[i] {
                self.ui.hover[i] = false;
                self.ui_alpha(row, c[0], 256);
                self.ui_alpha(row, c[1], 0);
                self.ui_alpha(row, c[2], 0);
            }
        } else {
            self.ui.hover[i] = true;
            self.ui_alpha(row, c[0], 0);
            self.ui_alpha(row, c[1], 256);
            self.ui_alpha(row, c[2], self.ui.glow);
        }
        Ok(on)
    }

    pub(super) fn title(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.glow();
        let (left, right) = self.clicked();
        match self.native_state {
            0 | 1 => {
                if self.native_state == 0 {
                    self.ui.hover = [false; 16];
                    self.set_var(1048, 0, 0)?;
                    self.set_var(1017, 0, 0)?;
                    let cleared = (1..=6).map(|i| self.var(1003, i)).sum::<i32>() > 0;
                    // start, continue, option, omake (off screen unless a
                    // route was cleared), exit.
                    self.ui.origins = if cleared {
                        [(228, 220), (228, 268), (228, 316), (228, 364), (228, 412)]
                    } else {
                        [(228, 235), (228, 285), (228, 335), (1000, 1000), (228, 385)]
                    };
                }
                for (b, &(c, stem)) in TITLE.iter().enumerate() {
                    for (k, suffix) in ["off", "on", "on_light", "off_m", "on_m", "c"].iter().enumerate() {
                        self.ui_load(host, &format!("cg\\tip\\title\\{stem}_{suffix}.bmp"), 196, c + k as u16)?;
                    }
                    let (x, y) = self.ui.origins[b];
                    self.ui_button(196, c, c + 3, (x, y));
                    self.ui_button(196, c + 1, c + 4, (x - 38, y - 8));
                    self.ui_button(196, c + 2, c + 4, (x - 38, y - 8));
                    self.ui_alpha(196, c + 3, 0);
                    self.ui_alpha(196, c + 4, 0);
                    self.ui_alpha(196, c + 5, 0);
                    if let Some(l) = self.layer(196, c + 5) {
                        (l.x, l.y) = (x, y);
                    }
                    if let Some(Picture::Image(hit)) = self.grid.layers.get(&(196, c + 5)).map(|l| l.picture.clone()) {
                        self.decode(host, &hit)?;
                    }
                }
                self.ui.frames = 0;
                self.native_state = if self.ui.from == 8 { 99 } else { 2 };
            }
            2 => {
                for &(c, _) in &TITLE {
                    self.ui_fade(196, c, 32);
                }
                if self.ui.frames == 7 {
                    self.ui.frames = 0;
                    self.native_state = 3;
                } else {
                    self.ui.frames += 1;
                }
            }
            3 => {
                for (b, &(c, _)) in TITLE.iter().enumerate() {
                    if self.hover(host, b, 196, [c, c + 1, c + 2], c + 5)? && left {
                        self.ui_se(host, "dat\\select.wav")?;
                        self.ui.hover = [false; 16];
                        self.ui.frames = 0;
                        match b {
                            0 => self.native_state = 9,
                            1 => self.native_state = 20,
                            2 => self.native_state = 10,
                            3 => self.native_state = 11,
                            _ => self.end_dialog(host)?,
                        }
                        break;
                    }
                }
            }
            4 => {
                self.ui.frames += 1;
                let (m, n) = self.pace(4);
                self.ui_fade(200, 1, 32 * m);
                for c in [10, 20, 30] {
                    self.ui_fade(222, c, 64 * m);
                }
                if self.ui.frames == n {
                    self.ui.frames = 0;
                    self.native_state = 5;
                }
            }
            5 => {
                let yes = self.hover(host, 0, 222, [20, 21, 25], 24)? && left;
                let mut no = self.hover(host, 1, 222, [30, 31, 35], 34)? && left;
                no |= right;
                if yes {
                    self.ui_se(host, "dat\\select.wav")?;
                    self.ui_alpha(222, 21, 0);
                    self.ui_alpha(222, 25, 0);
                    self.ui.frames = 0;
                    self.native_state = 7;
                } else if no {
                    self.ui_se(host, "dat\\cancel.wav")?;
                    self.ui_alpha(222, 31, 0);
                    self.ui_alpha(222, 35, 0);
                    self.ui.frames = 0;
                    self.native_state = 6;
                    self.ui_alpha(196, 210, 256);
                    self.ui_alpha(196, 211, 0);
                    self.ui_alpha(196, 212, 0);
                }
            }
            6 | 7 => {
                self.ui.frames += 1;
                let (m, n) = self.pace(4);
                if self.native_state == 6 {
                    self.ui_fade(200, 1, -32 * m);
                }
                for c in [10, 20, 30] {
                    self.ui_fade(222, c, -64 * m);
                }
                if self.ui.frames == n {
                    self.ui.frames = 0;
                    if self.native_state == 6 {
                        self.ui_del_row(222);
                        self.native_state = 3;
                    } else {
                        self.native_state = 8;
                    }
                }
            }
            8 => {
                self.ui_fade(200, 1, 4);
                self.ui.frames += 1;
                if self.ui.frames == 32 {
                    self.native = 0;
                    self.native_state = 0;
                    self.halted = true;
                }
            }
            9 => {
                self.ui_fade(200, 1, 4);
                self.ui.frames += 1;
                if self.ui.frames == 64 {
                    host.submit_audio(self.id, AudioRequest::Stop { channel: super::vm::BGM_CHANNEL, fade_ms: 0.0 })?;
                    self.ui_del_row(195);
                    self.ui_del_row(196);
                    self.ui_alpha(200, 1, 0);
                    self.ui_load(host, "cg\\black.bmp", 10, 1)?;
                    let p = self.positions[0];
                    self.resume(host, p)?;
                    self.native = 0;
                    self.native_state = 0;
                    self.set_var(1000, 15, 1)?;
                }
            }
            10 | 11 | 20 => {
                self.ui.frames += 1;
                let (m, n) = self.pace(if self.native_state == 11 { 32 } else { 8 });
                self.ui_fade(200, 1, if self.native_state == 11 { 8 } else { 16 } * m);
                if self.ui.frames == n {
                    self.ui.frames = 0;
                    self.ui.from = 1;
                    self.native = match self.native_state {
                        10 => 4,
                        20 => 7,
                        _ => {
                            self.ui_del_row(196);
                            for l in self.grid.layers.range_mut((195, 0)..(196, 0)).map(|(_, l)| l) {
                                l.alpha = 0;
                            }
                            8
                        }
                    };
                    self.native_state = 0;
                }
            }
            99 => {
                self.ui.frames += 1;
                let (m, n) = self.pace(32);
                self.ui_fade(200, 1, -8 * m);
                if self.ui.frames == n {
                    self.ui.frames = 0;
                    self.native_state = 2;
                }
            }
            s => bail!("YSTB 119 title state {s}"),
        }
        self.consume_clicks();
        Ok(())
    }

    /// `sub_43D0A8` (ZZZ_MENU), polled by the scripted line-end loop: a
    /// click or decide finishes the typing or releases the line; a right
    /// click or cancel opens the system menu; wheel up opens the backlog;
    /// the text window buttons on row 140 open the menu, save screen,
    /// backlog, or (with @01006) start skip mode.
    pub fn zzz_menu(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.ui.menu_glow_down {
            if self.ui.menu_glow - 6 <= 0 {
                self.ui.menu_glow = 0;
                self.ui.menu_glow_down = false;
            } else {
                self.ui.menu_glow -= 6;
            }
        } else if self.ui.menu_glow + 6 < 128 {
            self.ui.menu_glow += 6;
        } else {
            self.ui.menu_glow = 128;
            self.ui.menu_glow_down = true;
        }
        let (left, _) = self.clicked();
        if left || self.pad_edge(4) {
            if !self.text.pending() {
                self.text_stop = false;
                self.text_instant = false;
                self.text.last_ms = 0;
            } else {
                self.text_instant = true;
                self.consume_clicks();
            }
        }
        let (_, right) = self.clicked();
        if right || self.pad_edge(5) {
            self.consume_clicks();
            if self.options[6] == 1 {
                self.native = 3;
            } else {
                self.ui_se(host, "dat\\select.wav")?;
                self.native = 2;
            }
            self.ui.from = 0;
            self.native_state = 0;
            return Ok(());
        }
        let mut choice = None;
        if self.keyboard && self.wheel_up() {
            choice = Some(2);
        } else {
            let skip = self.var(1006, 0) > 0;
            if !skip {
                self.set_var(1017, 0, 0)?;
                self.ui_alpha(140, 30, 0);
                self.ui_alpha(140, 32, 0);
            }
            let last = if skip { 3 } else { 2 };
            for b in 0..=last {
                let c = 10 * (b as u16 + 1);
                let on = self.ui_hit(host, 140, c + 1)? == Some(0);
                if !on {
                    if self.ui.menu_hover[b] {
                        self.ui.menu_hover[b] = false;
                        if b < 3 {
                            self.ui_alpha(140, c, 0);
                            self.ui_alpha(140, c + 2, 0);
                        }
                    }
                } else {
                    self.ui.menu_hover[b] = true;
                    if b < 3 {
                        self.ui_alpha(140, c, 256);
                        self.ui_alpha(140, c + 2, self.ui.menu_glow);
                    }
                    if self.clicked().0 {
                        self.ui_se(host, "dat\\select.wav")?;
                        self.ui.menu_hover = [false; 16];
                        choice = Some(b);
                        break;
                    }
                }
            }
        }
        let Some(b) = choice else {
            return Ok(());
        };
        self.consume_clicks();
        if b < 3 {
            let c = 10 * (b as u16 + 1);
            self.ui_alpha(140, c, 0);
            self.ui_alpha(140, c + 2, 0);
            self.native = [2, 3, 10][b];
            self.ui.from = 0;
            self.native_state = 0;
        } else {
            self.ui_alpha(140, 40, 256);
            if self.var(1017, 0) == 0 {
                self.set_var(1017, 0, 1)?;
            }
            self.native = 0;
            self.ui.from = 0;
            self.native_state = 0;
        }
        Ok(())
    }

    /// The text-window buttons (menu, save, backlog) and right click while a
    /// screen such as the choice list waits; `from` names the screen to
    /// return to. Returns true when another screen was opened.
    pub(super) fn window_buttons(&mut self, host: &mut dyn HostServices, from: i32, glow: i32) -> Result<bool> {
        let (left, right) = self.clicked();
        if right || self.pad_edge(5) {
            self.native = if self.options[6] == 1 { 3 } else { 2 };
            self.ui.from = from;
            self.native_state = 0;
            return Ok(true);
        }
        let mut pick = None;
        if self.keyboard && self.wheel_up() {
            pick = Some(2);
        } else {
            if self.var(1006, 0) <= 0 {
                self.set_var(1017, 0, 0)?;
            }
            for b in 0..3usize {
                let c = 10 * (b as u16 + 1);
                if self.ui_hit(host, 140, c + 1)? != Some(0) {
                    if self.ui.menu_hover[b] {
                        self.ui.menu_hover[b] = false;
                        self.ui_alpha(140, c, 0);
                        self.ui_alpha(140, c + 2, 0);
                    }
                } else {
                    self.ui.menu_hover[b] = true;
                    self.ui_alpha(140, c, 256);
                    self.ui_alpha(140, c + 2, glow);
                    if left {
                        self.ui_se(host, "dat\\select.wav")?;
                        self.ui.menu_hover = [false; 16];
                        pick = Some(b);
                        break;
                    }
                }
            }
        }
        let Some(b) = pick else {
            return Ok(false);
        };
        let c = 10 * (b as u16 + 1);
        self.ui_alpha(140, c, 0);
        self.ui_alpha(140, c + 2, 0);
        self.native = [2, 3, 10][b];
        self.ui.from = from;
        self.native_state = 0;
        Ok(true)
    }

    /// Mode 5: the choice list of SELECT.
    pub(super) fn choice(&mut self, host: &mut dyn HostServices) -> Result<()> {
        if self.ui.choice_glow_down {
            if self.ui.choice_glow - 6 <= 0 {
                self.ui.choice_glow = 0;
                self.ui.choice_glow_down = false;
            } else {
                self.ui.choice_glow -= 6;
            }
        } else if self.ui.choice_glow + 6 < 128 {
            self.ui.choice_glow += 6;
        } else {
            self.ui.choice_glow = 128;
            self.ui.choice_glow_down = true;
        }
        let n = self.ui.choice.count;
        match self.native_state {
            0 => {
                self.consume_clicks();
                self.set_var(1017, 0, 0)?;
                self.ui_alpha(140, 40, 0);
                self.ui.hover = [false; 16];
                if (2..=6).contains(&n) {
                    self.ui_load(host, &format!("cg\\tip\\select\\{n}a.bmp"), 145, 10)?;
                    self.ui_load(host, &format!("cg\\tip\\select\\{n}a_m.bmp"), 145, 11)?;
                }
                self.ui.choice_y = -14 * n + 192;
                self.ui_button(145, 10, 11, (136, self.ui.choice_y));
                self.ui_alpha(145, 11, 0);
                for k in 0..6u16 {
                    let at = (158, -14 * n + 201 + 26 * i32::from(k));
                    self.ui_load(host, "cg\\tip\\select\\mask1.bmp", 145, 20 + 10 * k)?;
                    self.ui_load(host, "cg\\tip\\select\\mask1_m.bmp", 145, 21 + 10 * k)?;
                    for c in [20 + 10 * k, 21 + 10 * k] {
                        if let Some(l) = self.layer(145, c) {
                            l.alpha = 0;
                            (l.x, l.y) = at;
                        }
                    }
                }
                self.ui.frames = 0;
                self.native_state = 1;
            }
            1 => self.native_state = 2,
            2 => {
                self.ui.frames += 1;
                let (step, ticks) = match self.speed() {
                    1 => (16, 16),
                    2 => (32, 8),
                    _ => (64, 4),
                };
                self.ui_fade(145, 10, step);
                if self.ui.frames == ticks {
                    // The choices are typed straight into the text layer.
                    let y0 = self.ui.choice_y;
                    if let Ok(l) = self.grid.get_mut(self.text_layer) {
                        for (k, t) in self.ui.choice.texts.iter().take(n as usize).enumerate() {
                            for (i, ch) in t.chars().enumerate() {
                                l.glyphs.push(gfx::Glyph {
                                    ch,
                                    x: 130 + 20 * i as i32,
                                    y: y0 + 26 * k as i32 + 10,
                                    size: 22,
                                    color: 0xFF_FFFF,
                                });
                            }
                        }
                    }
                    self.redraw = true;
                    self.ui.frames = 0;
                    self.native_state = 3;
                }
            }
            3 => {
                let left = self.clicked().0;
                let mut picked = 0;
                for k in 0..n.clamp(0, 6) as usize {
                    let bar = 20 + 10 * k as u16;
                    if self.ui_hit(host, 145, bar + 1)? != Some(0) {
                        if self.ui.hover[k] {
                            self.ui.hover[k] = false;
                            self.ui_alpha(145, bar, 0);
                        }
                    } else {
                        if !self.ui.hover[k] {
                            self.ui.hover[k] = true;
                            self.ui_alpha(145, bar, 256);
                        }
                        if left {
                            self.ui.hover = [false; 16];
                            picked = k as i32 + 1;
                        }
                    }
                }
                self.ui.choice.picked = picked;
                if picked > 0 {
                    self.ui_alpha(145, 10 + 10 * picked as u16, 0);
                    self.ui.frames = 0;
                    self.native_state = 4;
                } else {
                    let glow = self.ui.choice_glow;
                    self.window_buttons(host, 5, glow)?;
                }
            }
            4 => {
                self.reset_text();
                self.ui.frames = 0;
                self.native_state = 5;
            }
            5 => {
                self.ui.frames += 1;
                let (m, ticks) = self.pace(8);
                self.ui_fade(145, 10, -32 * m);
                if self.ui.frames == ticks {
                    self.ui.frames = 0;
                    self.native_state = 6;
                }
            }
            6 => {
                self.ui_del_row(145);
                self.native = 0;
                self.native_state = 0;
                self.ui.frames = 0;
                self.text_stop = false;
                self.set_var(1040, 0, 0)?;
                let row = i64::from(self.var(1005, 0));
                let id = i64::from(self.ui.choice.id);
                self.store.assign(1004, &[row, id], 0, i64::from(self.ui.choice.picked), 0.0)?;
            }
            s => bail!("YSTB 119 choice state {s}"),
        }
        self.consume_clicks();
        Ok(())
    }

    /// Step the speed-paced fade of the current state: each (row, column,
    /// step) moves by step x m (m = 1, 2, 4 for speeds 1..3) when the result
    /// stays within 0..256; returns true after `frames / m` ticks.
    pub(super) fn fades(&mut self, list: &[(u16, u16, i32)], frames: i32) -> bool {
        let (m, n) = self.pace(frames);
        self.ui.frames += 1;
        for &(no, no2, step) in list {
            if let Some(l) = self.layer(no, no2) {
                let a = l.alpha + step * m;
                if (0..=256).contains(&a) {
                    l.alpha = a;
                }
            }
        }
        self.redraw = true;
        if self.ui.frames == n {
            self.ui.frames = 0;
            return true;
        }
        false
    }
    pub(super) fn set_visible(&mut self, rows: &[u16], visible: bool) {
        for l in self.grid.layers.iter_mut().filter(|((no, _), _)| rows.contains(no)).map(|(_, l)| l) {
            l.visible = visible;
        }
        self.redraw = true;
    }
    /// Load an off/on/glow button with its mask (also the hit map) at `at`.
    pub(super) fn ui_button_set(&mut self, host: &mut dyn HostServices, row: u16, c: u16, files: [&str; 4], at: (i32, i32)) -> Result<()> {
        // files: off, on, glow, mask; columns c, c+1, c+3, c+2.
        self.ui_load(host, files[0], row, c)?;
        self.ui_load(host, files[1], row, c + 1)?;
        self.ui_load(host, files[2], row, c + 3)?;
        self.ui_load(host, files[3], row, c + 2)?;
        for k in [c, c + 1, c + 3] {
            self.ui_button(row, k, c + 2, at);
        }
        if let Some(l) = self.layer(row, c + 2) {
            l.alpha = 0;
            (l.x, l.y) = at;
        }
        Ok(())
    }
    /// A two-button yes/no dialog on `row` (dialog 10/11, yes 20.., no 30..).
    pub(super) fn ui_yes_no(&mut self, host: &mut dyn HostServices, row: u16, dir: &str, dialog: &str, at: [(i32, i32); 3]) -> Result<()> {
        self.ui_load(host, &format!("cg\\tip\\{dialog}\\dialog.bmp"), row, 10)?;
        self.ui_load(host, &format!("cg\\tip\\{dialog}\\dialog_m.bmp"), row, 11)?;
        self.ui_button(row, 10, 11, at[0]);
        self.ui_alpha(row, 11, 0);
        for (base, name, pos) in [(20u16, "yes", at[1]), (30, "no", at[2])] {
            self.ui_load(host, &format!("cg\\tip\\{dir}\\{name}1.bmp"), row, base)?;
            self.ui_load(host, &format!("cg\\tip\\{dir}\\{name}2.bmp"), row, base + 1)?;
            self.ui_load(host, &format!("cg\\tip\\{dir}\\{name}3.bmp"), row, base + 5)?;
            self.ui_load(host, &format!("cg\\tip\\{dir}\\{name}1_m.bmp"), row, base + 2)?;
            self.ui_load(host, &format!("cg\\tip\\{dir}\\{name}2_m.bmp"), row, base + 3)?;
            self.ui_load(host, &format!("cg\\tip\\{dir}\\{name}_m.bmp"), row, base + 4)?;
            self.ui_button(row, base, base + 2, pos);
            self.ui_button(row, base + 1, base + 3, pos);
            self.ui_button(row, base + 5, base + 3, pos);
            self.ui_alpha(row, base + 2, 0);
            self.ui_alpha(row, base + 3, 0);
            if let Some(l) = self.layer(row, base + 4) {
                l.alpha = 0;
                (l.x, l.y) = pos;
            }
        }
        Ok(())
    }
    /// Yes/no hover on `row`; returns Some(true) for yes, Some(false) for no
    /// or a cancel.
    pub(super) fn ui_yes_no_pick(&mut self, host: &mut dyn HostServices, row: u16, glow: i32) -> Result<Option<bool>> {
        let left = self.clicked().0;
        let saved = self.ui.glow;
        self.ui.glow = glow;
        let yes = self.hover(host, 0, row, [20, 21, 25], 24)? && left;
        let no = self.hover(host, 1, row, [30, 31, 35], 34)? && left;
        self.ui.glow = saved;
        let cancel = self.clicked().1 || self.pad_edge(5);
        Ok(if yes {
            Some(true)
        } else if no || cancel {
            Some(false)
        } else {
            None
        })
    }

    /// Mode 2: the side menu (save, load, options, title or menu).
    pub(super) fn side_menu(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.pulse(0);
        let context = self.var(1048, 0);
        let na = context == 1 || context == 2;
        let glow = self.ui.pulses[0].0;
        match self.native_state {
            0 => {
                self.consume_clicks();
                self.ui.hover = [false; 16];
                self.ui.menu_hover = [false; 16];
                for c in [10, 20, 30] {
                    self.ui_alpha(140, c, 0);
                }
                self.ui_load(host, "cg\\tip\\submenu\\dialog.bmp", 220, 10)?;
                self.ui_load(host, "cg\\tip\\submenu\\dialog_m.bmp", 220, 11)?;
                self.ui_button(220, 10, 11, (212, 89));
                self.ui_alpha(220, 11, 0);
                let sub = |n: &str| format!("cg\\tip\\submenu\\{n}.bmp");
                self.ui_button_set(host, 220, 20, [&sub("option"), &sub("option2"), &sub("option3"), &sub("option_m")], (246, 218))?;
                let save = if na { "save_NA" } else { "save" };
                self.ui_button_set(host, 220, 30, [&sub(save), &sub("save2"), &sub("save3"), &sub("save_m")], (246, 142))?;
                let load = if na { "load_NA" } else { "load" };
                self.ui_button_set(host, 220, 40, [&sub(load), &sub("load2"), &sub("load3"), &sub("load_m")], (246, 180))?;
                let last = if (1..=3).contains(&context) { "menu" } else { "title" };
                self.ui_button_set(
                    host,
                    220,
                    50,
                    [&sub(last), &sub(&format!("{last}2")), &sub(&format!("{last}3")), &sub(&format!("{last}_m"))],
                    (246, 256),
                )?;
                self.ui.frames = 0;
                self.native_state = 1;
            }
            1 => self.native_state = 2,
            2 => {
                let slot = if na { 48 } else { 64 };
                if self.fades(&[(200, 1, 24), (220, 10, 64), (220, 20, 64), (220, 30, slot), (220, 40, slot), (220, 50, 64)], 4) {
                    self.native_state = 3;
                }
            }
            3 => {
                let left = self.clicked().0;
                let mut pick = None;
                // save, load, option, title; save and load are locked in
                // recollection and fantasy scenes.
                for (b, c) in [30u16, 40, 20, 50].into_iter().enumerate() {
                    if na && b < 2 {
                        continue;
                    }
                    let on = self.ui_hit(host, 220, c + 2)? == Some(0);
                    if !on {
                        if self.ui.hover[b] {
                            self.ui.hover[b] = false;
                            self.ui_alpha(220, c, 256);
                            self.ui_alpha(220, c + 1, 0);
                            self.ui_alpha(220, c + 3, 0);
                        }
                    } else {
                        self.ui.hover[b] = true;
                        self.ui_alpha(220, c, 0);
                        self.ui_alpha(220, c + 1, 256);
                        self.ui_alpha(220, c + 3, glow);
                        if left {
                            self.ui_se(host, "dat\\select.wav")?;
                            self.ui.hover = [false; 16];
                            pick = Some((b, c));
                            break;
                        }
                    }
                }
                let cancel = self.clicked().1 || self.pad_edge(5);
                if let Some((b, c)) = pick {
                    self.ui_alpha(220, c, 256);
                    self.ui_alpha(220, c + 1, 0);
                    self.ui_alpha(220, c + 3, 0);
                    self.ui.frames = 0;
                    self.ui.from = 2;
                    match b {
                        0 => (self.native, self.native_state) = (6, 0),
                        1 => (self.native, self.native_state) = (7, 0),
                        2 => (self.native, self.native_state) = (4, 0),
                        _ => {
                            let dialog = if (1..=3).contains(&context) { "menucheck" } else { "titlecheck" };
                            self.ui_yes_no(host, 223, "titlecheck", dialog, [(124, 134), (216, 236), (340, 236)])?;
                            self.native_state = 5;
                        }
                    }
                } else if cancel {
                    self.ui_se(host, "dat\\cancel.wav")?;
                    for c in [33, 43, 23, 53] {
                        self.ui_alpha(220, c, 0);
                    }
                    self.ui.frames = 0;
                    self.native_state = 4;
                }
            }
            4 => {
                let slot = if na { -24 } else { -32 };
                let list = [
                    (200, 1, -12),
                    (220, 10, -32),
                    (220, 20, -32),
                    (220, 30, slot),
                    (220, 40, slot),
                    (220, 50, -32),
                    (220, 21, -32),
                    (220, 31, -32),
                    (220, 41, -32),
                    (220, 51, -32),
                ];
                if self.fades(&list, 8) {
                    self.ui_del_row(220);
                    if let Some(l) = self.layer(170, 1) {
                        l.visible = true;
                    }
                    self.leave_screen(2)?;
                }
            }
            5 => {
                self.ui.frames = 0;
                self.native_state = 6;
            }
            6 => {
                let (m, _) = self.pace(8);
                for (c, dy) in [(10, 2), (20, -2), (21, -2), (24, -2), (25, -2), (30, -2), (31, -2), (34, -2), (35, -2)] {
                    if let Some(l) = self.layer(223, c) {
                        l.y += dy * m;
                    }
                }
                if self.fades(&[(223, 10, 32), (223, 20, 32), (223, 30, 32)], 8) {
                    self.native_state = 7;
                }
            }
            7 => match self.ui_yes_no_pick(host, 223, glow)? {
                Some(true) => {
                    self.ui_se(host, "dat\\select.wav")?;
                    self.ui_load(host, "cg\\black.bmp", 255, 1)?;
                    self.ui_alpha(255, 1, 0);
                    self.ui_alpha(223, 21, 0);
                    self.ui_alpha(223, 25, 0);
                    self.ui.frames = 0;
                    self.native_state = 9;
                }
                Some(false) => {
                    self.ui_se(host, "dat\\cancel.wav")?;
                    self.ui_alpha(223, 31, 0);
                    self.ui_alpha(223, 35, 0);
                    self.ui.frames = 0;
                    self.native_state = 8;
                }
                None => {}
            },
            8 | 9 => {
                if self.fades(&[(223, 10, -64), (223, 20, -64), (223, 30, -64)], 4) {
                    if self.native_state == 8 {
                        self.ui_del_row(223);
                        self.native_state = 3;
                    } else {
                        self.native_state = 10;
                    }
                }
            }
            10 => {
                self.ui.frames += 1;
                let (step, n) = if na { (8, 32) } else { (4, 64) };
                if let Some(l) = self.layer(255, 1) {
                    l.alpha += step;
                }
                self.redraw = true;
                if self.ui.frames == n {
                    self.ui.frames = 0;
                    self.native_state = 11;
                }
            }
            11 => {
                self.ui.frames += 1;
                if self.ui.frames == 60 {
                    self.back_to_title(host)?;
                }
            }
            s => bail!("YSTB 119 side menu state {s}"),
        }
        self.consume_clicks();
        Ok(())
    }

    /// Leave a screen opened from the story: back to the choice list when a
    /// SELECT is pending (@01040), else to the script.
    pub(super) fn leave_screen(&mut self, from: i32) -> Result<()> {
        self.ui.frames = 0;
        if self.var(1040, 0) == 1 {
            (self.native, self.native_state) = (5, 3);
        } else {
            (self.native, self.native_state) = (0, 0);
        }
        self.ui.from = from;
        Ok(())
    }

    /// Mode 2 state 11: drop the scene and restart at the title, or return
    /// to the recollection/fantasy menu that started it (@01048).
    pub(super) fn back_to_title(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.set_var(1040, 0, 0)?;
        for ch in 1..=4 {
            host.submit_audio(self.id, AudioRequest::Stop { channel: super::vm::WAV_CHANNEL + ch, fade_ms: 0.0 })?;
        }
        host.submit_audio(self.id, AudioRequest::Stop { channel: SE_CHANNEL, fade_ms: 0.0 })?;
        for row in [220, 223, 11, 10, 140, 160, 145] {
            self.ui_del_row(row);
        }
        self.ui_load(host, "cg\\black.bmp", 10, 1)?;
        self.grid.layers.remove(&(255, 1));
        if let Some(l) = self.layer(170, 1) {
            l.visible = true;
        }
        self.ui_alpha(200, 1, 0);
        self.reset_text();
        self.backlog.clear(false);
        let context = self.var(1048, 0);
        self.ui.frames = 0;
        if context == 0 {
            let p = self.positions[0];
            self.resume(host, p)?;
            (self.native, self.native_state) = (0, 0);
            self.text_stop = false;
        } else {
            self.set_var(1048, 0, 0)?;
            self.native = match context {
                1 => 15,
                2 => 14,
                _ => 12,
            };
            self.native_state = 1000;
        }
        Ok(())
    }

    /// Mode 3: hide the text window rows until any click or key.
    pub(super) fn hide_window(&mut self) -> Result<()> {
        const ROWS: [u16; 4] = [140, 160, 170, 145];
        if self.native_state == 0 {
            self.set_visible(&ROWS, false);
            self.native_state = 1;
        }
        let (left, right) = self.clicked();
        if left || right || self.pad_edge(4) || self.pad_edge(5) {
            self.set_visible(&ROWS, true);
            self.leave_screen(3)?;
        }
        self.consume_clicks();
        Ok(())
    }

    pub(super) fn end_dialog(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.ui_load(host, "cg\\tip\\endcheck\\dialog.bmp", 222, 10)?;
        self.ui_load(host, "cg\\tip\\endcheck\\dialog_m.bmp", 222, 11)?;
        self.ui_button(222, 10, 11, END_DIALOG[0]);
        if let Some(l) = self.layer(222, 11) {
            l.visible = false;
        }
        for (base, name, at) in [(20u16, "yes", END_DIALOG[1]), (30, "no", END_DIALOG[2])] {
            self.ui_load(host, &format!("cg\\tip\\endcheck\\{name}1.bmp"), 222, base)?;
            self.ui_load(host, &format!("cg\\tip\\endcheck\\{name}2.bmp"), 222, base + 1)?;
            self.ui_load(host, &format!("cg\\tip\\endcheck\\{name}3.bmp"), 222, base + 5)?;
            self.ui_load(host, &format!("cg\\tip\\endcheck\\{name}1_m.bmp"), 222, base + 2)?;
            self.ui_load(host, &format!("cg\\tip\\endcheck\\{name}2_m.bmp"), 222, base + 3)?;
            self.ui_load(host, &format!("cg\\tip\\endcheck\\{name}_m.bmp"), 222, base + 4)?;
            self.ui_button(222, base, base + 2, at);
            self.ui_button(222, base + 1, base + 3, at);
            self.ui_button(222, base + 5, base + 3, at);
            for k in [2, 3, 4] {
                if let Some(l) = self.layer(222, base + k) {
                    l.visible = false;
                    (l.x, l.y) = at;
                }
            }
        }
        self.ui.frames = 0;
        self.native_state = 4;
        Ok(())
    }
}
