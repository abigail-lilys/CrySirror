// SPDX-License-Identifier: MPL-2.0
//! Sound layers of compiled projects: `SOUND[]`, `SOUNDINFO[]`,
//! `SOUNDEND[]` (manual `sound/*.html`; 0.5xx adds `SOUNDINFO[DATALEFT
//! DATARIGHT]` level meters). Each sound layer ID owns one shared audio
//! channel. Volume and pitch use the manual's 0–256 and 0–512 scales
//! (pitch 0–512 is 0.5×–1.5×); pan 0–512 is left–right.
use super::{Runtime, syn};
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{AudioAsset, AudioParameters, AudioPreparePhase, AudioRequest, HostServices},
};

/// Audio channels of sound layers start here.
const CHANNEL_BASE: u32 = 0x5900_0000;

#[derive(Clone, Debug)]
pub(super) struct SoundLayer {
    channel: u32,
    file: String,
    asset: Option<String>,
    e: bool,
    playing: bool,
    looping: i64,
    fade: i64,
    paused: bool,
    start: i64,
    restart: i64,
    end: i64,
    volume: i64,
    pan: i64,
    pitch: i64,
    /// Preparation in flight; controls are applied once it is ready.
    ticket: Option<u64>,
    dirty: bool,
}

impl Runtime {
    pub(super) fn sound_asset(&self, host: &mut dyn HostServices, name: &str) -> Result<Option<String>> {
        let name = name.replace('\\', "/");
        super::source::relative(&name)?;
        let storage = host.storage(self.id)?;
        for ext in ["", ".ogg", ".wav", ".opus"] {
            let key = format!("{name}{ext}");
            if storage.metadata(Mount::Asset, &key)?.is_some_and(|m| !m.is_directory) {
                return Ok(Some(key));
            }
        }
        Ok(None)
    }

    fn sound_gain(l: &SoundLayer) -> f32 {
        if l.e { l.volume.clamp(0, 256) as f32 / 256. } else { 0. }
    }

    pub(super) fn sound_command(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.cg_text(a.get("ID").context("SOUND needs ID")?)?.to_ascii_uppercase();
        let file = a.get("FILE").map(|f| self.cg_text(f)).transpose()?;
        let mut nums = Vec::new();
        for (k, v) in &a {
            if !matches!(k.as_str(), "ID" | "FILE") {
                nums.push((k.clone(), self.value(v)?.int()));
            }
        }
        if !self.sounds.contains_key(&id) {
            ensure!(self.sounds.len() < 1024, "YU-RIS sound layer budget");
            let channel = CHANNEL_BASE + self.sounds_created;
            self.sounds_created += 1;
            self.sounds.insert(
                id.clone(),
                SoundLayer { channel, file: String::new(), asset: None, e: true, playing: false, looping: 1, fade: 0, paused: false, start: 0, restart: 0, end: 0, volume: 256, pan: 256, pitch: 256, ticket: None, dirty: false },
            );
        }
        if let Some(file) = &file {
            let asset = self.sound_asset(host, file)?;
            let l = self.sounds.get_mut(&id).unwrap();
            if l.playing {
                match l.ticket.take() {
                    Some(t) => host.release_audio(self.id, t)?,
                    None => host.submit_audio(self.id, AudioRequest::Stop { channel: l.channel, fade_ms: 0. })?,
                }
                l.playing = false;
            }
            l.file = file.clone();
            l.asset = asset;
        }
        let mut play = None;
        let (mut gain_changed, mut pan_changed, mut pitch_changed, mut pause_changed) = (false, false, false, false);
        {
            let l = self.sounds.get_mut(&id).unwrap();
            for (k, v) in nums {
                match k.as_str() {
                    "PLAY" => play = Some(v != 0),
                    "E" => {
                        l.e = v != 0;
                        gain_changed = true;
                    }
                    "LOOP" => l.looping = v,
                    "FADE" => l.fade = v.max(0),
                    "PAUSE" => {
                        l.paused = v != 0;
                        pause_changed = true;
                    }
                    "START" => l.start = v,
                    "RESTART" => l.restart = v,
                    "END" => l.end = v,
                    "VOLUME" => {
                        l.volume = v.clamp(0, 256);
                        gain_changed = true;
                    }
                    "PAN" => {
                        l.pan = v.clamp(0, 512);
                        pan_changed = true;
                    }
                    // `0x41d844`: values above 512 reset to 256.
                    "PITCH" => {
                        l.pitch = if (0..=512).contains(&v) { v } else if v < 0 { 0 } else { 256 };
                        pitch_changed = true;
                    }
                    // Accepted and ignored by the 0.555 sound thread (`0x41f4b8`).
                    "SPEED" => {}
                    other => bail!("unsupported SOUND attribute {other}"),
                }
            }
        }
        let l = self.sounds[&id].clone();
        let fade_ms = l.fade as f32;
        match play {
            Some(true) => {
                let Some(asset) = &l.asset else {
                    // A missing file plays nothing, as in a release build.
                    return Ok(());
                };
                let passes = match l.looping {
                    n if n <= 0 => None,
                    n => Some(n as u32),
                };
                let parameters = AudioParameters {
                    gain: Self::sound_gain(&l),
                    pan: l.pan as f32 / 512.,
                    rate: 0.5 + l.pitch as f32 / 512.,
                    looping: passes != Some(1),
                    loop_passes: passes.filter(|n| *n > 1),
                    start_ms: l.start.max(0) as u64,
                    clamp_range: true,
                    ..Default::default()
                };
                let fade_in = fade_ms > 0.;
                let parameters = AudioParameters { gain: if fade_in { 0. } else { parameters.gain }, ..parameters };
                if let Some(t) = l.ticket {
                    host.release_audio(self.id, t)?;
                }
                let request = AudioRequest::PlayAsset { channel: l.channel, source: AudioAsset { path: VfsPath::new(Mount::Asset, asset)?, frame_limit: None }, intro: None, parameters };
                let ticket = host.begin_audio(self.id, request)?;
                let layer = self.sounds.get_mut(&id).unwrap();
                layer.playing = true;
                layer.ticket = Some(ticket);
                // A fade-in and a paused start are controls applied on ready.
                layer.dirty = fade_in || layer.paused;
                return Ok(());
            }
            Some(false) => {
                if l.playing {
                    match l.ticket {
                        Some(t) => host.release_audio(self.id, t)?,
                        None => host.submit_audio(self.id, AudioRequest::Stop { channel: l.channel, fade_ms })?,
                    }
                }
                let layer = self.sounds.get_mut(&id).unwrap();
                layer.playing = false;
                layer.ticket = None;
                return Ok(());
            }
            None => {}
        }
        if l.playing && l.ticket.is_some() {
            self.sounds.get_mut(&id).unwrap().dirty |= gain_changed || pan_changed || pitch_changed || pause_changed;
            return Ok(());
        }
        if l.playing {
            if gain_changed {
                host.submit_audio(self.id, AudioRequest::SetGain { channel: l.channel, gain: Self::sound_gain(&l), fade_ms })?;
            }
            if pan_changed {
                host.submit_audio(self.id, AudioRequest::SetPan { channel: l.channel, pan: l.pan as f32 / 512., fade_ms: 0. })?;
            }
            if pitch_changed {
                host.submit_audio(self.id, AudioRequest::SetRate { channel: l.channel, rate: 0.5 + l.pitch as f32 / 512. })?;
            }
            if pause_changed {
                host.submit_audio(self.id, AudioRequest::Pause { channel: l.channel, paused: l.paused, fade_ms })?;
            }
        }
        Ok(())
    }

