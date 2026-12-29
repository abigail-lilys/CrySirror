// SPDX-License-Identifier: MPL-2.0
//! Publish Unity AudioSources through the client's mixer. Archive/codec
//! preparation runs on workers; scene destruction cancels unpublished voices.
pub(super) mod capture;
mod playables;
use super::{Engine, Voice, props};
use anyhow::{Context, Result, ensure};
use crysirror_audio::fsb5;
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{
        AssetReader, AudioParameters, AudioPreparePhase, AudioRequest, ClientStorage, EncodedAudio,
        HostServices, PcmAudio,
    },
    state::ClientId,
};
use crysirror_tasks::{Cancellation, Task, TaskPool};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub(super) enum Source {
    Encoded(EncodedAudio),
    Bank(Arc<dyn AssetReader>),
    Pcm(i32, i32, Arc<Vec<f32>>),
}
enum Prepared {
    Encoded(EncodedAudio),
    Pcm(PcmAudio),
}
enum Stage {
    AwaitClip(i32),
    Queued(Source),
    Converting(Task<Prepared>),
    Publishing(u64),
    Live,
}
struct Channel {
    playable: Option<(isize, u64)>,
    id: u32,
    owner: i32,
    revision: u64,
    one_shot: bool,
    level: f32,
    stage: Stage,
    controls: Option<Controls>,
    legacy3_seek: Option<u64>,
}
#[derive(Default)]
pub(crate) struct Output {
    playables: HashMap<isize, playables::Track>,
    next: u32,
    channels: Vec<Channel>,
    primary: HashMap<i32, u64>,
    /// The DSPGraph output-hook voice: channel and ring write cursor.
    hook_ring: Option<(u32, u32)>,
    /// Providers playing through AudioSources: provider id → (channel,
    /// ring cursor, time consumed up to).
    provider_rings: HashMap<i32, (u32, u32, f64)>,
}

/// Frames in the output-hook ring (one voice streams every hook's mix).
const HOOK_RING: u32 = 16384;

fn source(e: &Engine, clip: i32) -> Result<Source> {
    if let Some(pcm) = e.audio()?.runtime_clips.get(&clip) {
        return Ok(Source::Pcm(pcm.channels, pcm.rate, pcm.samples.clone()));
    }
    if let Some(src) = e
        .audio()?
        .imported
        .get(&clip)
        .and_then(super::loading::State::source)
    {
        return Ok(src);
    }
    bank_source(e, clip)
}
fn bank_source(e: &Engine, clip: i32) -> Result<Source> {
    let (f, index) = props::component_fields(e, clip)?;
    let res = f.fields("m_Resource").context("AudioClip.m_Resource")?;
    let path = res.string("m_Source").context("AudioClip.m_Source")?;
    let offset = u64::try_from(res.int("m_Offset").context("AudioClip resource offset")?)?;
    let size = u64::try_from(res.int("m_Size").context("AudioClip resource size")?)?;
    let files = e.files()?;
    let file = files
        .files
        .get(index.context("AudioClip serialized file")?)
        .context("AudioClip file")?;
    let key = crate::native::assets::key(path);
    let reader = match file
        .streams
        .get(&key)
        .or_else(|| file.streams.get(key.rsplit('/').next()?))
    {
        Some(r) => r.clone(),
        None if file.bundle.is_none() => e.storage.open_asset(&VfsPath::new(
            Mount::Asset,
            &format!("{}/{}", e.data_dir, path),
        )?)?,
        None => anyhow::bail!("AudioClip resource {path} absent from {}", file.name),
    };
    Ok(Source::Bank(crysirror_resource::subrange(
        reader, offset, size,
    )?))
}
/// Read only the bounded FSB sample prefix. Do not start/restart a
/// decoder because a guest asks for metadata before or after loading.
pub(super) fn bank_sample_frames(e: &Engine, clip: i32) -> Result<i32> {
    let Source::Bank(source) = bank_source(e, clip)? else {
        anyhow::bail!("AudioClip has no imported bank");
    };
    let mut header = [0_u8; fsb5::SINGLE_SAMPLE_PREFIX_LEN];
    let bytes = source.len()?;
    let prefix = (header.len() as u64).min(bytes) as usize;
    crysirror_resource::read_exact_at(source.as_ref(), 0, &mut header[..prefix])?;
    Ok(i32::try_from(fsb5::single_sample_frames(&header[..prefix], bytes)?)?)
}

