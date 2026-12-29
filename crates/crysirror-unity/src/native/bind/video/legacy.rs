// SPDX-License-Identifier: MPL-2.0
//! Legacy UnityEngineInternal.Video is a pull API. No scene component,
//! AudioSource or player-owned Texture2D is created. A manager owns its
//! streams, roots their delegates and delivers callbacks only from Update.
use super::*;
use crate::native::math::put;
use crysirror_dotnet::clr::heap::RootedObject;
use crysirror_video::{Frame, VideoStream};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Cursor,
    sync::{Arc, Mutex},
    thread::JoinHandle,
};
mod movie;
mod output;
pub(crate) use movie::{Movie,advance_movies};
const M: &str = "UnityEngineInternal.Video.VideoPlaybackMgr";
const V: &str = "UnityEngineInternal.Video.VideoPlayback";

struct Track {
    stream: Box<dyn VideoStream>,
    /// The first audio track, when the shared decoder reads one.
    audio: Option<Box<dyn crysirror_audio::decoder::AudioSource>>,
    frame: Frame,
    next: Option<Frame>,
    index: u64,
    time: f64,
    duration: Option<f64>,
    count: Option<u64>,
    dirty: bool,
}

impl Track {
    fn open(data: Vec<u8>) -> anyhow::Result<Self> {
        let input = Cursor::new(data.as_slice());
        let duration = match crysirror_video::sniff(&data)? {
            crysirror_video::Container::Ogg => {
                let mut duration=None;
                crysirror_video::theora::decode_video_with_metadata(input,||false,|info|{duration=info.duration_ms;Ok(())},|_|Ok(false))?;
                duration
            },
            crysirror_video::Container::WebM => crysirror_video::webm::info(input)?.duration_ms,
            crysirror_video::Container::Avi => crysirror_video::avi::stream::Movie::open(input)
                .ok()
                .and_then(|m| m.metadata().duration_ms),
            _ => None,
        }
        .map(|n| n as f64);
        let hint = match crysirror_video::sniff(&data)? {
            crysirror_video::Container::WebM => Some("webm"),
            crysirror_video::Container::Ogg => Some("ogg"),
            _ => Some("mp4"),
        };
        let audio = crysirror_audio::decoder::open_reader(Box::new(Cursor::new(data.clone())), hint).ok();
        let mut stream = crysirror_video::open(data)?;
        let frame = stream
            .next_frame()?
            .ok_or_else(|| anyhow::anyhow!("empty video"))?;
        let next = stream.next_frame()?;
        let count = duration
            .zip(stream.info().fps)
            .map(|(ms, hz)| (ms * hz / 1000.).round() as u64);
        let mut t = Self {
            stream,
            audio,
            frame,
            next,
            time: 0.,
            index: 0,
            duration,
            count,
            dirty: true,
        };
        t.observe_end();
        Ok(t)
    }
    fn observe_end(&mut self) {
        if self.next.is_none() {
            self.count = Some(self.index + 1);
            let last = self.frame.pts_ms as f64;
            if self.duration.is_none_or(|end| end <= last) {
                self.duration = Some(
                    last + self
                        .stream
                        .info()
                        .fps
                        .filter(|hz| *hz > 0.)
                        .map_or(1., |hz| 1000. / hz),
                );
            }
        }
    }
    fn rewind(&mut self) -> anyhow::Result<()> {
        self.stream.rewind()?;
        self.frame = self
            .stream
            .next_frame()?
            .ok_or_else(|| anyhow::anyhow!("empty video on rewind"))?;
        self.next = self.stream.next_frame()?;
        self.index = 0;
        self.time = 0.;
        self.dirty = true;
        Ok(())
    }
    fn step(&mut self) -> anyhow::Result<bool> {
        let Some(frame) = self.next.take() else {
            return Ok(false);
        };
        self.frame = frame;
        self.next = self.stream.next_frame()?;
        self.index += 1;
        self.dirty = true;
        self.observe_end();
        Ok(true)
    }
    // Without drop permission present every picture, even when the consumer
    // lags behind. A second pull at the same time cannot replay a frame.
    fn catch_up(&mut self, skip: bool) -> anyhow::Result<()> {
        while (skip || !self.dirty)
            && self
                .next
                .as_ref()
                .is_some_and(|f| f.pts_ms as f64 <= self.time)
        {
            self.step()?;
        }
        Ok(())
    }
}

type Pending = JoinHandle<Result<Track, (i32, String)>>;
struct Item {
    owner: isize,
    pending: Option<Pending>,
    track: Option<Track>,
    status: i32,
    ready: Option<RootedObject>,
    error: Option<RootedObject>,
    end: Option<RootedObject>,
    play: bool,
    looping: bool,
    skip: bool,
    speed: f32,
    finished: bool,
    event: bool,
    last: f64,
    /// 2019 seek-completed callback, delivered by the next manager Update.
    seeked: Option<RootedObject>,
    linear: bool,
    target: Option<output::Target>,
    /// Software audio output: sample provider and frames delivered.
    provider: Option<(i32, u64)>,
}

