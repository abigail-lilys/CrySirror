//! Small service modules: ShString, ShSound, ShPort, S3xMusic, MsgSkip and
//! Confirm.

use std::sync::Arc;

use crate::engine::{Engine, R};
use crate::io::{Kind, Voice};
use crate::script::{le16, le32};
use crate::sound::wave_slot;

const KEY_MAPS: usize = 8;
const WAVES: i32 = 128;

#[derive(Default)]
pub(super) struct Tools {
    key_maps: [Option<Box<[u8; 256]>>; KEY_MAPS],
    memory: Option<Pcm>,
    /// Value the MsgSkip module keeps for the script.
    skip_action: i32,
}

/// A 16-bit sound that ShSound edits before it plays.
struct Pcm {
    rate: u32,
    channels: u16,
    samples: Vec<i16>,
}

impl Pcm {
    fn parse(d: &[u8]) -> Option<Self> {
        if d.len() < 12 || &d[..4] != b"RIFF" || &d[8..12] != b"WAVE" {
            return None;
        }
        let (mut at, mut format) = (12, None);
        while at + 8 <= d.len() {
            let size = le32(d, at + 4) as usize;
            let body = &d[at + 8..d.len().min((at + 8).saturating_add(size))];
            match &d[at..at + 4] {
                b"fmt " if body.len() >= 16 => {
                    let good = le16(body, 0) == 1
                        && le16(body, 14) == 16
                        && matches!(le16(body, 2), 1 | 2);
                    format = good.then(|| (le32(body, 4), le16(body, 2)));
                }
                b"data" => {
                    let (rate, channels) = format?;
                    let samples = body
                        .chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]))
                        .collect();
                    return Some(Self {
                        rate,
                        channels,
                        samples,
                    });
                }
                _ => {}
            }
            at = at
                .saturating_add(8)
                .saturating_add(size)
                .saturating_add(size & 1);
        }
        None
    }
    fn to_wave(&self) -> Vec<u8> {
        let len = self.samples.len() as u32 * 2;
        let block = self.channels * 2;
        let mut d = b"RIFF".to_vec();
        d.extend_from_slice(&(len + 36).to_le_bytes());
        d.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0");
        d.extend_from_slice(&self.channels.to_le_bytes());
        d.extend_from_slice(&self.rate.to_le_bytes());
        d.extend_from_slice(&(self.rate * u32::from(block)).to_le_bytes());
        d.extend_from_slice(&block.to_le_bytes());
        d.extend_from_slice(b"\x10\0data");
        d.extend_from_slice(&len.to_le_bytes());
        d.extend(self.samples.iter().flat_map(|s| s.to_le_bytes()));
        d
    }
}