fn convert(
    src: Source,
    storage: &dyn ClientStorage,
    setups: &Mutex<HashMap<u32, Vec<u8>>>,
    cancel: &Cancellation,
) -> Result<Prepared> {
    match src {
        Source::Encoded(encoded) => Ok(Prepared::Encoded(encoded)),
        Source::Pcm(ch, rate, pcm) => {
            ensure!(
                matches!(ch, 1 | 2),
                "multichannel runtime AudioClip output ({ch} channels)"
            );
            let mut frames = Vec::new();
            frames.try_reserve_exact(pcm.len() / ch as usize)?;
            for block in pcm.chunks(65536 * ch as usize) {
                cancel.check()?;
                frames.extend(
                    block
                        .chunks_exact(ch as usize)
                        .map(|p| [p[0], p[ch as usize - 1]]),
                );
            }
            Ok(Prepared::Pcm(PcmAudio::new(rate as u32, frames)?))
        }
        Source::Bank(r) => {
            let data = crysirror_resource::io::read_all_checked(&*r, 64 << 20, &|| cancel.check())?;
            let bank = fsb5::Bank::parse(&data)?;
            let mut setup = None;
            if let Some(crc) = bank.samples.first().and_then(|s| s.vorbis_crc) {
                setup = setups
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Vorbis setup lock"))?
                    .get(&crc)
                    .cloned();
                if setup.is_none() {
                    let dll =
                        storage.open_asset(&VfsPath::new(Mount::Asset, "UnityPlayer.dll")?)?;
                    let bytes =
                        crysirror_resource::io::read_all_checked(&*dll, 256 << 20, &|| {
                            cancel.check()
                        })?;
                    let header = fsb5::find_vorbis_setup(&bytes, crc)
                        .with_context(|| format!("missing UnityPlayer Vorbis setup {crc:08x}"))?;
                    setups
                        .lock()
                        .map_err(|_| anyhow::anyhow!("Vorbis setup lock"))?
                        .insert(crc, header.clone());
                    setup = Some(header);
                }
            }
            cancel.check()?;
            let bytes = fsb5::to_stream(&data, &|_| setup.clone())?;
            Ok(Prepared::Encoded(EncodedAudio {
                bytes: bytes.into(),
                frame_limit: None,
            }))
        }
    }
}

/// GetData and SetData expose interleaved source PCM for imported
/// DecompressOnLoad clips. Keep the source channel count through readback.
pub(super) fn load_imported(
    e: &Engine,
    id: i32,
    permit: crysirror_tasks::TaskPermit,
) -> Result<Task<super::loading::Data>> {
    if let Some(clip) = super::legacy3::inline(e, id)? {
        return permit.spawn(move |cancel| clip.prepare(&cancel));
    }
    let (fields, _) = props::component_fields(e, id)?;
    let channels = fields
        .int("m_Channels")
        .context("AudioClip channel count")?;
    let mode = fields.int("m_LoadType").context("AudioClip load type")?;
    let rate = fields.int("m_Frequency").context("AudioClip sample rate")?;
    let src = bank_source(e, id)?;
    let storage = e.storage.clone();
    let setups = e.audio()?.vorbis_setups.clone();
    permit.spawn(move |cancel| {
        cancel.check()?;
        if mode == 2 {
            return Ok(super::loading::Data::Source(src));
        }
        ensure!(mode == 0 || mode == 1, "unknown AudioClip load type {mode}");
        let Prepared::Encoded(encoded) = convert(src, &*storage, &setups, &cancel)? else {
            anyhow::bail!("imported AudioClip has no encoded source");
        };
        if mode == 1 {
            return Ok(super::loading::Data::Source(Source::Encoded(encoded)));
        }
        ensure!(
            (1..=2).contains(&channels),
            "readback of {channels}-channel AudioClip requires unprojected decoder output"
        );
        let mut decoder = crysirror_audio::decoder::open_memory(encoded.bytes, None)?;
        ensure!(
            i64::from(decoder.sample_rate()) == rate,
            "AudioClip encoded sample rate differs"
        );
        if let Some(actual) = decoder.channel_count() {
            ensure!(
                i64::from(actual) == channels,
                "AudioClip encoded channel count differs"
            );
        }
        let channels = channels as usize;
        let mut samples = Vec::new();
        let mut block = [[0.; 2]; 4096];
        let mut count = 0usize;
        loop {
            cancel.check()?;
            let n = decoder.read(&mut block)?;
            if n == 0 {
                break;
            }
            count = count.checked_add(n).context("AudioClip frame overflow")?;
            ensure!(
                count <= crysirror_core::service::MAX_PCM_FRAMES,
                "AudioClip readback exceeds PCM capacity"
            );
            samples.try_reserve(n * channels)?;
            for frame in &block[..n] {
                samples.extend_from_slice(&frame[..channels]);
            }
        }
        ensure!(count != 0, "empty AudioClip");
        Ok(super::loading::Data::Pcm(super::clip::Resident {
            frames: i32::try_from(count)?,
            channels: channels as i32,
            rate: i32::try_from(rate)?,
            samples: Arc::new(samples),
        }))
    })
}