impl Item {
    fn update(&mut self, now: f64) -> Option<(RootedObject, Option<String>)> {
        let dt = (now - self.last).max(0.);
        self.last = now;
        if self.pending.as_ref().is_some_and(|j| j.is_finished()) {
            let result = self
                .pending
                .take()?
                .join()
                .unwrap_or_else(|_| Err((8, "video worker failed".into())));
            return match result {
                Ok(track) => {
                    self.track = Some(track);
                    self.ready.take().map(|cb| (cb, None))
                }
                Err((code, msg)) => {
                    self.status = code;
                    self.play = false;
                    self.error.take().map(|cb| (cb, Some(msg)))
                }
            };
        }
        if self.play && self.track.is_some() {
            if let Err(err) = self.advance(1000. * dt * f64::from(self.speed), false) {
                self.play = false;
                self.status = 5;
                return self.error.take().map(|cb| (cb, Some(err.to_string())));
            }
        }
        if std::mem::take(&mut self.event) {
            return self.end.clone().map(|cb| (cb, None));
        }
        self.seeked.take().map(|cb| (cb, None))
    }
    /// Reposition at the first frame whose time (ms) or index reaches
    /// `target`, clamped to the last frame.
    fn seek(&mut self, target: f64, by_frame: bool) -> anyhow::Result<()> {
        let Some(t) = &mut self.track else { anyhow::bail!("video not ready") };
        t.rewind()?;
        while let Some(next) = &t.next {
            let reached = if by_frame { t.index as f64 >= target } else { next.pts_ms as f64 > target };
            if reached || !t.step()? {
                break;
            }
        }
        t.time = if by_frame { t.frame.pts_ms as f64 } else { target.max(0.) };
        t.dirty = true;
        self.finished = false;
        if let (Some(audio), Some((_, delivered))) = (&mut t.audio, &mut self.provider) {
            let at = (t.time / 1000. * f64::from(audio.sample_rate())) as u64;
            audio.seek(at)?;
            *delivered = at;
        }
        Ok(())
    }
    /// Decode the audio due by the video clock for the software output.
    fn due_audio(&mut self) -> anyhow::Result<Option<(i32, Vec<[f32; 2]>)>> {
        let (Some(t), Some((id, delivered))) = (&mut self.track, &mut self.provider) else { return Ok(None) };
        let Some(audio) = &mut t.audio else { return Ok(None) };
        let target = (t.time / 1000. * f64::from(audio.sample_rate())) as u64;
        if target <= *delivered {
            return Ok(None);
        }
        let mut frames = vec![[0.; 2]; (target - *delivered).min(1 << 16) as usize];
        let n = audio.read(&mut frames)?;
        frames.truncate(n);
        *delivered += n as u64;
        Ok(Some((*id, frames)))
    }
    fn advance(&mut self, ms: f64, single: bool) -> anyhow::Result<()> {
        let Some(t) = &mut self.track else {
            anyhow::bail!("video not ready")
        };
        if single {
            if t.step()? {
                t.time = t.frame.pts_ms as f64;
                return Ok(());
            }
        } else {
            t.time += ms;
            t.catch_up(self.skip)?;
            if t.next.is_some()
                || t.time < t.duration.unwrap_or(f64::INFINITY)
                || t.dirty && !self.skip
            {
                return Ok(());
            }
        }
        if !self.finished {
            self.event = true;
        }
        if self.looping {
            let remain = if single {
                0.
            } else {
                t.time % t.duration.unwrap_or(1.).max(1.)
            };
            t.rewind()?;
            t.time = remain;
            t.catch_up(self.skip)?;
            if let (Some(audio), Some((_, delivered))) = (&mut t.audio, &mut self.provider) {
                audio.seek(0)?;
                *delivered = 0;
            }
        } else {
            self.play = false;
            self.finished = true;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Managers {
    owners: BTreeSet<isize>,
    items: BTreeMap<isize, Item>,
    serial: isize,
    // Releasing a manager need not wait for a blocked guest read, but a
    // detached open still consumes a worker slot until the read returns.
    opening: Arc<()>,
}
impl Managers {
    fn allocate(&mut self) -> R<isize> {
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or_else(|| host("video handle overflow"))?;
        Ok(self.serial)
    }
}
fn handle(vm: &mut Runtime, v: &Value) -> R<isize> {
    vm.get_field(v.as_object()?, "m_Ptr")?.as_native_int()
}
fn callback(vm: &mut Runtime, v: &Value) -> R<Option<RootedObject>> {
    if matches!(v, Value::Null) {
        Ok(None)
    } else {
        Ok(Some(vm.root(v.as_object()?)?))
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    movie::install(vm,e);
    // 2020.3 Linux retains all 39 calls of 2019.4. 2021.3/22.3 add
    // GetAudioLanguageCode. The 2023.2/6000 generated wrappers still
    // receive the same managed operands and both owners have m_Ptr.
    let linux_pull = e.build_target == Some(24) && e.since(2020, 1);
    let pull = super::super::is_2019(&e.unity_version) || linux_pull;
    if pull {
        // The Windows retail player queries and activates a decoder at
        // c67a80. Query the actual decoder used in this runtime instead
        // of guessing from the host OS or from a filename.
        on(vm, e, V, &["PlatformSupportsH265"], 0, true, |_, _, _| {
            Ok(boolean(crysirror_video::isobmff::hevc_decoder_available()))
        });
    }
    if linux_pull && e.since(6000, 3) {
        on(vm, e, V, &["PlatformSupportsH264"], 0, true, |_, _, _| {
            Ok(boolean(crysirror_video::isobmff::avc_decoder_available()))
        });
    }
    let state = Arc::new(Mutex::new(Managers::default()));
    let s = state.clone();
    on(vm, e, M, &["Internal_Create"], 0, true, move |_, _, _| {
        let mut m = crate::native::lock(&s, M)?;
        let id = m.allocate()?;
        m.owners.insert(id);
        Ok(Some(Value::NativeInt(id)))
    });
    let s = state.clone();
    on(vm, e, M, &["Internal_Destroy"], 1, true, move |e, _, a| {
        let mut m = crate::native::lock(&s, M)?;
        let owner = a[0].as_native_int()?;
        m.owners.remove(&owner);
        let ids: Vec<_> = m.items.iter().filter(|(_, item)| item.owner == owner).map(|(&id, _)| id).collect();
        for id in ids {
            if let Some(mut item) = m.items.remove(&id) {
                item.release_output(e)?;
            }
        }
        Ok(None)
    });
    // 2019.3 adds an explicit split-alpha flag to the registration that
    // creates a native decoder. The shared decoder doesn't implement Unity's
    // packed color / alpha layout; never accept true and present it as RGBA.
    let create_arity = if linux_pull || e.unity_version.starts_with("2019.3.") || e.unity_version.starts_with("2019.4.") { 5 } else { 4 };
    let s = state.clone();
    on(
        vm,
        e,
        M,
        &["CreateVideoPlayback"],
        create_arity,
        false,
        move |e, vm, a| {
            if create_arity == 5 && bool_arg(&a[5])? {
                return Err(host("split-alpha VideoPlayback is not supported"));
            }
            let owner = handle(vm, &a[0])?;
            let (id, permit) = {
                let mut m = crate::native::lock(&s, M)?;
                if !m.owners.contains(&owner) {
                    return Err(host("disposed VideoPlaybackMgr"));
                }
                if m.items.len() >= 32 || Arc::strong_count(&m.opening) > 32 {
                    return Err(host("video stream limit"));
                }
                (m.allocate()?, m.opening.clone())
            };
            let path = text(vm, &a[1])?;
            let storage = e.storage.clone();
            let error = callback(vm, &a[2])?;
            let ready = callback(vm, &a[3])?;
            let end = callback(vm, &a[4])?;
            let obj = vm.new_object(&e.managed_type(vm, V)?)?;
            vm.set_field(obj, "m_Ptr", Value::NativeInt(id))?;
            let pending = std::thread::Builder::new()
                .name("unity-video-open".into())
                .spawn(move || {
                    let _permit = permit;
                    let data = url_bytes(&*storage, &path).map_err(|err| (2, err.to_string()))?;
                    Track::open(data).map_err(|err| (5, err.to_string()))
                })
                .map_err(|err| host(err.to_string()))?;
            let item = Item {
                owner,
                pending: Some(pending),
                track: None,
                status: 0,
                error,
                ready,
                end,
                play: false,
                looping: false,
                skip: true,
                speed: 1.,
                finished: false,
                event: false,
                last: e.clock()?.unscaled_time,
                seeked: None,
                linear: false,
                provider: None,
                target: None,
            };
            crate::native::lock(&s, M)?.items.insert(id, item);
            Ok(Some(Value::Object(obj)))
        },
    );
    let s = state.clone();
    on(
        vm,
        e,
        M,
        &["ReleaseVideoPlayback"],
        1,
        false,
        move |e, vm, a| {
            let owner = handle(vm, &a[0])?;
            let id = handle(vm, &a[1])?;
            let mut m = crate::native::lock(&s, M)?;
            if m.items.get(&id).is_none_or(|v| v.owner != owner) {
                return Err(host("video playback owner mismatch"));
            }
            if let Some(mut item) = m.items.remove(&id) {
                item.release_output(e)?;
            }
            vm.set_field(a[1].as_object()?, "m_Ptr", Value::NativeInt(0))?;
            Ok(None)
        },
    );
    let s = state.clone();
    on(vm, e, M, &["Update"], 0, false, move |e, vm, a| {
        let owner = handle(vm, &a[0])?;
        let now = e.clock()?.unscaled_time;
        let ids: Vec<_> = {
            let m = crate::native::lock(&s, M)?;
            if !m.owners.contains(&owner) {
                return Err(host("disposed VideoPlaybackMgr"));
            }
            m.items
                .iter()
                .filter(|(_, v)| v.owner == owner)
                .map(|(&id, _)| id)
                .collect()
        };
        for id in ids {
            let (event, due) = {
                let mut m = crate::native::lock(&s, M)?;
                let Some(item) = m.items.get_mut(&id) else { continue };
                let event = item.update(now);
                item.prepare_output(e)?;
                let due = item.due_audio().map_err(|err| host(err.to_string()))?;
                (event, due)
            };
            if let Some((provider, frames)) = due {
                crate::native::bind::audio::provider::video_frames(e, vm, provider, &frames)?;
            }
            // A provider callback can dispose the player or the whole manager.
            if let Some((cb, msg)) = event {
                // Drop the manager guard before invoking the guest. A callback
                // may synchronously pause, seek or release the same player.
                if !crate::native::lock(&s, M)?.items.contains_key(&id) {
                    continue;
                }
                let arg = if let Some(msg) = msg {
                    e.string(vm, &msg)?
                } else {
                    None
                };
                vm.call_delegate(cb.object(), arg.as_slice())?;
            }
        }
        Ok(None)
    });
    if pull {
        let s = state.clone();
        on(vm, e, M, &["get_videoPlaybackCount"], 0, false, move |_, vm, a| {
            let owner = handle(vm, &a[0])?;
            let m = crate::native::lock(&s, M)?;
            if !m.owners.contains(&owner) {
                return Err(host("disposed VideoPlaybackMgr"));
            }
            Ok(Some(Value::I64(m.items.values().filter(|item| item.owner == owner).count() as i64)))
        });
        for (name, arity) in [
            ("SetSkipOnDrop", 1),
            ("GetTexture", 2),
            ("GetFrameCount", 0),
            ("SetAdjustToLinearSpace", 1),
            ("SeekToFrame", 2),
            ("SeekToTime", 2),
            ("GetAudioTrackCount", 0),
            ("GetAudioChannelCount", 1),
            ("GetAudioSampleRate", 1),
            ("SetAudioTarget", 4),
            ("GetAudioSampleProviderId", 1),
            ("GetAudioLanguageCode", 1),
            ("GetSkipOnDrop", 0),
        ] {
            if (name == "GetAudioLanguageCode" && !(linux_pull && e.since(2021, 1)))
                || (name == "GetSkipOnDrop" && !(linux_pull && e.since(6000, 3)))
            {
                continue;
            }
            if name == "SetAdjustToLinearSpace" && e.unity_version.starts_with("2019.1.") {
                continue;
            }
            let s = state.clone();
            on(vm, e, V, &[name], arity, false, move |e, vm, a| {
                let id = handle(vm, &a[0])?;
                let mut m = crate::native::lock(&s, M)?;
                let item = m.items.get_mut(&id).ok_or_else(|| host("released VideoPlayback"))?;
                dispatch(e, vm, item, name, a)
            });
        }
    }
    for name in [
        "StartPlayback",
        "PausePlayback",
        "StopPlayback",
        "GetStatus",
        "IsReady",
        "IsPlaying",
        "Step",
        "CanStep",
        "GetWidth",
        "GetHeight",
        "GetFrameRate",
        "GetDuration",
        "GetNumFrames",
        "GetPixelAspectRatioNumerator",
        "GetPixelAspectRatioDenominator",
        "GetPixelFormat",
        "CanNotSkipOnDrop",
        "GetImage",
        "SetPlaybackSpeed",
        "GetPlaybackSpeed",
        "GetLoop",
        "SetLoop",
    ] {
        let s = state.clone();
        let arity = match name {
            "GetImage" => 3,
            "SetPlaybackSpeed" | "SetLoop" => 1,
            _ => 0,
        };
        on(vm, e, V, &[name], arity, false, move |e, vm, a| {
            let id = handle(vm, &a[0])?;
            let mut m = crate::native::lock(&s, M)?;
            let item = m
                .items
                .get_mut(&id)
                .ok_or_else(|| host("released VideoPlayback"))?;
            dispatch(e, vm, item, name, a)
        });
    }
}

fn dispatch(
    e: &Engine,
    vm: &mut Runtime,
    i: &mut Item,
    name: &str,
    a: &[Value],
) -> R<Option<Value>> {
    let t = i.track.as_ref();
    let ready = t.is_some() && i.status == 0;
    Ok(match name {
        "GetStatus" => Some(Value::I32(i.status)),
        "IsReady" | "CanStep" => boolean(ready),
        "IsPlaying" => boolean(ready && i.play),
        "StartPlayback" => {
            if i.status != 0 {
                return Err(host("failed video stream"));
            }
            if i.finished {
                i.seek(0., true).map_err(|err| host(err.to_string()))?;
                i.flush_output(e)?;
            }
            if !i.play {
                i.last = e.clock()?.unscaled_time;
            }
            i.play = true;
            i.finished = false;
            None
        }
        "PausePlayback" => {
            i.play = false;
            None
        }
        "StopPlayback" => {
            if i.track.is_some() {
                i.seek(0., true).map_err(|err| host(err.to_string()))?;
                i.flush_output(e)?;
            }
            i.seeked = None;
            i.finished = false;
            i.play = false;
            i.event = false;
            None
        }
        "Step" => {
            i.advance(0., true).map_err(|e| host(e.to_string()))?;
            None
        }
        "GetWidth" => Some(Value::I32(t.map_or(0, |t| t.frame.width as i32))),
        "GetHeight" => Some(Value::I32(t.map_or(0, |t| t.frame.height as i32))),
        "GetFrameRate" => Some(Value::F32(
            t.and_then(|t| t.stream.info().fps).unwrap_or_default() as f32,
        )),
        "GetDuration" => Some(Value::F32(
            t.and_then(|t| t.duration).unwrap_or_default() as f32 / 1000.,
        )),
        "GetNumFrames" => Some(Value::I64(
            t.and_then(|t| t.count).unwrap_or_default() as i64
        )),
        // The shared software decoder delivers packed RGBA, with no
        // separate pixel aspect metadata or hardware drop policy.
        "GetPixelAspectRatioNumerator" | "GetPixelAspectRatioDenominator" => {
            Some(Value::I32(i32::from(ready)))
        }
        "GetPixelFormat" => Some(Value::I32(1)), // VideoPixelFormat.RGBA
        "CanNotSkipOnDrop" => boolean(false),
        "GetPlaybackSpeed" => Some(Value::F32(i.speed)),
        "SetPlaybackSpeed" => {
            let v = f32_arg(&a[1])?;
            if !v.is_finite() || v < 0. {
                return Err(host("invalid forward playback speed"));
            }
            if let Some((id, _)) = i.provider {
                crate::native::bind::audio::provider::set_speed(e, id, v)?;
            }
            i.speed = v;
            None
        }
        "GetLoop" => boolean(i.looping),
        "SetLoop" => {
            i.looping = bool_arg(&a[1])?;
            None
        }
        "GetSkipOnDrop" => boolean(i.skip),
        "SetSkipOnDrop" => {
            i.skip = bool_arg(&a[1])?;
            None
        }
        "GetFrameCount" => Some(Value::I64(t.and_then(|t| t.count).unwrap_or_default() as i64)),
        "SetAdjustToLinearSpace" => {
            i.linear = bool_arg(&a[1])?;
            None
        }
        // Only the first audio track is decoded; others report no format.
        "GetAudioTrackCount" => Some(Value::I32(i32::from(t.is_some_and(|t| t.audio.is_some())))),
        "GetAudioChannelCount" | "GetAudioSampleRate" => {
            let audio = t.and_then(|t| t.audio.as_ref()).filter(|_| a[1].as_i32() == Ok(0));
            Some(Value::I32(audio.map_or(0, |s| if name == "GetAudioSampleRate" { s.sample_rate() as i32 } else { i32::from(s.channel_count().unwrap_or(2)) })))
        }
        "GetAudioSampleProviderId" => Some(Value::I32(i.provider.filter(|_| a[1].as_i32() == Ok(0)).map_or(0, |(p, _)| p))),
        "GetAudioLanguageCode" => {
            let track = a[1].as_i32()?;
            let language = t.and_then(|t| t.audio.as_ref()).filter(|_| track == 0)
                .and_then(|audio| audio.language());
            return e.string(vm, language.unwrap_or_default());
        }
        "SetAudioTarget" => {
            i.set_target(e, a)?;
            None
        }
        "SeekToFrame" | "SeekToTime" => {
            let target = match name {
                "SeekToFrame" => a[1].as_i64()? as f64,
                _ => 1000. * match a[1] { Value::F64(v) => v, ref v => f64::from(f32_arg(v)?) },
            };
            i.seek(target, name == "SeekToFrame").map_err(|err| host(err.to_string()))?;
            i.flush_output(e)?;
            i.last = e.clock()?.unscaled_time;
            i.event = false;
            i.seeked = callback(vm, &a[2])?;
            None
        }
        "GetImage" | "GetTexture" => {
            let dst_frame = if name == "GetImage" {
                i.skip = bool_arg(&a[2])?;
                &a[3]
            } else {
                // In 2019 the persistent policy is configured separately;
                // the second explicit parameter is the output frame index.
                &a[2]
            };
            let Some(t) = &mut i.track else {
                return Ok(boolean(false));
            };
            if !i.finished {
                t.catch_up(i.skip).map_err(|err| host(err.to_string()))?;
            }
            if !t.dirty {
                return Ok(boolean(false));
            }
            let id = e.world()?.id(&a[1])?;
            let ty = e.world()?.obj(id)?.ty.clone();
            if !e.derives(vm, &ty, "UnityEngine.Texture")? {
                return Err(host("expected a Texture"));
            }
            put(vm, dst_frame, Value::I64(t.index as i64))?;
            let mut g = e.gfx()?;
            g.texture_updated(id);
            let revision = g.revision();
            g.textures.insert(
                id,
                Pixels {
                    width: t.frame.width,
                    height: t.frame.height,
                    rgba: if i.linear {
                        // Keep the decoder frame intact for seeks and repeated reads.
                        let mut pixels: Arc<[u8]> = Arc::from(t.frame.rgba.as_slice());
                        for pixel in Arc::make_mut(&mut pixels).chunks_exact_mut(4) {
                            for c in &mut pixel[..3] {
                                *c = (crate::particles::srgb_to_linear(*c as f32 / 255.) * 255.).round() as u8;
                            }
                        }
                        pixels
                    } else {
                        Arc::from(t.frame.rgba.as_slice())
                    },
                    revision,
                },
            );
            t.dirty = false;
            boolean(true)
        }
        _ => return Err(host(format!("unknown VideoPlayback operation {name}"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{
        fs,
        path::PathBuf,
        time::{Duration, Instant},
    };
    pub(super) struct Media(pub(super) Vec<u8>);
    impl crysirror_core::service::ClientStorage for Media {
        fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            if path.mount() == Mount::Asset && path.relative() == "frames.webm" {
                return Ok(self.0.clone());
            }
            Err(crysirror_core::Error::NotFound)
        }
        fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
        fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
        fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
            Ok(vec![])
        }
    }

    #[test]
    #[ignore = "2018.2 modules and a synthetic five-frame VP8 stream"]
    fn pull_video() -> anyhow::Result<()> {
        let dir = PathBuf::from(std::env::var_os("UNITY_MODULES_2018").unwrap());
        let mut vm = Runtime::with_game_config(Default::default());
        vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
        let video = vm.load_assembly(&fs::read(dir.join("UnityEngine.VideoModule.dll"))?)?;
        let mut e = session::empty_engine("2018.2.21f1", [640, 480]);
        let data = fs::read(std::env::var_os("UNITY_VP8_PROBE").unwrap())?;
        let mut reference = crysirror_video::open(data.clone())?;
        let expected: Vec<_> = (0..5)
            .map(|_| reference.next_frame().unwrap().unwrap().rgba)
            .collect();
        assert_ne!(expected[0], expected[1]);
        Arc::get_mut(&mut e).unwrap().storage = Arc::new(Media(data));
        bind::install(&mut vm, &e);
        let mgr = vm.new_object(&e.managed_type(&vm, M)?)?;
        let _root = vm.root(mgr)?;
        let manager = Value::Object(mgr);
        let call = |vm: &mut Runtime,
                    ty: &str,
                    obj: &Value,
                    key: &str,
                    args: &[Value]|
         -> anyhow::Result<Value> {
            let h = vm.find_method(video, ty, key, args.len())?;
            let mut all = vec![obj.clone()];
            all.extend_from_slice(args);
            Ok(vm.invoke(h, &all)?.unwrap_or(Value::Null))
        };
        let command =
            |vm: &mut Runtime, key: &str, args: &[Value]| call(vm, M, &manager, key, args);
        command(&mut vm, ".ctor", &[])?;
        let open = |vm: &mut Runtime, path: &str| -> anyhow::Result<Value> {
            let name = e.string(vm, path)?.unwrap();
            let player = command(
                vm,
                "CreateVideoPlayback",
                &[name, Value::Null, Value::Null, Value::Null],
            )?;
            let start = Instant::now();
            loop {
                command(vm, "Update", &[])?;
                if call(vm, V, &player, "IsReady", &[])?.as_i32()? != 0
                    || call(vm, V, &player, "GetStatus", &[])?.as_i32()? != 0
                {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(4));
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(player)
        };
        let bad = open(&mut vm, "C:/game/missing.webm")?;
        assert_eq!(call(&mut vm, V, &bad, "GetStatus", &[])?.as_i32()?, 2);
        command(&mut vm, "ReleaseVideoPlayback", &[bad])?;
        let player = open(&mut vm, "C:/game/frames.webm")?;
        let _root = vm.root(player.as_object()?)?;
        let run = |vm: &mut Runtime, key: &str, args: &[Value]| call(vm, V, &player, key, args);
        for (key, n) in [
            ("IsReady", 1),
            ("GetWidth", 64),
            ("GetHeight", 48),
            ("IsPlaying", 0),
            ("GetStatus", 0),
            ("CanStep", 1),
        ] {
            assert_eq!(run(&mut vm, key, &[])?.as_i32()?, n, "{key}");
        }
        assert_eq!(run(&mut vm, "GetNumFrames", &[])?, Value::I64(5));
        assert_eq!(run(&mut vm, "GetDuration", &[])?, Value::F32(1.));
        assert_eq!(run(&mut vm, "GetFrameRate", &[])?, Value::F32(5.));
        let tex = vm.new_object(&e.managed_type(&vm, "UnityEngine.Texture2D")?)?;
        let id = bind::material::new_asset(&e, &mut vm, tex, 28, "frame", Default::default())?;
        let ty = vm.runtime_type(&Value::I64(0))?;
        let array = vm.new_array(ty, vec![Value::I64(-1)])?;
        let _a = vm.root(array)?;
        let get = |vm: &mut Runtime, idx: Option<usize>, skip: i32| -> anyhow::Result<()> {
            let out = Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 });
            let ok = run(
                vm,
                "GetImage",
                &[Value::Object(tex), Value::I32(skip), out.clone()],
            )?;
            assert_eq!(ok.as_i32()?, i32::from(idx.is_some()));
            if let Some(index) = idx {
                assert_eq!(
                    crate::native::math::deref(vm, &out)?,
                    Value::I64(index as i64)
                );
                assert_eq!(*e.gfx()?.textures[&id].rgba, expected[index]);
            }
            Ok(())
        };
        get(&mut vm, Some(0), 0)?;
        get(&mut vm, None, 0)?;
        run(&mut vm, "Step", &[])?;
        get(&mut vm, Some(1), 0)?;
        run(&mut vm, "StopPlayback", &[])?;
        get(&mut vm, Some(0), 0)?;
        run(&mut vm, "SetPlaybackSpeed", &[Value::F32(2.)])?;
        assert_eq!(run(&mut vm, "GetPlaybackSpeed", &[])?, Value::F32(2.));
        run(&mut vm, "StartPlayback", &[])?;
        e.clock.lock().unwrap().unscaled_time = 0.32;
        command(&mut vm, "Update", &[])?;
        get(&mut vm, Some(1), 0)?;
        get(&mut vm, Some(3), 1)?;
        run(&mut vm, "PausePlayback", &[])?;
        e.clock.lock().unwrap().unscaled_time = 1.;
        command(&mut vm, "Update", &[])?;
        get(&mut vm, None, 1)?;
        run(&mut vm, "SetLoop", &[Value::I32(1)])?;
        assert_eq!(run(&mut vm, "GetLoop", &[])?, Value::I32(1));
        run(&mut vm, "StartPlayback", &[])?;
        e.clock.lock().unwrap().unscaled_time = 1.2;
        command(&mut vm, "Update", &[])?;
        get(&mut vm, Some(0), 1)?;
        command(
            &mut vm,
            "ReleaseVideoPlayback",
            std::slice::from_ref(&player),
        )?;
        assert_eq!(handle(&mut vm, &player)?, 0);
        command(&mut vm, "Dispose", &[])?;
        assert_eq!(handle(&mut vm, &manager)?, 0);
        Ok(())
    }
}

#[test]
#[ignore = "installed KKS 2019.4.9f1 assemblies and a synthetic five-frame VP8 stream"]
fn installed_kks_2019_pull_video_keeps_texture_frame_and_owner() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    pull_probe(&dir, &std::env::var("UNITY_TEST_VERSION").unwrap_or_else(|_| "2019.4.9f1".into()), false)
}

// Synthetic media only. Set UNITY_FRAMEWORK_DIR / UNITY_FRAMEWORK_VERSION
// to an original Linux Mono Managed directory and its exact player version.
// export UNITY_VP8_PROBE="$PWD/target/frames.webm"
// ffmpeg -v error -nostdin -f lavfi -i 'testsrc2=size=64x64:duration=1:rate=5' \
//   -f lavfi -i 'aevalsrc=0.25*sgn(sin(2*PI*331*t))|0:s=48000:d=1' \
//   -metadata:s:a:0 language=jpn -c:v libvpx -threads 1 -c:a vorbis \
//   -strict experimental -f webm -n "$UNITY_VP8_PROBE"
#[test]
#[ignore = "original Linux Mono Core/Audio/Video modules and a synthetic 5fps VP8/stereo Vorbis webm (jpn)"]
fn original_linux_pull_video_textures_audio_and_lifetime() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    pull_probe(&dir, &std::env::var("UNITY_FRAMEWORK_VERSION")?, true)
}

#[cfg(test)]
fn pull_probe(dir: &std::path::Path, version: &str, linux: bool) -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::time::{Duration, Instant};
    let mut vm = Runtime::with_game_config(Default::default());
    if !linux {
        vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    }
    vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    if linux {
        for module in ["ManagedKernelModule", "ScriptingModule", "AudioModule"] {
            let file = dir.join(format!("UnityEngine.{module}.dll"));
            if file.exists() {vm.load_assembly(&std::fs::read(file)?)?;}
        }
    }
    let video = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.VideoModule.dll"))?)?;
    let mut e = if linux {
        crate::native::session::empty_engine_for_target(version, [640,480], Some(24))
    } else {
        crate::native::session::empty_engine(version, [640, 480])
    };
    let bytes = std::fs::read(std::env::var_os("UNITY_VP8_PROBE").unwrap())?;
    if linux {
        // Report the actual demux/codec failure for the known stereo fixture.
        // Video-only media are valid for the production pull player.
        let audio = crysirror_audio::decoder::open_reader(
            Box::new(Cursor::new(bytes.clone())),
            Some("webm"),
        )?;
        assert_eq!(audio.channel_count(), Some(2));
        assert_eq!(audio.sample_rate(), 48000);
    }
    let mut decoder = crysirror_video::open(bytes.clone())?;
    let golden = (0..5).map(|_| decoder.next_frame().unwrap().unwrap().rgba).collect::<Vec<_>>();
    assert_ne!(golden[0], golden[1]);
    Arc::get_mut(&mut e).unwrap().storage = Arc::new(tests::Media(bytes));
    crate::native::bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, M)?;
    let owner = vm.new_object(&ty)?;
    let other = vm.new_object(&ty)?;
    let _r1 = vm.root(owner)?;
    let _r2 = vm.root(other)?;
    let call = |vm: &mut Runtime, ty: &str, this: &Value, method: &str, args: &[Value]| -> anyhow::Result<Value> {
        let h = vm.find_method(video, ty, method, args.len())?;
        let mut values = vec![this.clone()];
        values.extend_from_slice(args);
        Ok(vm.invoke(h, &values)?.unwrap_or(Value::Null))
    };
    let mgr = |vm: &mut Runtime, method: &str, args: &[Value]| call(vm, M, &Value::Object(owner), method, args);
    mgr(&mut vm, ".ctor", &[])?;
    call(&mut vm, M, &Value::Object(other), ".ctor", &[])?;
    assert_eq!(mgr(&mut vm, "get_videoPlaybackCount", &[])?, Value::I64(0));
    let url = e.string(&mut vm, "C:/game/frames.webm")?.unwrap();
    let _url = vm.root(url.as_object()?)?;
    let mut args = [url, Value::Null, Value::Null, Value::Null, Value::I32(1)];
    let player = if e.unity_version.starts_with("2019.1.") || e.unity_version.starts_with("2019.2.") {
        mgr(&mut vm, "CreateVideoPlayback", &args[..4])?
    } else {
        let err = mgr(&mut vm, "CreateVideoPlayback", &args).unwrap_err().to_string();
        assert!(err.contains("split-alpha VideoPlayback"), "{err}");
        assert_eq!(mgr(&mut vm, "get_videoPlaybackCount", &[])?, Value::I64(0));
        args[4] = Value::I32(0);
        mgr(&mut vm, "CreateVideoPlayback", &args)?
    };
    let _player = vm.root(player.as_object()?)?;
    if linux {
        assert!(call(&mut vm, M, &Value::Object(other), "ReleaseVideoPlayback", std::slice::from_ref(&player)).is_err());
        let h265 = vm.invoke_static(video, V, "PlatformSupportsH265", &[])?.unwrap();
        assert_eq!(bool_arg(&h265)?, crysirror_video::isobmff::hevc_decoder_available());
        if e.since(6000, 3) {
            let h264 = vm.invoke_static(video, V, "PlatformSupportsH264", &[])?.unwrap();
            assert_eq!(bool_arg(&h264)?, crysirror_video::isobmff::avc_decoder_available());
        }
    }
    assert_eq!(mgr(&mut vm, "get_videoPlaybackCount", &[])?, Value::I64(1));
    assert_eq!(call(&mut vm, M, &Value::Object(other), "get_videoPlaybackCount", &[])?, Value::I64(0));
    let run = |vm: &mut Runtime, method: &str, args: &[Value]| call(vm, V, &player, method, args);
    if linux {
        // Configure speed and the software target while open is still pending.
        run(&mut vm, "SetPlaybackSpeed", &[Value::F32(1.5)])?;
        run(&mut vm, "SetAudioTarget", &[Value::I32(0), Value::I32(1), Value::I32(1), Value::Null])?;
    }
    let started = Instant::now();
    loop {
        mgr(&mut vm, "Update", &[])?;
        let status = run(&mut vm, "GetStatus", &[])?.as_i32()?;
        assert_eq!(status, 0);
        if run(&mut vm, "IsReady", &[])?.as_i32()? != 0 { break; }
        assert!(started.elapsed() < Duration::from_secs(4));
        std::thread::sleep(Duration::from_millis(1));
    }
    let tex_ty = e.managed_type(&vm, "UnityEngine.Texture2D")?;
    let texture = vm.new_object(&tex_ty)?;
    let id = crate::native::bind::material::new_asset(&e, &mut vm, texture, 28, "frame", Default::default())?;
    let i64_ty = vm.runtime_type(&Value::I64(0))?;
    let array = vm.new_array(i64_ty, vec![Value::I64(-1)])?;
    let _out = vm.root(array)?;
    let get = |vm: &mut Runtime, index: Option<usize>| -> anyhow::Result<()> {
        let out = Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 });
        let actual = run(vm, "GetTexture", &[Value::Object(texture), out.clone()])?.as_i32()?;
        assert_eq!(actual, i32::from(index.is_some()));
        if let Some(index) = index {
            assert_eq!(crate::native::math::deref(vm, &out)?, Value::I64(index as i64));
            assert_eq!(*e.gfx()?.textures[&id].rgba, golden[index]);
        }
        Ok(())
    };
    if linux {
        use crate::native::bind::audio::provider;
        assert_eq!(run(&mut vm, "GetAudioTrackCount", &[])?, Value::I32(1));
        assert_eq!(
            run(&mut vm, "GetAudioChannelCount", &[Value::I32(0)])?,
            Value::I32(2)
        );
        assert_eq!(
            run(&mut vm, "GetAudioSampleRate", &[Value::I32(0)])?,
            Value::I32(48000)
        );
        if e.since(2021, 1) {
            let code = run(&mut vm, "GetAudioLanguageCode", &[Value::I32(0)])?;
            assert_eq!(text(&vm, &code)?, "jpn");
        }
        let p = run(&mut vm, "GetAudioSampleProviderId", &[Value::I32(0)])?.as_i32()?;
        assert_eq!(provider::format(&e, p)?, Some((2, 48000)));
        assert!(!e.audio()?.provider_sources.contains_key(&p));
        let ext = "UnityEngine.Experimental.Audio.AudioSampleProviderExtensionsInternal";
        let audio = e.managed_type(&vm, ext)?.assembly;
        let speed = |vm: &mut Runtime| {
            vm.invoke_static(
                audio,
                ext,
                "InternalGetAudioSampleProviderSpeed",
                &[Value::I32(p)],
            )
        };
        assert_eq!(speed(&mut vm)?, Some(Value::F32(1.5)));
        run(&mut vm, "SetPlaybackSpeed", &[Value::F32(1.)])?;
        assert_eq!(speed(&mut vm)?, Some(Value::F32(1.)));
        assert_eq!(provider::take_samples(&e, p, 64)?, Some(vec![]));
        run(&mut vm, "StartPlayback", &[])?;
        e.clock.lock().unwrap().unscaled_time = 0.05;
        mgr(&mut vm, "Update", &[])?;
        let frames = provider::take_samples(&e, p, 4096)?.unwrap();
        assert_eq!(frames.len(), 4096);
        assert!(frames.iter().step_by(2).any(|v| v.abs() > 0.05));
        assert!(frames.iter().skip(1).step_by(2).all(|v| v.abs() < 0.02));
        // Jump past the initial audio block. A WebM duration is measured
        // in container ticks and must not truncate this 9600-sample seek.
        run(&mut vm, "SeekToFrame", &[Value::I64(1), Value::Null])?;
        assert_eq!(provider::take_samples(&e, p, 64)?, Some(vec![]));
        e.clock.lock().unwrap().unscaled_time += 0.05;
        mgr(&mut vm, "Update", &[])?;
        let sought = provider::take_samples(&e, p, 1024)?.unwrap();
        assert_eq!(sought.len(), 1024);
        assert!(sought.iter().step_by(2).any(|v| v.abs() > 0.05));
        assert!(sought.iter().skip(1).step_by(2).all(|v| v.abs() < 0.02));
        // A real CLR delegate targets the same player's PausePlayback.
        // Completion must run from Update, once only, without a manager lock.
        use crysirror_dotnet::clr::value::{DelegateTarget, ObjectData};
        let ty = vm.find_type(video, "UnityEngineInternal.Video.VideoPlayback+Callback")?;
        let method = vm.find_method(video, V, "PausePlayback", 0)?;
        let callback = vm.heap.allocate(ObjectData::Delegate {
            ty,
            invocations: vec![DelegateTarget {
                method,
                target: player.clone(),
            }],
        })?;
        run(
            &mut vm,
            "SeekToFrame",
            &[Value::I64(0), Value::Object(callback)],
        )?;
        assert_eq!(provider::take_samples(&e, p, 64)?, Some(vec![]));
        assert_eq!(run(&mut vm, "IsPlaying", &[])?, Value::I32(1));
        mgr(&mut vm, "Update", &[])?;
        assert_eq!(run(&mut vm, "IsPlaying", &[])?, Value::I32(0));
        run(&mut vm, "StartPlayback", &[])?;
        mgr(&mut vm, "Update", &[])?;
        assert_eq!(run(&mut vm, "IsPlaying", &[])?, Value::I32(1));
        run(
            &mut vm,
            "SetAudioTarget",
            &[Value::I32(0), Value::I32(0), Value::I32(1), Value::Null],
        )?;
        assert!(provider::format(&e, p)?.is_none());
        run(&mut vm, "StopPlayback", &[])?;
    }
    run(&mut vm, "SetSkipOnDrop", &[Value::I32(0)])?;
    if linux && e.since(6000,3) {
        assert_eq!(run(&mut vm,"GetSkipOnDrop",&[])?,Value::I32(0));
    }
    get(&mut vm, Some(0))?;
    get(&mut vm, None)?;
    run(&mut vm, "StartPlayback", &[])?;
    e.clock.lock().unwrap().unscaled_time += 0.65;
    mgr(&mut vm, "Update", &[])?;
    get(&mut vm, Some(1))?;
    get(&mut vm, Some(2))?;
    run(&mut vm, "SetSkipOnDrop", &[Value::I32(1)])?;
    get(&mut vm, Some(3))?;
    get(&mut vm, None)?;
    // 2019 additions: frame count, then frame and time seeks reposition the
    // pull cursor without replaying the delivered frame.
    assert_eq!(run(&mut vm, "GetFrameCount", &[])?, Value::I64(5));
    run(&mut vm, "SeekToFrame", &[Value::I64(1), Value::Null])?;
    get(&mut vm, Some(1))?;
    get(&mut vm, None)?;
    run(&mut vm, "SeekToTime", &[Value::F64(0.65), Value::Null])?;
    get(&mut vm, Some(3))?;
    if !e.unity_version.starts_with("2019.1.") {
        run(&mut vm, "SetAdjustToLinearSpace", &[Value::I32(1)])?;
        run(&mut vm, "SeekToFrame", &[Value::I64(1), Value::Null])?;
        let dst = Value::ByRef(ManagedByRef::ArrayElement { array, index: 0 });
        assert_eq!(run(&mut vm, "GetTexture", &[Value::Object(texture), dst])?, Value::I32(1));
        let pixels = e.gfx()?.textures[&id].rgba.clone();
        assert_ne!(*pixels, golden[1]);
        for (raw, linear) in golden[1].chunks_exact(4).zip(pixels.chunks_exact(4)) {
            assert_eq!(raw[3], linear[3]);
            assert!(linear[..3].iter().zip(raw).all(|(x, y)| x <= y));
        }
        run(&mut vm, "SetAdjustToLinearSpace", &[Value::I32(0)])?;
        run(&mut vm, "SeekToFrame", &[Value::I64(0), Value::Null])?;
        get(&mut vm, Some(0))?;
    }
    if linux {
        // Run a second stream under a distinct owner. Its no-argument
        // callbacks pause the first stream. Neither completion may be
        // delivered from the open thread or a different manager's Update.
        use crysirror_dotnet::clr::value::{DelegateTarget, ObjectData};
        let ty = vm.find_type(video, "UnityEngineInternal.Video.VideoPlaybackMgr+Callback")?;
        let method = vm.find_method(video, V, "PausePlayback", 0)?;
        let pause = vm.heap.allocate(ObjectData::Delegate {
            ty,
            invocations: vec![DelegateTarget {
                method,
                target: player.clone(),
            }],
        })?;
        let sibling = |vm: &mut Runtime, key: &str, a: &[Value]| {
            call(vm, M, &Value::Object(other), key, a)
        };
        let mut params = args.clone();
        params[2] = Value::Object(pause);
        params[3] = Value::Object(pause);
        run(&mut vm, "StartPlayback", &[])?;
        let peer = sibling(&mut vm, "CreateVideoPlayback", &params)?;
        let _peer = vm.root(peer.as_object()?)?;
        mgr(&mut vm, "Update", &[])?;
        assert_eq!(run(&mut vm, "IsPlaying", &[])?, Value::I32(1));
        let started = Instant::now();
        while call(&mut vm, V, &peer, "IsReady", &[])?.as_i32()? == 0 {
            sibling(&mut vm, "Update", &[])?;
            assert!(started.elapsed() < Duration::from_secs(4));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(run(&mut vm, "IsPlaying", &[])?, Value::I32(0));
        run(&mut vm, "StartPlayback", &[])?;
        call(&mut vm, V, &peer, "StartPlayback", &[])?;
        sibling(&mut vm, "Update", &[])?;
        assert_eq!(run(&mut vm, "IsPlaying", &[])?, Value::I32(1));
        e.clock.lock().unwrap().unscaled_time += 1.2;
        sibling(&mut vm, "Update", &[])?;
        assert_eq!(run(&mut vm, "IsPlaying", &[])?, Value::I32(0));
        run(&mut vm, "StartPlayback", &[])?;
        sibling(&mut vm, "Update", &[])?;
        assert_eq!(run(&mut vm, "IsPlaying", &[])?, Value::I32(1));
        sibling(&mut vm, "ReleaseVideoPlayback", &[peer])?;
    }
    let source_provider = if linux {
        use crate::native::bind::core;
        let scene = e.world()?.new_scene("Audio", "Audio.unity", 0);
        e.world()?.active_scene = scene;
        let go = core::create_game_object(&e, &mut vm, None, "speaker", false)?;
        let ty = e.managed_type(&vm, "UnityEngine.AudioSource")?;
        let source = core::add_component(&e, &mut vm, go, &ty)?;
        let obj = e.world()?.wrapper(source)?;
        run(
            &mut vm,
            "SetAudioTarget",
            &[Value::I32(0), Value::I32(1), Value::I32(0), obj],
        )?;
        let p = run(&mut vm, "GetAudioSampleProviderId", &[Value::I32(0)])?.as_i32()?;
        assert_eq!(e.audio()?.provider_sources.get(&p), Some(&Some(source)));
        Some(p)
    } else {
        None
    };
    mgr(
        &mut vm,
        "ReleaseVideoPlayback",
        std::slice::from_ref(&player),
    )?;
    if let Some(p) = source_provider {
        assert!(crate::native::bind::audio::provider::format(&e, p)?.is_none());
        assert!(!e.audio()?.provider_sources.contains_key(&p));
        assert!(run(&mut vm, "IsReady", &[]).is_err());
    }
    assert_eq!(mgr(&mut vm, "get_videoPlaybackCount", &[])?, Value::I64(0));
    if linux {
        // Dispose with a live stream, without an explicit Release first.
        let live = mgr(&mut vm, "CreateVideoPlayback", &args)?;
        let _live = vm.root(live.as_object()?)?;
        let until = Instant::now();
        while call(&mut vm, V, &live, "IsReady", &[])?.as_i32()? == 0 {
            mgr(&mut vm, "Update", &[])?;
            assert!(until.elapsed() < Duration::from_secs(4));
            std::thread::sleep(Duration::from_millis(1));
        }
        call(
            &mut vm,
            V,
            &live,
            "SetAudioTarget",
            &[Value::I32(0), Value::I32(1), Value::I32(0), Value::Null],
        )?;
        let live_id = call(
            &mut vm,
            V,
            &live,
            "GetAudioSampleProviderId",
            &[Value::I32(0)],
        )?
        .as_i32()?;
        assert!(live_id > 0);
        assert_eq!(e.audio()?.provider_sources.get(&live_id), Some(&None));
        call(&mut vm, V, &live, "StartPlayback", &[])?;
        e.clock.lock().unwrap().unscaled_time += 0.05;
        mgr(&mut vm, "Update", &[])?;
        let pcm = crate::native::bind::audio::provider::take_samples(&e, live_id, 4096)?.unwrap();
        assert!(pcm.iter().step_by(2).any(|s| s.abs() > 0.05));
        mgr(&mut vm, "Dispose", &[])?;
        assert!(!e.audio()?.provider_sources.contains_key(&live_id));
        assert!(crate::native::bind::audio::provider::format(&e, live_id)?.is_none());
        assert!(call(&mut vm, V, &live, "StartPlayback", &[]).is_err());
    }
    mgr(&mut vm, "Dispose", &[])?;
    call(&mut vm, M, &Value::Object(other), "Dispose", &[])?;
    Ok(())
}

#[test]
#[ignore = "requires the installed 2019 KKS VideoModule"]
fn installed_kks_2019_hevc_capability_decodes_frames() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let video = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.VideoModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let supported = vm.invoke_static(video, V, "PlatformSupportsH265", &[])?.unwrap();
    assert!(bool_arg(&supported)?);

    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../crysirror-video/tests/fixtures");
    for (fixture, tolerance) in [("h265", 1), ("h265_10", 4)] {
        let mut decoder = crysirror_video::open(std::fs::read(root.join(format!("{fixture}.mp4")))?)?;
        let reference = std::fs::read(root.join(format!("{fixture}.oracle.rgb")))?;
        for (frame_index, pts) in [0, 200, 400, 600, 800].into_iter().enumerate() {
            let f = decoder.next_frame()?.expect("HEVC picture");
            assert_eq!((f.width, f.height, f.pts_ms), (64, 64, pts));
            for i in 0..64 {
                let pixel = (i * 1297 + 113) % 4096;
                for c in 0..3 {
                    let sample = reference[(frame_index * 64 + i) * 3 + c];
                    assert!(f.rgba[pixel * 4 + c].abs_diff(sample) <= tolerance);
                }
            }
        }
        assert!(decoder.next_frame()?.is_none());
    }
    Ok(())
}