    /// A volume command (kind 4 of the 0.220 sound queue `0x42a304`) to an
    /// existing layer; missing layers are skipped like a null lookup.
    pub(super) fn sound_volume(&mut self, id: &str, volume: i64, host: &mut dyn HostServices) -> Result<()> {
        let Some(l) = self.sounds.get_mut(&id.to_ascii_uppercase()) else { return Ok(()) };
        l.volume = volume.clamp(0, 256);
        if l.playing && l.ticket.is_some() {
            l.dirty = true;
        } else if l.playing {
            let gain = Self::sound_gain(l);
            host.submit_audio(self.id, AudioRequest::SetGain { channel: l.channel, gain, fade_ms: 0. })?;
        }
        Ok(())
    }

    pub(super) fn sound_info(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.cg_text(a.get("ID").context("SOUNDINFO needs ID")?)?.to_ascii_uppercase();
        let out = a.get("LET").context("SOUNDINFO needs LET")?.clone();
        let mut query = None;
        for (k, v) in &a {
            if !matches!(k.as_str(), "ID" | "LET") && self.value(v)?.int() != 0 {
                query = Some(k.clone());
            }
        }
        let query = query.context("SOUNDINFO without a query")?;
        let Some(l) = self.sounds.get(&id).cloned() else {
            return self.store_number(&out, syn::Value::Int(0));
        };
        if query == "FILE" {
            return self.store_string(&out, l.file, false, false);
        }
        let info = if l.playing { host.audio_info(self.id, l.channel).ok().flatten() } else { None };
        let ms = |frames: u64, rate: u32| if rate == 0 { 0 } else { (frames * 1000 / u64::from(rate)) as i64 };
        let value = match query.as_str() {
            "EXIST" => 1,
            "E" => i64::from(l.e),
            "PLAY" => i64::from(l.playing && info.as_ref().is_some_and(|i| i.source_playing)),
            "LOOP" => l.looping,
            "PAUSE" => i64::from(l.paused),
            "LOOPCOUNT" => i64::from(info.as_ref().is_some_and(|i| i.first_pass_complete)),
            "START" => l.start,
            "RESTART" => l.restart,
            "END" => l.end,
            "VOLUME" => l.volume,
            "PAN" => l.pan,
            "PITCH" => l.pitch,
            "TIME" => info.as_ref().map_or(0, |i| ms(i.position_frames, i.source_rate)),
            "TOTALTIME" => info.as_ref().and_then(|i| i.source_frames.map(|f| ms(f, i.source_rate))).unwrap_or(0),
            // Stream header fields (`0x44ecd0`: WAVEFORMATEX channels,
            // bits and rate; codec 0 PCM WAVE, 1 Ogg Vorbis, 2 ACM WAVE).
            "CHANNEL" | "BIT" | "SAMPLING" | "SAMPLE" | "CODEC" => {
                let head = self.sound_header(host, l.asset.as_deref())?;
                match query.as_str() {
                    "CHANNEL" => head[0],
                    "BIT" => head[1],
                    "CODEC" => head[3],
                    _ => head[2],
                }
            }
            // Where the engine found the file: 2 inside a package, 1 loose.
            "FILETYPE" => match &l.asset {
                Some(a) => {
                    let path = crysirror_core::path::VfsPath::new(Mount::Asset, a)?;
                    if host.storage(self.id)?.serving_container(&path).is_some() { 2 } else { 1 }
                }
                None => 0,
            },
            "DATALEFT" | "DATARIGHT" => {
                let level = host.audio_source_level(self.id, l.channel).ok().flatten().unwrap_or([0, 0]);
                i64::from(level[usize::from(query == "DATARIGHT")])
            }
            other => bail!("unsupported SOUNDINFO query {other}"),
        };
        self.store_number(&out, syn::Value::Int(value))
    }