#[derive(Clone, Copy, PartialEq)]
struct Controls {
    gain: f32,
    pan: f32,
    rate: f32,
    paused: bool,
    looping: bool,
}
fn listener_override(f: &crate::managed::Fields, path: &str) -> bool {
    use crate::managed::Value;
    match props::field(f, path).or_else(|| f.get(path)) {
        Some(Value::Bool(v)) => *v,
        Some(Value::Int(v)) => *v != 0,
        _ => false,
    }
}

impl Controls {
    fn read(e: &Engine, id: i32, level: f32, shot: bool, v: &Voice) -> Result<Self> {
        let (f, _) = props::component_fields(e, id)?;
        let n = |key: &str, d: f32| f.float(key).map_or(d, |v| v as f32);
        let a = e.audio()?;
        let gain = if a.config.disabled || f.bool("Mute") == Some(true) {
            0.
        } else {
            n("m_Volume", 1.)
                * if shot { 1. } else { v.gain() }
                * level
                * if listener_override(&f, "crysirror.ignoreListenerVolume") {
                    1.
                } else {
                    a.listener_volume
                }
        };
        let rate = n("m_Pitch", 1.);
        let rate = if shot { rate } else { v.rate(rate) };
        ensure!(
            rate >= 0.,
            "reverse AudioSource playback requires reverse sample transport"
        );
        drop(a);
        let (group_gain, group_pitch) = super::mixer::levels(e, v)?;
        let mut gain = gain * group_gain;
        let rate = rate * group_pitch;
        let mut pan = (0.5 + 0.5 * n("Pan2D", 0.)).clamp(0., 1.);
        let blend = spatial_blend(&f);
        if blend > 0.
            && let Some((attenuation, pan3)) = spatial(e, id, &f)?
        {
            gain *= 1. + (attenuation - 1.) * blend;
            pan += ((0.5 + 0.5 * pan3) - pan) * blend;
        }
        let a = e.audio()?;
        Ok(Self {
            gain: gain.clamp(0., 16.),
            pan: pan.clamp(0., 1.),
            rate: if rate == 0. { 1. } else { rate },
            paused: rate == 0.
                || v.paused_at.is_some()
                || (a.listener_paused && !listener_override(&f, "crysirror.ignoreListenerPause")),
            looping: !shot && f.bool("Loop") == Some(true),
        })
    }
}
/// The 2D/3D blend: an explicit `spatialBlend`, else the spatial-blend
/// curve's value at distance 0.
fn spatial_blend(f: &crate::managed::Fields) -> f32 {
    if let Some(v) = f.float("crysirror.spatialBlend") {
        return (v as f32).clamp(0., 1.);
    }
    f.fields("panLevelCustomCurve").and_then(|c| crate::particles::curve(c, 0.)).unwrap_or(0.).clamp(0., 1.)
}

/// Distance attenuation and listener-relative pan (-1 left .. 1 right) of
/// source `id` for the enabled AudioListener: logarithmic (min/d),
/// linear or custom rolloff (curve over distance / max distance) between
/// min and max distance; spread narrows the pan. Doppler is not applied.
fn spatial(e: &Engine, id: i32, f: &crate::managed::Fields) -> Result<Option<(f32, f32)>> {
    let w = e.world()?;
    let listener = active_listener(&w);
    let Some(listener) = listener else { return Ok(None) };
    let lm = w.world_matrix(w.transform_of(w.owner(listener)?)?)?;
    let sm = w.world_matrix(w.transform_of(w.owner(id)?)?)?;
    drop(w);
    let delta = sm.w_axis.truncate() - lm.w_axis.truncate();
    let d = delta.length();
    let n = |key: &str, def: f32| f.float(key).map_or(def, |v| v as f32);
    let (min, max) = (n("MinDistance", 1.).max(1e-4), n("MaxDistance", 500.).max(1e-4));
    let attenuation = match f.int("rolloffMode").unwrap_or(0) {
        1 => 1. - ((d - min) / (max - min).max(1e-4)).clamp(0., 1.),
        2 => f.fields("rolloffCustomCurve").and_then(|c| crate::particles::curve(c, (d / max).clamp(0., 1.))).unwrap_or(1.),
        _ => min / d.clamp(min, max),
    };
    let (_, rot, _) = lm.to_scale_rotation_translation();
    let local = rot.inverse() * delta;
    // Spread in degrees: a script override, else the curve (fraction of 360).
    let spread = f.float("crysirror.spread").map(|v| v as f32).unwrap_or_else(|| f.fields("spreadCustomCurve").and_then(|c| crate::particles::curve(c, (d / max).clamp(0., 1.))).unwrap_or(0.) * 360.);
    let pan = if d > 1e-5 { (local.x / d) * (1. - spread.clamp(0., 360.).min(180.) / 180.) } else { 0. };
    Ok(Some((attenuation.clamp(0., 1.), pan.clamp(-1., 1.))))
}

