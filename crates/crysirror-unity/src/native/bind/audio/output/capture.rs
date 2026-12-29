// SPDX-License-Identifier: MPL-2.0
//! AudioRenderer uses the normal source conversion, controls, resampler and
//! stereo mixer. Offline tracks are local to one recording, never host voices.
use super::super::{Engine, R, Runtime, Shared, Value, Voice, bool_arg, boolean, host, mixer, on};
use super::{Controls, Prepared, convert, source};
use crysirror_audio::{
    decoder,
    mixer::{Mixer, MixerConfig, VoiceHandle, VoiceSpec},
};
use std::collections::BTreeMap;

const RENDERER: &str = "UnityEngine.AudioRenderer";
const RATE: usize = 48000;
const TRACK_LIMIT: usize = 64;
const SINK_LIMIT: usize = 8;
const CLIENT: u32 = 1;
type Route = (i32, usize);

struct Sink {
    route: Route,
    address: usize,
    samples: usize,
    exclude: bool,
}
struct Track {
    owner: i32,
    revision: u64,
    shot: bool,
    level: f32,
    start: f64,
    mixer: Mixer,
    handle: VoiceHandle,
    looping: bool,
}
impl Track {
    fn new(
        e: &Engine,
        id: i32,
        v: &Voice,
        clip: i32,
        shot: bool,
        level: f32,
        start: f64,
        begin: f64,
    ) -> anyhow::Result<Self> {
        let setups = e.audio()?.vorbis_setups.clone();
        let mut src = match convert(source(e, clip)?, &*e.storage, &setups, &Default::default())? {
            Prepared::Encoded(s) => decoder::open_memory(s.bytes, None)?,
            Prepared::Pcm(s) => decoder::open_pcm(s),
        };
        let c = Controls::read(e, id, level, shot, v)?;
        let mut cursor = if shot { 0. } else { v.cursor };
        cursor += (begin - start).max(0.) * f64::from(c.rate);
        let mut pos = (cursor * f64::from(src.sample_rate())) as u64;
        if let Some(n) = src.frame_count().filter(|n| *n > 0) {
            pos = if c.looping { pos % n } else { pos.min(n) };
        }
        if pos > 0 {
            src.seek(pos)?;
        }
        let mut mixer = Mixer::new(MixerConfig {
            max_voices: 1,
            ..Default::default()
        })?;
        let handle = mixer.play(
            CLIENT,
            src,
            VoiceSpec {
                looping: c.looping,
                ..Default::default()
            },
        )?;
        Ok(Self {
            owner: id,
            revision: if shot { v.stop_shots } else { v.revision },
            shot,
            level,
            start,
            mixer,
            handle,
            looping: c.looping,
        })
    }
    fn active(&self, v: &Voice) -> bool {
        if self.shot {
            v.stop_shots == self.revision && self.mixer.is_playing(CLIENT, self.handle)
        } else {
            v.playing && v.revision == self.revision
        }
    }
    fn render(
        &mut self,
        e: &Engine,
        v: &Voice,
        begin: f64,
        out: &mut [[f32; 2]],
    ) -> anyhow::Result<()> {
        if !self.mixer.is_playing(CLIENT, self.handle) {
            return Ok(());
        }
        let c = Controls::read(e, self.owner, self.level, self.shot, v)?;
        if c.paused {
            return Ok(());
        }
        let frame = |t: f64| (((t - begin).max(0.) * RATE as f64).round() as usize).min(out.len());
        let first = frame(self.start);
        let last = if self.shot {
            out.len()
        } else {
            v.scheduled_end.map_or(out.len(), frame)
        };
        if last <= first {
            return Ok(());
        }
        if self.looping != c.looping {
            self.mixer
                .set_looped(CLIENT, self.handle, c.looping, None)?;
            self.looping = c.looping;
        }
        self.mixer.set_playback_rate(CLIENT, self.handle, c.rate)?;
        self.mixer.set_pan(CLIENT, self.handle, c.pan, 0.)?;
        self.mixer.render(&mut out[first..last])?;
        for s in out[first..last].iter_mut().flatten() {
            *s *= c.gain;
        }
        Ok(())
    }
}
#[derive(Default)]
pub(in crate::native::bind::audio) struct Capture {
    epoch: f64,
    frames: u64,
    tracks: Vec<Track>,
    sinks: Vec<Sink>,
    shots: Vec<(i32, u64, i32, f64, f32)>,
}
impl Capture {
    pub(in crate::native::bind::audio) fn shot(
        &mut self,
        id: i32,
        revision: u64,
        clip: i32,
        time: f64,
        level: f32,
    ) -> R<()> {
        if self.shots.len() >= TRACK_LIMIT {
            return Err(host("audio capture one-shot limit"));
        }
        self.shots.push((id, revision, clip, time, level));
        Ok(())
    }
    fn due(&self, now: f64) -> u64 {
        (((now - self.epoch) * RATE as f64).round() as u64).saturating_sub(self.frames)
    }
    pub(in crate::native::bind::audio) fn mix(&mut self, e: &Engine, n: usize) -> anyhow::Result<Vec<Vec<[f32; 2]>>> {
        let voices: BTreeMap<i32, Voice> = e
            .audio()?
            .voices
            .iter()
            .map(|(id, v)| (*id, v.clone()))
            .collect();
        let begin = e.clock()?.realtime - n as f64 / RATE as f64;
        self.tracks
            .retain(|t| voices.get(&t.owner).is_some_and(|v| t.active(v)));
        for (&id, v) in &voices {
            if v.playing
                && let Some(clip) = v.clip
                && !self.tracks.iter().any(|t| t.owner == id && !t.shot)
            {
                anyhow::ensure!(self.tracks.len() < TRACK_LIMIT, "too many capture voices");
                self.tracks
                    .push(Track::new(e, id, v, clip, false, 1., v.started, begin)?);
            }
        }
        for (id, revision, clip, time, level) in self.shots.drain(..) {
            if let Some(v) = voices.get(&id).filter(|v| v.stop_shots == revision) {
                anyhow::ensure!(self.tracks.len() < TRACK_LIMIT, "too many capture voices");
                self.tracks
                    .push(Track::new(e, id, v, clip, true, level, time, begin)?);
            }
        }
        let mut sums = vec![vec![[0f32; 2]; n]; self.sinks.len() + 1];
        let mut scratch = vec![[0.; 2]; n];
        for track in &mut self.tracks {
            let v = &voices[&track.owner];
            scratch.fill([0.; 2]);
            track.render(e, v, begin, &mut scratch)?;
            let mut exclude = false;
            let mut add = |idx: usize| {
                for (dst, input) in sums[idx].iter_mut().flatten().zip(scratch.iter().flatten()) {
                    *dst += *input;
                }
            };
            for (i, sink) in self.sinks.iter().enumerate() {
                if mixer::contains(e, sink.route, v.route)? {
                    add(i + 1);
                    exclude |= sink.exclude;
                }
            }
            if !exclude {
                add(0);
            }
        }
        Ok(sums)
    }
    fn render(&mut self, e: &Engine, vm: &mut Runtime, address: usize, samples: usize) -> R<bool> {
        let n = self.due(e.clock()?.unscaled_time);
        // One second of stereo per read, with at most eight additional taps.
        if n == 0 || n > RATE as u64 || samples != n as usize * 2 {
            return Ok(false);
        }
        if self.sinks.iter().any(|s| s.samples != samples) {
            self.sinks.clear();
            return Ok(false);
        }
        let mut addresses = vec![address];
        addresses.extend(self.sinks.iter().map(|s| s.address));
        for (i, addr) in addresses.iter().enumerate() {
            if vm.check_guest_range(*addr, samples * 4).is_err()
                || addresses[..i]
                    .iter()
                    .any(|b| addr.abs_diff(*b) < samples * 4)
            {
                self.sinks.clear();
                return Ok(false);
            }
        }
        let outputs = self
            .mix(e, n as usize)
            .map_err(|err| host(format!("audio capture: {err:#}")))?;
        for (addr, out) in addresses.into_iter().zip(outputs) {
            let bytes = out
                .into_iter()
                .flatten()
                .flat_map(f32::to_ne_bytes)
                .collect::<Vec<_>>();
            vm.write_native(addr, &bytes)?;
        }
        self.frames += n;
        self.sinks.clear();
        Ok(true)
    }
}
pub(in crate::native::bind::audio) fn install(vm: &mut Runtime, e: &Shared) {
    on(
        vm,
        e,
        RENDERER,
        &["Internal_AudioRenderer_Start"],
        0,
        true,
        |e, _, _| {
            let epoch = e.clock()?.unscaled_time;
            let mut audio = e.audio()?;
            if audio.capture.is_some() {
                return Ok(boolean(false));
            }
            audio.capture = Some(Capture {
                epoch,
                ..Default::default()
            });
            Ok(boolean(true))
        },
    );
    on(
        vm,
        e,
        RENDERER,
        &["Internal_AudioRenderer_Stop"],
        0,
        true,
        |e, _, _| Ok(boolean(e.audio()?.capture.take().is_some())),
    );
    on(
        vm,
        e,
        RENDERER,
        &["Internal_AudioRenderer_GetSampleCountForCaptureFrame"],
        0,
        true,
        |e, _, _| {
            let now = e.clock()?.unscaled_time;
            let n = e.audio()?.capture.as_ref().map_or(0, |c| c.due(now));
            Ok(Some(Value::I32(
                i32::try_from(n).map_err(|_| host("audio capture frame count"))?,
            )))
        },
    );
    on(
        vm,
        e,
        RENDERER,
        &["Internal_AudioRenderer_AddMixerGroupSink"],
        4,
        true,
        |e, vm, a| {
            if a[0].is_null() || e.audio()?.capture.is_none() {
                return Ok(boolean(false));
            }
            let id = e.world()?.id(&a[0])?;
            let route = mixer::group_route(e, vm, id)?;
            let address = a[1].as_native_int()? as usize;
            let samples = a[2].as_i32()? as usize;
            let exclude = bool_arg(&a[3])?;
            if samples == 0
                || samples > 2 * RATE
                || samples % 2 != 0
                || vm.check_guest_range(address, samples * 4).is_err()
            {
                return Ok(boolean(false));
            }
            let mut audio = e.audio()?;
            let Some(c) = audio.capture.as_mut() else {
                return Ok(boolean(false));
            };
            if c.sinks.len() >= SINK_LIMIT || c.sinks.iter().any(|s| s.route == route) {
                return Ok(boolean(false));
            }
            c.sinks.push(Sink {
                route,
                address,
                samples,
                exclude,
            });
            Ok(boolean(true))
        },
    );
    on(
        vm,
        e,
        RENDERER,
        &["Internal_AudioRenderer_Render"],
        2,
        true,
        |e, vm, a| {
            let address = a[0].as_native_int()? as usize;
            let samples = a[1].as_i32()? as usize;
            let Some(mut capture) = e.audio()?.capture.take() else {
                return Ok(boolean(false));
            };
            let result = capture.render(e, vm, address, samples);
            e.audio()?.capture = Some(capture);
            Ok(boolean(result?))
        },
    );
}
