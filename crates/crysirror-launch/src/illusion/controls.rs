// SPDX-License-Identifier: MPL-2.0
//! Scene controls use client-scoped sprites so they work without system fonts.
use super::*;
use crysirror_core::service::{AudioParameters, AudioRequest, EncodedAudio};
use crysirror_illusion::ai2::player::PartnerState;

#[derive(Clone, Copy, PartialEq)]
struct Options {
    volume: u8,
    reverse: bool,
    hud: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            volume: 8,
            reverse: false,
            hud: true,
        }
    }
}
impl Options {
    fn decode(data: &[u8]) -> Option<Self> {
        let [b'A', b'I', 2, v @ 0..=10, r @ 0..=1, h @ 0..=1] = *data else {
            return None;
        };
        Some(Self {
            volume: v,
            reverse: r != 0,
            hud: h != 0,
        })
    }
    fn encode(self) -> [u8; 6] {
        [
            b'A',
            b'I',
            2,
            self.volume,
            self.reverse as u8,
            self.hud as u8,
        ]
    }
    fn change(&mut self, row: usize, dir: i8) {
        match row {
            0 => self.volume = self.volume.saturating_add_signed(dir).min(10),
            1 => self.reverse = !self.reverse,
            _ => self.hud = !self.hud,
        }
    }
}
#[derive(Default)]
pub(super) struct Controls {
    loaded: bool,
    hud_sprite: PublishedSprite,
    options_sprite: PublishedSprite,
    current: Options,
    edit: Option<(Options, usize)>,
    status: Option<(u8, bool, bool, bool, bool)>,
    feedback: Duration,
    audio: Option<crysirror_core::service::PreparedAudioChannels>,
    peak: f32,
    calls: u64,
    audio_error: Option<String>,
}
impl Controls {
    pub(super) fn diagnostics(&self) -> serde_json::Value {
        json!({"volume":self.current.volume,"reverse":self.current.reverse,"hud":self.current.hud,"options":self.edit.is_some(),"calls":self.calls,"peak":self.peak,"audio_error":self.audio_error})
    }
    pub(super) fn options(
        &mut self,
        host: &mut dyn HostServices,
        id: ClientId,
        input: InputFrame,
        playing: bool,
        replay: bool,
    ) -> Result<bool> {
        let file = VfsPath::new(Mount::Save, "ai2-options.cs")?;
        if !self.loaded {
            self.loaded = true;
            if let Ok(data) = read(host, id, &file, 6)
                && let Some(settings) = Options::decode(&data)
            {
                self.current = settings;
            }
        }
        let pressed = |mask| input.buttons_pressed & mask != 0;
        if self.edit.is_none() {
            if !playing || replay || !pressed(buttons::F1) {
                return Ok(false);
            }
            self.edit = Some((self.current, 0));
        } else if let Some((settings, row)) = &mut self.edit {
            if pressed(buttons::F1 | buttons::ENTER | buttons::ESCAPE | buttons::MOUSE_RIGHT) {
                if pressed(buttons::F1 | buttons::ENTER) {
                    host.storage(id)?.write_atomic(&file, &settings.encode())?;
                    self.current = *settings;
                }
                self.edit = None;
                self.options_sprite.remove(host, id, 3)?;
                self.hide(host, id)?;
                return Ok(true);
            }
            if pressed(buttons::UP) {
                *row = (*row + 2) % 3;
            } else if pressed(buttons::DOWN) {
                *row = (*row + 1) % 3;
            } else if pressed(buttons::LEFT | buttons::RIGHT) {
                settings.change(*row, if pressed(buttons::RIGHT) { 1 } else { -1 });
            } else if pressed(buttons::MOUSE_LEFT)
                && (496..=815).contains(&input.pointer_x)
                && (360..600).contains(&input.pointer_y)
            {
                *row = (input.pointer_y as usize - 360) / 80;
                if *row == 0 {
                    settings.volume = ((input.pointer_x - 496) * 10 / 319) as u8;
                } else {
                    settings.change(*row, 1);
                }
            } else {
                return Ok(true);
            }
        }
        if let Some((settings, row)) = self.edit {
            let mut panel = Panel::new(448, 272);
            for (i, (icon, value)) in [
                (SPEAKER, settings.volume),
                (TURN, settings.reverse as u8 * 10),
                (HEART, settings.hud as u8 * 10),
            ]
            .into_iter()
            .enumerate()
            {
                let y = 36 + 80 * i;
                let color = if i == row { CYAN } else { WHITE };
                panel.icon(icon, 24, y, color);
                panel.meter(80, y + 11, 320, value as usize * 10, color);
            }
            panel.show(&mut self.options_sprite, host, id, 3, 416, 344)?;
        }
        Ok(true)
    }
    pub(super) fn map(&self, mut input: InputFrame) -> InputFrame {
        if self.current.reverse {
            for mask in [&mut input.buttons_down, &mut input.buttons_pressed] {
                if (*mask & buttons::LEFT != 0) != (*mask & buttons::RIGHT != 0) {
                    *mask ^= buttons::LEFT | buttons::RIGHT;
                }
            }
        }
        input
    }
    pub(super) fn poll(&mut self, host: &mut dyn HostServices, id: ClientId) -> Result<()> {
        let Some(channels) = &mut self.audio else {
            return Ok(());
        };
        if channels.is_pending(0) {
            if let Some(failure) = channels.poll(host)?.pop() {
                self.audio_error = Some(failure.error.unwrap_or_else(|| "AI2 call failed".into()));
            } else if !channels.is_pending(0) {
                self.calls += 1;
                self.audio_error = None;
            }
        }
        if let Ok(Some(info)) = host.audio_info(id, 0) {
            self.peak = self.peak.max(info.source_peak);
        }
        Ok(())
    }
    pub(super) fn stop(&mut self, host: &mut dyn HostServices) -> crysirror_core::Result<()> {
        if let Some(mut audio) = self.audio.take() {
            audio.shutdown(host)?;
        }
        Ok(())
    }
    pub(super) fn call(
        &mut self,
        host: &mut dyn HostServices,
        id: ClientId,
        path: &VfsPath,
    ) -> Result<()> {
        if self.current.volume == 0 {
            return Ok(());
        }
        let result = (|| -> Result<()> {
            let bytes: Arc<[u8]> = read(host, id, path, 2 << 20)?.into();
            crysirror_illusion::wave(bytes.clone())?;
            self.audio
                .get_or_insert_with(|| crysirror_core::service::PreparedAudioChannels::new(id))
                .begin(
                    host,
                    AudioRequest::PlayResident {
                        channel: 0,
                        intro: None,
                        source: EncodedAudio {
                            bytes,
                            frame_limit: None,
                        },
                        parameters: AudioParameters {
                            gain: self.current.volume as f32 / 10.,
                            ..Default::default()
                        },
                    },
                )?;
            Ok(())
        })();
        if let Err(e) = result {
            self.audio_error = Some(e.to_string());
        }
        Ok(())
    }
    pub(super) fn close(
        &mut self,
        host: &mut dyn HostServices,
        id: ClientId,
    ) -> crysirror_core::Result<()> {
        self.hud_sprite.remove(host, id, 2)?;
        self.options_sprite.remove(host, id, 3)
    }
    pub(super) fn hide(&mut self, host: &mut dyn HostServices, id: ClientId) -> Result<()> {
        if self.status.take().is_some() {
            self.hud_sprite.remove(host, id, 2)?;
        }
        self.feedback = Duration::ZERO;
        Ok(())
    }
    pub(super) fn status(
        &mut self,
        host: &mut dyn HostServices,
        id: ClientId,
        partner: Option<PartnerState>,
        input: InputFrame,
        replay: bool,
        full: bool,
        dt: Duration,
    ) -> Result<()> {
        self.feedback = self.feedback.saturating_sub(dt);
        if input.buttons_pressed & (buttons::F5 | buttons::F6) != 0 {
            self.feedback = Duration::from_secs(1);
        }
        let Some(p) = partner.filter(|_| self.current.hud) else {
            return Ok(());
        };
        let saved = !self.feedback.is_zero();
        let state = (p.bond, p.escort, replay, full, saved);
        if self.status == Some(state) {
            return Ok(());
        }
        let mut panel = Panel::new(316, 60);
        panel.icon(HEART, 12, 10, [255, 139, 167, 255]);
        panel.meter(64, 22, 134, p.bond.into(), [255, 139, 167, 255]);
        if p.escort {
            panel.icon(FOOT, 212, 10, CYAN);
        }
        if replay {
            panel.icon(PLAY, 264, 10, CYAN);
        } else if saved {
            panel.icon(CHECK, 264, 10, CYAN);
        } else if full {
            panel.icon(STOP, 264, 10, [255, 130, 110, 255]);
        }
        panel.show(&mut self.hud_sprite, host, id, 2, 20, 20)?;
        self.status = Some(state);
        Ok(())
    }
}
const WHITE: [u8; 4] = [232, 241, 255, 255];
const CYAN: [u8; 4] = [90, 238, 224, 255];
type Icon = [u8; 8];
const SPEAKER: Icon = [8, 25, 58, 234, 234, 58, 25, 8];
const TURN: Icon = [0, 32, 64, 255, 255, 2, 4, 0];
const HEART: Icon = [0, 102, 255, 255, 126, 60, 24, 0];
const CHECK: Icon = [0, 1, 3, 6, 204, 120, 48, 0];
const FOOT: Icon = [96, 240, 246, 111, 15, 102, 0, 6];
const PLAY: Icon = [64, 112, 124, 127, 127, 124, 112, 64];
const STOP: Icon = [0, 126, 126, 126, 126, 126, 126, 0];
struct Panel {
    w: usize,
    h: usize,
    rgba: Vec<u8>,
}
impl Panel {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            rgba: [17, 28, 48, 221].repeat(w * h),
        }
    }
    fn icon(&mut self, icon: Icon, x: usize, y: usize, color: [u8; 4]) {
        for (row, bits) in icon.into_iter().enumerate() {
            for i in 0..8 {
                if bits & (128 >> i) != 0 {
                    for j in 0..5 {
                        let start = ((y + row * 5 + j) * self.w + x + i * 5) * 4;
                        for px in self.rgba[start..start + 20].chunks_exact_mut(4) {
                            px.copy_from_slice(&color);
                        }
                    }
                }
            }
        }
    }
    fn meter(&mut self, x: usize, y: usize, w: usize, level: usize, color: [u8; 4]) {
        for row in y..y + 16 {
            let start = (row * self.w + x) * 4;
            for (i, px) in self.rgba[start..start + w * 4]
                .chunks_exact_mut(4)
                .enumerate()
            {
                px.copy_from_slice(if i * 100 < w * level {
                    &color
                } else {
                    &[67, 86, 108, 255]
                });
            }
        }
    }
    fn show(
        self,
        sprite: &mut PublishedSprite,
        host: &mut dyn HostServices,
        client: ClientId,
        id: u32,
        x: i32,
        y: i32,
    ) -> Result<()> {
        let (width, height) = (self.w as u32, self.h as u32);
        sprite.show(
            host,
            client,
            id,
            Rect {
                x,
                y,
                width,
                height,
            },
            &self.rgba,
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn options_bounds_and_mapping() {
        let mut control = Controls::default();
        control.current.change(1, 1);
        control.current.change(2, 1);
        for _ in 0..15 {
            control.current.change(0, -1);
        }
        assert!(Options::decode(&control.current.encode()) == Some(control.current));
        let mut invalid = control.current.encode();
        invalid[3] = 11;
        assert!(Options::decode(&invalid).is_none());
        assert_eq!(control.current.volume, 0);
        let input = InputFrame {
            buttons_down: buttons::LEFT | buttons::KEY_R,
            buttons_pressed: buttons::RIGHT,
            ..Default::default()
        };
        let mapped = control.map(input);
        assert_eq!(mapped.buttons_down, buttons::RIGHT | buttons::KEY_R);
        assert_eq!(mapped.buttons_pressed, buttons::LEFT);
    }
}