impl Channel {
    fn release_legacy3_seek(&mut self, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        if let Some(ticket) = self.legacy3_seek {
            host.release_audio_seek(client, ticket)?;
            self.legacy3_seek = None;
        }
        Ok(())
    }

    fn update_legacy3_cursor(
        &mut self,
        e: &Engine,
        host: &mut dyn HostServices,
        client: ClientId,
        v: &Voice,
    ) -> Result<()> {
        if self.one_shot || v.legacy3_start_frame.is_none() {
            return Ok(());
        }
        if v.legacy3_seek_pending {
            self.release_legacy3_seek(host, client)?;
            let frame = v.legacy3_start_frame.context("Unity 3.x requested PCM seek")?;
            match host.begin_audio_seek(client, self.id, frame) {
                Ok(ticket) => {
                    self.legacy3_seek = Some(ticket);
                    {
                        let mut audio = e.audio()?;
                        if let Some(state) = audio.voices.get_mut(&self.owner)
                            && state.revision == self.revision
                        {
                            state.legacy3_seek_pending = false;
                        } else {
                            drop(audio);
                            self.release_legacy3_seek(host, client)?;
                            return Ok(());
                        }
                    }
                }
                // Older host implementations restart at the exact frame.
                Err(crysirror_core::Error::Unsupported(_)) => {
                    if let Some(state) = e.audio()?.voices.get_mut(&self.owner)
                        && state.revision == self.revision
                    {
                        state.revision = state.revision.wrapping_add(1);
                        state.legacy3_seek_pending = false;
                        state.legacy3_primary_live = None;
                    }
                    return Ok(());
                }
                Err(error) => return Err(error.into()),
            }
        }
        if let Some(ticket) = self.legacy3_seek {
            let phase = host.audio_seek_preparation(client, ticket)?;
            if phase.phase == AudioPreparePhase::Pending {
                return Ok(());
            }
            self.release_legacy3_seek(host, client)?;
            ensure!(
                phase.phase == AudioPreparePhase::Ready,
                "Unity 3.x PCM seek: {}",
                phase.error.as_deref().unwrap_or("cursor publication failed")
            );
        }
        match host.audio_info(client, self.id) {
            Ok(Some(observed)) => {
                if let Some(state) = e.audio()?.voices.get_mut(&self.owner)
                    && state.revision == self.revision
                {
                    state.legacy3_pcm_frame = Some(observed.position_frames);
                    state.legacy3_primary_live = Some(observed.source_playing);
                }
            }
            Ok(None) | Err(crysirror_core::Error::Unsupported(_)) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }
}

impl Output {
    /// Sample the completed host cursor before dispatching the next guest frame.
    pub(crate) fn observe_transport(
        &self,
        e: &Engine,
        host: &dyn HostServices,
        client: ClientId,
    ) -> Result<()> {
        let version = e.unity_version.as_str();
        if e.build_target != Some(24)
            || !(version.starts_with("6000.") || matches!(version, "2023.1.22f1" | "2023.2.22f1"))
        {
            return Ok(());
        }
        for voice in e.audio()?.voices.values_mut() {
            voice.observed_source_frame = None;
        }
        for channel in &self.channels {
            if channel.one_shot || !matches!(channel.stage, Stage::Live) {
                continue;
            }
            let status = match host.audio_info(client, channel.id) {
                Ok(status) => status,
                Err(crysirror_core::Error::Unsupported(_)) => return Ok(()),
                Err(error) => return Err(error.into()),
            };
            if let Some((id, serial)) = channel.playable {
                playables::observe(id, serial, status.map(|s| (s.position_frames, s.source_rate, s.source_playing && !s.paused)))?;
                continue;
            }
            if let Some(voice) = e.audio()?.voices.get_mut(&channel.owner)
                .filter(|v| v.playing && v.revision == channel.revision)
            {
                voice.observed_source_frame = status
                    .filter(|snapshot| snapshot.source_rate > 0)
                    .map(|snapshot| (snapshot.position_frames, snapshot.source_rate));
            }
        }
        Ok(())
    }