impl Engine {
    pub(super) fn call_strings(&mut self, name: &str) -> R<bool> {
        match name {
            "ExchangeString" => {
                let [target, pattern, with] = self.values()?;
                self.v
                    .replace_text(target as usize, pattern as usize, with as usize);
            }
            "SetWindowTitle" => {
                let [no, _] = self.values()?;
                let title = self.str_utf8(no);
                self.io.borrow_mut().title = Some(title);
            }
            "FillString" => {
                let [first, count, from, _] = self.values()?;
                let text = self.v.text(from as usize).to_vec();
                for n in first..(first + count).min(self.v.string_count() as i32) {
                    self.v.set_text(n as usize, text.clone());
                }
            }
            // The wide form is not in the sources. It follows the short one.
            "SetStringNum16" | "SetStringNum32" => {
                let no = self.value()?;
                let to = self.var()?;
                let n = self.digits_of(no).unwrap_or(0);
                self.put(to, n as i32);
                if name.ends_with("32") {
                    self.put(to.at(1), (n >> 16) as i32);
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// A number in half or full width digits. Nothing else may be in it.
    fn digits_of(&self, no: i32) -> Option<u32> {
        self.str_utf8(no).chars().try_fold(0u32, |n, c| {
            let d = match c {
                '0'..='9' => c as u32 - '0' as u32,
                '０'..='９' => c as u32 - '０' as u32,
                _ => return None,
            };
            Some(n.wrapping_mul(10).wrapping_add(d))
        })
    }

    pub(super) fn call_sounds(&mut self, name: &str) -> R<bool> {
        match name {
            "Init" => {
                self.value()?;
            }
            "wavLoad" => {
                let [ch, no] = self.values()?;
                self.load_wave(wave_slot(ch), no);
            }
            "wavUnload" => {
                let ch = self.value()?;
                self.unload_wave(wave_slot(ch));
            }
            "wavUnloadRange" => {
                let [first, count] = self.values()?;
                (first..first + count)
                    .take(WAVES as usize)
                    .for_each(|ch| self.unload_wave(wave_slot(ch)));
            }
            "wavUnloadAll" => (0..WAVES).for_each(|ch| self.unload_wave(wave_slot(ch))),
            "wavLoadMemory" => {
                let no = self.value()?;
                let data = usize::try_from(no - 1)
                    .ok()
                    .and_then(|n| self.files.read(Kind::Wave, n));
                self.dll.tools.memory = data.and_then(|d| Pcm::parse(&d));
                if self.dll.tools.memory.is_none() {
                    self.warn(format!("sound {no} is missing or not 16-bit PCM"));
                }
            }
            "wavSendMemory" => {
                let ch = self.value()?;
                match self.dll.tools.memory.take() {
                    Some(p) => {
                        self.load_wave_data(wave_slot(ch), Some(Arc::from(p.to_wave())));
                    }
                    None => self.warn("ShSound has no sound in memory"),
                }
            }
            "wavFadeVolumeMemory" => {
                let [start, length] = self.values()?;
                if let Some(p) = &mut self.dll.tools.memory {
                    let ch = usize::from(p.channels);
                    let [start, length] =
                        [start, length].map(|n| n as usize * (p.rate / 100) as usize);
                    if start + length <= p.samples.len() / ch {
                        for (i, frame) in p.samples[start * ch..].chunks_mut(ch).enumerate() {
                            let left = length.saturating_sub(i) as i64;
                            frame.iter_mut().for_each(|s| {
                                *s = (i64::from(*s) * left / length.max(1) as i64) as i16
                            });
                        }
                    }
                }
            }
            "wavReversePanMemory" => {
                if let Some(p) = self.dll.tools.memory.as_mut().filter(|p| p.channels == 2) {
                    p.samples.chunks_exact_mut(2).for_each(|f| f.swap(0, 1));
                }
            }
            "wavPlay" => {
                let [ch, repeat] = self.values()?;
                self.play_wave(wave_slot(ch), i32::from(repeat == 0));
            }
            "wavPlayRing" => {
                let [first, count] = self.values()?;
                let current = self.var()?;
                let (count, n) = (count.max(1), i32::from(self.v.get(current)));
                self.play_wave(wave_slot(first + n % count), 1);
                self.put(current, (n + 1) % count);
            }
            "wavStop" => {
                let ch = self.value()?;
                self.stop_wave(wave_slot(ch), 0);
            }
            "wavStopAll" => (0..WAVES).for_each(|ch| self.stop_wave(wave_slot(ch), 0)),
            "wavIsPlay" => {
                let ch = self.value()?;
                let to = self.var()?;
                let at = self.wave_position(wave_slot(ch));
                self.put(to, at);
            }
            "wavIsPlayRange" => {
                let [first, count] = self.values()?;
                let to = self.var()?;
                let busy = (first..first + count)
                    .take(WAVES as usize)
                    .any(|ch| self.wave_position(wave_slot(ch)) != 0);
                self.put(to, busy.into());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) async fn call_port(&mut self, name: &str) -> R<bool> {
        match name {
            "Init" => {
                self.value()?;
            }
            "OutputMessageBox" => {
                let [_, _, _title, text] = self.values()?;
                let to = self.var()?;
                self.value()?;
                let text = self.str_utf8(text);
                self.notice(&text).await?;
                self.put(to, 0);
            }
            "InputListNum" => {
                let [_, title] = self.values()?;
                let to = self.var()?;
                let [low, high] = self.values()?;
                let done = self.var()?;
                self.value()?;
                let title = self.str_utf8(title);
                let got = self.ask_number(&title, low, low, high).await?;
                self.put(done, got.is_some().into());
                if let Some(n) = got {
                    self.put(to, n);
                }
            }
            "InitKeyStatus" => {
                let no = self.value()?;
                if let Some(m) = self
                    .dll
                    .tools
                    .key_maps
                    .get_mut((no as usize).wrapping_sub(1))
                {
                    *m = Some(Box::new([0; 256]));
                }
            }
            "SetKeyStatus" => {
                let [no, key, bits] = self.values()?;
                if let Some(Some(m)) = self
                    .dll
                    .tools
                    .key_maps
                    .get_mut((no as usize).wrapping_sub(1))
                {
                    m[key as usize & 255] = bits as u8;
                }
            }
            "GetKeyStatus" => {
                let no = self.value()?;
                let to = self.var()?;
                self.clock_checked();
                let bits = match self.dll.tools.key_maps.get((no as usize).wrapping_sub(1)) {
                    Some(Some(m)) => (0..256)
                        .filter(|&k| m[k] != 0 && self.is_down(k))
                        .fold(0, |b, k| b | m[k]),
                    _ => 0,
                };
                self.put(to, bits.into());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// `S3xMusic`: channel zero is the music track, channel one a second
    /// piece of the music archive kept in an effect slot.
    pub(super) async fn call_music(&mut self, name: &str) -> R<bool> {
        let second = wave_slot(WAVES);
        match name {
            "Init" => {
                self.value()?;
            }
            "CreateChannel" => {
                let count = self.value()?;
                if count != 2 {
                    self.warn(format!("S3xMusic with {count} channels"));
                }
            }
            "Prepare" => {
                let [ch, no] = self.values()?;
                let to = self.var()?;
                let ok = if ch == 0 {
                    self.snd.prepared = no;
                    true
                } else {
                    self.load_music_wave(second, no)
                };
                self.put(to, ok.into());
            }
            "Unprepare" | "Stop" => {
                let ch = self.value()?;
                if ch == 0 {
                    self.stop_number(self.snd.prepared, 0);
                    self.snd.prepared = 0;
                } else if name == "Stop" {
                    self.stop_wave(second, 0);
                } else {
                    self.unload_wave(second);
                }
            }
            "FadePlay" => {
                let [ch, fade, volume, repeat] = self.values()?;
                if ch == 0 {
                    self.play_track(self.snd.prepared, repeat, volume, fade * 10);
                } else {
                    self.play_wave_faded(second, repeat, Some((volume, fade * 10)));
                }
            }
            "IsPlay" => {
                let ch = self.value()?;
                let to = self.var()?;
                self.clock_checked();
                let on = if ch == 0 {
                    self.track_playing(self.snd.prepared)
                } else {
                    self.wave_playing(second)
                };
                self.put(to, on.into());
            }
            "WaitEnd" => {
                // IWinMsg is not a timeout. The host pumps events at frame yields.
                let [ch, _iwinmsg] = self.values()?;
                if ch == 0 {
                    self.wait_prepared_track().await?;
                } else {
                    self.wait_wave(second).await?;
                }
            }
            "GetPlayPos" => {
                let ch = self.value()?;
                let to = self.vars::<4>()?;
                let ms = if ch == 0 {
                    self.music_ticks(self.snd.prepared) * 10
                } else {
                    self.music_wave_ms(second)
                };
                let parts = [ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000];
                to.into_iter()
                    .zip(parts)
                    .for_each(|(s, v)| self.put(s, v as i32));
            }
            "FadeVolume" => {
                let [ch, ms, volume, stop] = self.values()?;
                // The BGM backend receives whole 10 ms ticks, PCM receives ms.
                let ms = if ch == 0 { ms / 10 * 10 } else { ms };
                let voice = if ch == 0 {
                    if !self.track_playing(self.snd.prepared) {
                        return Ok(true);
                    }
                    Voice::Music
                } else {
                    Voice::Wave(second)
                };
                if stop == 0 {
                    self.set_volume(voice, volume, ms, false);
                } else if ch == 0 {
                    self.stop_track(ms);
                } else {
                    self.stop_wave(second, ms);
                }
            }
            "IsFade" => {
                let ch = self.value()?;
                let to = self.var()?;
                let voice = if ch == 0 {
                    Voice::Music
                } else {
                    Voice::Wave(second)
                };
                let active = self.music_fading(voice);
                self.put(to, active.into());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(super) fn call_skip(&mut self, name: &str) -> R<bool> {
        match name {
            "Init" => {
                let to = self.var()?;
                let [_, action, _] = self.values()?;
                self.dll.tools.skip_action = action;
                self.misc.skip.paused = false;
                self.put(to, 0);
            }
            // The record of read messages has one file per game here.
            "Start" => {
                self.var()?;
                self.value()?;
                self.skip_init();
            }
            "SetValid" => self.misc.skip.paused = self.value()? == 0,
            "GetValid" => {
                let to = self.var()?;
                self.put(to, (!self.misc.skip.paused).into());
            }
            "SetAction" => self.dll.tools.skip_action = self.value()?,
            "GetAction" => {
                let to = self.var()?;
                self.put(to, self.dll.tools.skip_action);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// `Confirm` looks for a key file of the installer. It is always there.
    pub(super) fn call_confirm(&mut self, name: &str) -> R<bool> {
        match name {
            "Init" => {
                self.value()?;
            }
            "ExistKeyFile" | "CheckProtectFile" | "CreateKeyFile" => {
                self.string(0)?;
                let [_, to] = self.vars()?;
                self.put(to, 1);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