    /// [channels, bits, rate, codec] of a WAV or Ogg Vorbis file.
    fn sound_header(&self, host: &mut dyn HostServices, asset: Option<&str>) -> Result<[i64; 4]> {
        let Some(asset) = asset else { return Ok([0; 4]) };
        let bytes = host.storage(self.id)?.read(&VfsPath::new(Mount::Asset, asset)?)?;
        let le16 = |b: &[u8], o: usize| b.get(o..o + 2).map_or(0, |v| i64::from(u16::from_le_bytes([v[0], v[1]])));
        let le32 = |b: &[u8], o: usize| b.get(o..o + 4).map_or(0, |v| i64::from(u32::from_le_bytes([v[0], v[1], v[2], v[3]])));
        if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") {
            let mut at = 12;
            while at + 8 <= bytes.len() {
                let size = le32(&bytes, at + 4) as usize;
                if &bytes[at..at + 4] == b"fmt " {
                    let tag = le16(&bytes, at + 8);
                    return Ok([le16(&bytes, at + 10), le16(&bytes, at + 22), le32(&bytes, at + 12), if tag == 1 { 0 } else { 2 }]);
                }
                at += 8 + size + (size & 1);
            }
            return Ok([0, 0, 0, 0]);
        }
        if let Some(at) = bytes.windows(7).position(|w| w == b"\x01vorbis") {
            let b = &bytes[at + 7..];
            return Ok([b.get(4).map_or(0, |v| i64::from(*v)), 16, le32(b, 5), 1]);
        }
        Ok([0, 0, 0, 3])
    }

    pub(super) fn sound_end(&mut self, raw: &str, host: &mut dyn HostServices) -> Result<()> {
        let a = syn::args(raw)?;
        let id = self.cg_text(a.get("ID").context("SOUNDEND needs ID")?)?.to_ascii_uppercase();
        if let Some(l) = self.sounds.remove(&id)
            && l.playing
        {
            match l.ticket {
                Some(t) => host.release_audio(self.id, t)?,
                None => host.submit_audio(self.id, AudioRequest::Stop { channel: l.channel, fade_ms: 0. })?,
            }
        }
        Ok(())
    }

    /// Advance sound preparations; apply controls deferred while preparing.
    pub(super) fn sound_pump(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let ids: Vec<String> = self.sounds.iter().filter(|(_, l)| l.ticket.is_some()).map(|(k, _)| k.clone()).collect();
        for id in ids {
            let l = self.sounds[&id].clone();
            let ticket = l.ticket.unwrap();
            let p = host.audio_preparation(self.id, ticket)?;
            match p.phase {
                AudioPreparePhase::Pending => {}
                AudioPreparePhase::Failed => {
                    host.release_audio(self.id, ticket)?;
                    bail!("YU-RIS sound {} ({}) failed to prepare: {:?}", id, l.file, p.error);
                }
                AudioPreparePhase::Ready => {
                    host.release_audio(self.id, ticket)?;
                    let layer = self.sounds.get_mut(&id).unwrap();
                    layer.ticket = None;
                    if std::mem::take(&mut layer.dirty) {
                        let c = l.channel;
                        host.submit_audio(self.id, AudioRequest::SetGain { channel: c, gain: Self::sound_gain(&l), fade_ms: l.fade as f32 })?;
                        host.submit_audio(self.id, AudioRequest::SetPan { channel: c, pan: l.pan as f32 / 512., fade_ms: 0. })?;
                        host.submit_audio(self.id, AudioRequest::SetRate { channel: c, rate: 0.5 + l.pitch as f32 / 512. })?;
                        if l.paused {
                            host.submit_audio(self.id, AudioRequest::Pause { channel: c, paused: true, fade_ms: 0. })?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