    fn start(
        &mut self,
        e: &Engine,
        owner: i32,
        clip: i32,
        revision: u64,
        level: f32,
        one_shot: bool,
    ) -> Result<()> {
        if super::loading::state(e, clip)? == 0 {
            super::loading::request(e, clip, false)?;
        }
        let stage = match super::loading::state(e, clip)? {
            2 => Stage::Queued(source(e, clip)?),
            1 => Stage::AwaitClip(clip),
            _ => anyhow::bail!("AudioClip {clip} failed to load"),
        };
        self.next = self
            .next
            .checked_add(1)
            .context("Unity audio channel space exhausted")?;
        self.channels.push(Channel {
            playable: None,
            id: self.next,
            owner,
            revision,
            one_shot,
            level,
            stage,
            controls: None,
            legacy3_seek: None,
        });
        Ok(())
    }

    /// Stream each AudioSource-registered provider (clip_provider) as a
    /// ring voice at the provider's rate, consuming its queue in real time.
    fn sync_providers(&mut self, e: &Engine, host: &mut dyn HostServices, client: ClientId) -> Result<()> {
        let mut registered: Vec<(i32, Option<i32>)> = {
            let audio = e.audio()?;
            if audio.config.disabled {
                Vec::new()
            } else {
                audio.provider_sources.iter().map(|(&p, &s)| (p, s)).collect()
            }
        };
        // A clip may outlive its output GameObject. Stop its old ring on
        // the same sync as a disconnect, never reroute a deleted source
        // to the direct (None) output. Do not nest World and Audio locks.
        if registered.iter().any(|(_, source)| source.is_some()) {
            let mut retired = Vec::new();
            {
                let w = e.world()?;
                registered.retain(|&(id, source)| {
                    let alive = source.is_none_or(|s| w.objects.contains_key(&s));
                    if !alive { retired.push(id); }
                    alive
                });
            }
            if !retired.is_empty() {
                let mut audio = e.audio()?;
                for id in retired { audio.provider_sources.remove(&id); }
            }
        }
        let stale: Vec<i32> = self.provider_rings.keys().copied().filter(|p| !registered.iter().any(|r| r.0 == *p)).collect();
        for p in stale {
            if let Some((channel, ..)) = self.provider_rings.remove(&p) {
                host.submit_audio(client, AudioRequest::Stop { channel, fade_ms: 0. })?;
            }
        }
        let now = e.clock()?.realtime;
        for (p, source) in registered {
            let Some((channels, rate)) = super::provider::format(e, p)? else { continue };
            let (channel, cursor, from) = match self.provider_rings.get(&p) {
                Some(&r) => r,
                None => {
                    self.next = self.next.checked_add(1).context("Unity audio channel space exhausted")?;
                    let gain = match source {
                        None => 1.,
                        Some(source) => {
                            let muted = props::component_fields(e, source)
                                .is_ok_and(|(f, _)| f.bool("Mute") == Some(true));
                            if muted { 0. } else { props::get_num(e, source, "m_Volume", 1.0)? as f32 }
                        }
                    };
                    let parameters = AudioParameters { gain, rate: 1., pan: 0.5, looping: true, ..Default::default() };
                    host.submit_audio(client, AudioRequest::PlayPcmRing { channel: self.next, rate, frames: vec![[0.; 2]; HOOK_RING as usize], start_frame: 0, parameters })?;
                    (self.next, 0, now)
                }
            };
            let due = ((now - from).max(0.) * f64::from(rate)) as usize;
            let samples = super::provider::take_samples(e, p, due.min(HOOK_RING as usize) * channels)?.unwrap_or_default();
            let mut frames: Vec<[f32; 2]> = samples.chunks_exact(channels).map(|f| if channels == 1 { [f[0], f[0]] } else { [f[0], f[1]] }).collect();
            // An underrun plays silence rather than stale ring frames.
            frames.resize(due.min(HOOK_RING as usize), [0.; 2]);
            if !frames.is_empty() {
                host.submit_audio(client, AudioRequest::PcmRingWrite { channel, offset: cursor, frames })?;
            }
            let written = due.min(HOOK_RING as usize) as u32;
            self.provider_rings.insert(p, (channel, (cursor + written) % HOOK_RING, from + due as f64 / f64::from(rate)));
        }
        Ok(())
    }

    pub(crate) fn sync(
        &mut self,
        e: &Engine,
        host: &mut dyn HostServices,
        client: ClientId,
        pool: &TaskPool,
    ) -> Result<()> {
        let hook_pcm = std::mem::take(&mut e.dsp.lock().map_err(|_| anyhow::anyhow!("DSPGraph lock"))?.pcm);
        if e.audio()?.config.disabled {
            if let Some((channel, _)) = self.hook_ring.take() {
                host.submit_audio(client, AudioRequest::Stop { channel, fade_ms: 0. })?;
            }
        } else if !hook_pcm.is_empty() {
            let (channel, cursor) = match self.hook_ring {
                Some(r) => r,
                None => {
                    self.next = self.next.checked_add(1).context("Unity audio channel space exhausted")?;
                    let parameters = AudioParameters { gain: 1., rate: 1., pan: 0.5, looping: true, ..Default::default() };
                    host.submit_audio(client, AudioRequest::PlayPcmRing { channel: self.next, rate: 48000, frames: vec![[0.; 2]; HOOK_RING as usize], start_frame: 0, parameters })?;
                    (self.next, 0)
                }
            };
            let tail = &hook_pcm[hook_pcm.len().saturating_sub(HOOK_RING as usize)..];
            host.submit_audio(client, AudioRequest::PcmRingWrite { channel, offset: cursor, frames: tail.to_vec() })?;
            self.hook_ring = Some((channel, (cursor + tail.len() as u32) % HOOK_RING));
        }
        self.sync_providers(e, host, client)?;
        let now = e.clock()?.realtime;
        let voices: BTreeMap<i32, (Voice, Vec<(i32, f64, f32)>)> = e
            .audio()?
            .voices
            .iter_mut()
            .map(|(&id, v)| {
                if v.scheduled_end.is_some_and(|end| now >= end) {
                    v.playing = false;
                    v.cursor = 0.;
                    v.scheduled_end = None;
                }
                let shots = std::mem::take(&mut v.one_shots);
                (id, (v.clone(), shots))
            })
            .collect();
        if e.since(2023, 2) {
            self.sync_playables(e, now)?;
        }
        self.primary.retain(|id, _| voices.contains_key(id));
        for (&owner, (v, shots)) in &voices {
            if v.playing
                && v.started <= now
                && let Some(clip) = v.clip
                && self.primary.get(&owner) != Some(&v.revision)
            {
                self.start(e, owner, clip, v.revision, 1., false)?;
                self.primary.insert(owner, v.revision);
            }
            for &(clip, _, level) in shots {
                self.start(e, owner, clip, v.stop_shots, level, true)?;
            }
        }
        let mut i = 0;
        while i < self.channels.len() {
            let c = &mut self.channels[i];
            let track = c.playable.and_then(|(id, _)| self.playables.get(&id));
            let current = if c.playable.is_some() {
                track.map(|t| &t.voice)
            } else {
                voices.get(&c.owner).map(|x| &x.0)
            }.filter(|v| {
                if c.one_shot {
                    c.revision == v.stop_shots
                } else {
                    v.playing && v.revision == c.revision
                }
            });
            let Some(v) = current else {
                c.release_legacy3_seek(host, client)?;
                if let Stage::Publishing(ticket) = c.stage {
                    host.release_audio(client, ticket)?;
                }
                if matches!(c.stage, Stage::Live | Stage::Publishing(_)) {
                    host.submit_audio(
                        client,
                        AudioRequest::Stop {
                            channel: c.id,
                            fade_ms: 0.,
                        },
                    )?;
                }
                self.channels.swap_remove(i);
                continue;
            };
            let mut settings = Controls::read(e, c.owner, c.level, c.one_shot, v)?;
            if let Some(track) = track {
                track.controls(&mut settings)?;
            }
            if e.audio()?.capture.is_some() {
                settings.gain = 0.;
            }
            match &mut c.stage {
                Stage::AwaitClip(id) => match super::loading::state(e, *id)? {
                    1 => {}
                    2 => c.stage = Stage::Queued(source(e, *id)?),
                    0 => {
                        // An explicit unload occurred before this voice reached the mixer.
                        if c.one_shot && let Some(v) = e.audio()?.voices.get_mut(&c.owner) {
                            v.outstanding_shots = v.outstanding_shots.saturating_sub(1);
                        }
                        self.channels.swap_remove(i);
                        continue;
                    }
                    _ => anyhow::bail!("AudioClip {id} failed to load"),
                },
                Stage::Queued(source) => match pool.reserve() {
                    Ok(permit) => {
                        let src = source.clone();
                        let storage = e.storage.clone();
                        let setups = e.audio()?.vorbis_setups.clone();
                        c.stage = Stage::Converting(
                            permit
                                .spawn(move |cancel| convert(src, &*storage, &setups, &cancel))?,
                        );
                    }
                    Err(e) if e.is::<crysirror_tasks::CapacityExceeded>() => {}
                    Err(e) => return Err(e),
                },
                Stage::Converting(job) => {
                    if let Some(source) = job.poll_owner()? {
                        let parameters = AudioParameters {
                            start_ms: if c.one_shot {
                                0
                            } else {
                                (v.cursor * 1000.).round() as u64
                            },
                            start_frame: if c.one_shot { None } else { v.legacy3_start_frame },
                            gain: settings.gain,
                            rate: settings.rate,
                            pan: settings.pan,
                            paused: settings.paused,
                            looping: settings.looping,
                            ..Default::default()
                        };
                        c.stage = match source {
                            Prepared::Encoded(source) => Stage::Publishing(host.begin_audio(
                                client,
                                AudioRequest::Play {
                                    channel: c.id,
                                    source,
                                    intro: None,
                                    parameters,
                                },
                            )?),
                            Prepared::Pcm(source) => {
                                host.submit_audio(
                                    client,
                                    AudioRequest::PlayPcm {
                                        channel: c.id,
                                        source,
                                        parameters,
                                    },
                                )?;
                                Stage::Live
                            }
                        };
                        c.controls = Some(settings);
                        // The queued request used the latest offset, with no
                        // already allocated voice to seek.
                        if !c.one_shot && v.legacy3_seek_pending
                            && let Some(state) = e.audio()?.voices.get_mut(&c.owner)
                            && state.revision == c.revision
                        {
                            state.legacy3_seek_pending = false;
                        }
                    }
                }
                Stage::Publishing(ticket) => {
                    let status = host.audio_preparation(client, *ticket)?;
                    if status.phase != AudioPreparePhase::Pending {
                        host.release_audio(client, *ticket)?;
                        ensure!(
                            status.phase == AudioPreparePhase::Ready,
                            "Unity AudioSource {}: {}",
                            c.owner,
                            status.error.as_deref().unwrap_or("preparation failed")
                        );
                        c.stage = Stage::Live;
                    }
                }
                Stage::Live => {
                    let old = c.controls.context("Unity audio controls")?;
                    if old.paused != settings.paused {
                        host.submit_audio(
                            client,
                            AudioRequest::Pause {
                                channel: c.id,
                                paused: settings.paused,
                                fade_ms: 0.,
                            },
                        )?;
                    }
                    if old.gain != settings.gain {
                        host.submit_audio(
                            client,
                            AudioRequest::SetGain {
                                channel: c.id,
                                gain: settings.gain,
                                fade_ms: 0.,
                            },
                        )?;
                    }
                    if old.rate != settings.rate {
                        host.submit_audio(
                            client,
                            AudioRequest::SetRate {
                                channel: c.id,
                                rate: settings.rate,
                            },
                        )?;
                    }
                    if old.looping != settings.looping {
                        host.submit_audio(
                            client,
                            AudioRequest::SetLooped {
                                channel: c.id,
                                looping: settings.looping,
                                loop_start: None,
                            },
                        )?;
                    }
                    if old.pan != settings.pan {
                        host.submit_audio(
                            client,
                            AudioRequest::SetPan {
                                channel: c.id,
                                pan: settings.pan,
                                fade_ms: 0.,
                            },
                        )?;
                    }
                    c.controls = Some(settings);
                    let playing = (v.legacy3_start_frame.is_some() || !settings.paused)
                        && host.audio_playing(client, c.id)?;
                    if playing {
                        c.update_legacy3_cursor(e, host, client, v)?;
                    }
                    if !settings.paused && !playing {
                        if let Some((id, serial)) = c.playable {
                            playables::observe(id, serial, None)?;
                        }
                        c.release_legacy3_seek(host, client)?;
                        if !c.one_shot && v.legacy3_start_frame.is_some()
                            && let Some(state) = e.audio()?.voices.get_mut(&c.owner)
                            && state.revision == c.revision
                        {
                            state.legacy3_primary_live = Some(false);
                        }
                        if c.one_shot
                            && let Some(v) = e.audio()?.voices.get_mut(&c.owner)
                            && c.revision == v.stop_shots
                        {
                            v.outstanding_shots = v
                                .outstanding_shots
                                .checked_sub(1)
                                .context("AudioSource retired an untracked one-shot")?;
                        }
                        self.channels.swap_remove(i);
                        continue;
                    }
                }
            }
            i += 1;
        }
        Ok(())
    }
}

/// A decoder kept per clip for sample taps (GetOutputData/GetSpectrumData
/// of clips without readable PCM). Reads seek only when the window moves
/// backwards or jumps ahead.
pub(super) struct Tap {
    decoder: Box<dyn crysirror_audio::decoder::AudioSource>,
    next: u64,
}

/// A decoder over a clip's imported or runtime samples (stereo frames).
pub(crate) fn clip_decoder(e: &Engine, clip: i32) -> Result<Box<dyn crysirror_audio::decoder::AudioSource>> {
    let src = source(e, clip)?;
    let setups = e.audio()?.vorbis_setups.clone();
    Ok(match convert(src, &*e.storage, &setups, &Default::default())? {
        Prepared::Encoded(stream) => crysirror_audio::decoder::open_memory(stream.bytes, None)?,
        Prepared::Pcm(pcm) => crysirror_audio::decoder::open_pcm(pcm),
    })
}

/// `n` stereo frames of a clip ending at `seconds`, and the clip rate.
pub(crate) fn tap_window(e: &Engine, clip: i32, seconds: f64, n: usize) -> Result<(u32, Vec<[f32; 2]>)> {
    // Mutable resident clips must reflect SetData immediately. Reading the
    // current buffer also avoids allocating a second decoded clip for a meter.
    let cached = {
        let mut audio = e.audio()?;
        if let Some(pcm) = audio.runtime_clips.get(&clip).filter(|p| matches!(p.channels, 1 | 2)) {
            let rate = pcm.rate as u32;
            let end = (seconds.max(0.) * f64::from(rate)) as usize;
            let mut out = vec![[0.; 2]; n];
            let width = pcm.channels as usize;
            for (frame, sample) in out[n.saturating_sub(end)..].iter_mut().zip(
                pcm.samples.chunks_exact(width).skip(end.saturating_sub(n))
            ) {
                *frame = [sample[0], sample[width - 1]];
            }
            return Ok((rate, out));
        }
        audio.taps.remove(&clip)
    };
    // Instance IDs are local to a player. Never reuse a different session's
    // decoder, and do not hold the audio lock during asset reads or seeks.
    let mut tap = match cached {
        Some(tap) => tap,
        None => Tap { decoder: clip_decoder(e, clip)?, next: 0 },
    };
    let rate = tap.decoder.sample_rate();
    let end = (seconds.max(0.0) * f64::from(rate)) as u64;
    let start = end.saturating_sub(n as u64);
    if start < tap.next || start > tap.next + u64::from(rate) {
        tap.decoder.seek(start.min(tap.decoder.frame_count().unwrap_or(u64::MAX)))?;
        tap.next = start;
    }
    let mut skip = vec![[0.0f32; 2]; (start.saturating_sub(tap.next)).min(4096) as usize];
    while tap.next < start {
        let want = ((start - tap.next) as usize).min(skip.len());
        let got = tap.decoder.read(&mut skip[..want])?;
        if got == 0 {
            break;
        }
        tap.next += got as u64;
    }
    let mut out = vec![[0.0f32; 2]; n];
    let lead = n - (end - start) as usize;
    let mut done = lead;
    while done < n {
        let got = tap.decoder.read(&mut out[done..])?;
        if got == 0 {
            break;
        }
        done += got;
    }
    tap.next += (done - lead) as u64;
    let mut audio = e.audio()?;
    if audio.taps.len() >= 8 && let Some(&key) = audio.taps.keys().next() {
        audio.taps.remove(&key);
    }
    audio.taps.insert(clip, tap);
    Ok((rate, out))
}

#[cfg(test)]
pub(crate) fn decoded_clip_sample(e: &Engine, clip: i32) -> Result<(u32, usize, f32)> {
    let src = bank_source(e, clip)?;
    let Prepared::Encoded(stream) =
        convert(src, &*e.storage, &Default::default(), &Default::default())?
    else {
        anyhow::bail!("expected encoded audio");
    };
    let mut decoder = crysirror_audio::decoder::open_memory(stream.bytes, None)?;
    let mut buffer = [[0.; 2]; 2048];
    let mut count = 0;
    let mut peak = 0f32;
    while count < 96000 {
        let n = decoder.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        peak = buffer[..n]
            .iter()
            .flatten()
            .fold(peak, |a, b| a.max(b.abs()));
        count += n;
    }
    Ok((decoder.sample_rate(), count, peak))
}

/// Keep extension lookups and spatial attenuation on the same listener.
pub(super) fn active_listener(w: &crate::native::world::World) -> Option<i32> {
    use crate::native::world::Kind;
    w.component_ids(81).iter().copied().find(|&id| {
        w.objects.get(&id).is_some_and(|o| matches!(&o.kind, Kind::Component(rc)
            if rc.fields.bool("m_Enabled").unwrap_or(rc.enabled) && w.active_in_hierarchy(rc.go)))
    })
}

#[cfg(test)]
mod typed_source_tests;
