// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! Recording plug-ins of KiriKiri 2 (krkrz/krkr2 dec49af9,
//! plugins/win32/layerExAVI and videoEncoder).
//!
//! layerExAVI `openAVI`/`recordAVI`/`closeAVI` keep the native
//! uncompressed 32-bit DIB stream (`dwScale` 1, `dwRate` fps, bottom-up
//! BGRA frames at their frame positions) and write the finished file through
//! the savedata overlay with the shared `crysirror_video::avi_writer`; the
//! frames are held in memory until `closeAVI` under that writer's budget.
//! `openWAV` records one interval of raw PCM from a host-authorized input
//! (wamsoft/layerExAVI a56ffa67 Main.cpp, WIM_DATA writes dwBufferLength
//! bytes, without a RIFF header or requeue). `openCompressedAVI` uses
//! the engine dialog for codec selection and returns false on cancel.
//!
//! videoEncoder (217f6057 Main.cpp and krkr2 dec49af9 WMVEncoder.cpp)
//! uses WMV3 in ASF. Repeated blocks use zero-motion prediction until the
//! configured key-frame deadline. Both plug-ins share a bounded recording worker.
use crate::natives::{Rt, methods, object_arg, this_of, unsupported};
use crysirror_scene::ui::dialog::{DialogButton, DialogSpec};
use crysirror_tasks::{Task, TaskPermit, TaskPool};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use crysirror_video::avi_writer::AviWriter;
use crysirror_video::wmv_writer::WmvWriter;
use std::collections::BTreeMap;

struct AviChoice {
    id: u32,
    layer: ObjectHandle,
    name: String,
    mjpeg: AviWriter,
    wmv3: Option<AviWriter>,
    pcm: bool,
}

enum Recording {
    Avi(AviWriter, i64),
    Wmv(WmvWriter),
}

struct Pending {
    owner: ObjectHandle,
    name: String,
    task: Task<(Recording, anyhow::Result<()>)>,
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) capture_available: bool,
    wav: BTreeMap<usize, Capture>,
    wmv: BTreeMap<usize, (String, WmvWriter)>,
    pool: Option<TaskPool>,
    pending: Option<Pending>,
    choice: Option<AviChoice>,
    avi: BTreeMap<usize, (String, AviWriter, i64)>,
}
impl State {
    pub(crate) fn roots(&self, out: &mut Vec<ObjectHandle>) {
        if let Some(pending) = &self.pending {
            out.push(pending.owner);
        }
        if let Some(choice) = &self.choice {
            out.push(choice.layer);
        }
    }
    fn reserve(&mut self) -> Result<TaskPermit> {
        if self.pending.is_some() {
            return Err(err("recording worker busy"));
        }
        if self.pool.is_none() {
            self.pool = Some(TaskPool::new("krkr.videoEncoder", 1, 1).map_err(err)?);
        }
        self.pool.as_ref().unwrap().reserve().map_err(err)
    }
    /// Convert a compressor button to the native boolean result. Ordinary
    /// message boxes retain their original button numbers.
    pub(crate) fn dialog_result(&mut self, id: u32, button: i64, now: u64) -> i64 {
        if !self.choice.as_ref().is_some_and(|c| c.id == id) {
            return button;
        }
        let choice = self.choice.take().unwrap();
        let writer = match button {
            1 | 3 => Some(choice.mjpeg),
            2 | 4 => choice.wmv3,
            _ => None,
        };
        if let Some(mut writer) = writer {
            if matches!(button, 3 | 4) {
                if !choice.pcm { return 0; }
                let Some(c)=self.wav.get_mut(&choice.layer.0) else { return 0; };
                if c.running {
                    // Drain frames captured while the user was choosing a codec.
                    // Audio time zero begins at acceptance, never before.
                    if c.read(now).is_err() || !c.running { return 0; }
                    c.mux_start=Some(c.pcm.captured().len());
                } else {
                    let (rate,channels,bits,samples)=c.avi_pcm(c.pcm.captured());
                    if writer.attach_pcm(rate,channels,bits,samples).is_err(){return 0;}
                }
            }
            self.avi.insert(choice.layer.0, (choice.name, writer, -1));
            1
        } else {
            0
        }
    }
    // End the shared interval on whichever stream closes first. Keep the
    // original WAV buffer intact even when it outlives the AVI.
    fn finish_mix(&mut self,handle:usize,now:Option<u64>)->anyhow::Result<()>{
        let Some(c)=self.wav.get_mut(&handle) else{return Ok(())};
        let Some(begin)=c.mux_start else{return Ok(())};
        if let Some(ms)=now {c.read(ms)?;}
        let (_,writer,_)=self.avi.get_mut(&handle).ok_or_else(||anyhow::anyhow!("AVI mix writer unavailable"))?;
        let data=&c.pcm.captured()[begin..];
        if !data.is_empty(){
            let (rate,channels,bits,samples)=c.avi_pcm(data);
            writer.attach_pcm(rate,channels,bits,samples)?;
        }
        c.mux_start=None;
        Ok(())
    }
    /// The native destructor closes the file; write what was recorded.
    pub(crate) fn invalidate(
        &mut self,
        handle: usize,
        storage: Option<&crate::storage::Storage>,
        writes: &mut std::collections::VecDeque<Box<dyn crysirror_core::service::StorageWrite>>,
        log: &mut Vec<String>,
    ) {
        if let Err(e)=self.finish_mix(handle,None){log.push(format!("recording: PCM mux failed: {e:#}"));}
        if let Some(wav) = self.wav.remove(&handle) {
            let job = storage
                .filter(|_| writes.len() < 64)
                .ok_or_else(|| anyhow::anyhow!("no storage write capacity"))
                .and_then(|s| s.begin_write(&wav.path, wav.bytes().into()));
            match job {
                Ok(job) => writes.push_back(job),
                Err(e) => log.push(format!("recording: {} was not written: {e:#}", wav.path)),
            }
        }
        let (name, bytes) = if let Some((name, writer, _)) = self.avi.remove(&handle) {
            (name, writer.finish())
        } else if let Some((name, writer)) = self.wmv.remove(&handle) {
            (name, writer.finish())
        } else {
            return;
        };
        let job = storage
            .filter(|_| writes.len() < 64)
            .ok_or_else(|| anyhow::anyhow!("no storage write capacity"))
            .and_then(|s| s.begin_write(&name, bytes.into()));
        match job {
            Ok(job) => writes.push_back(job),
            Err(e) => log.push(format!("recording: {name} was not written: {e:#}")),
        }
    }
}

fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}

fn close_avi(rt: &mut Rt, h: ObjectHandle) -> Result<()> {
    let now=rt.host().now;
    rt.host_mut().record.finish_mix(h.0,Some(now)).map_err(err)?;
    let Some((name, writer, _)) = rt.host().record.avi.get(&h.0) else {
        return Ok(());
    };
    if !rt.host().can_suspend {
        return Err(unsupported(
            "Layer.closeAVI in this callback",
            "a resumable atomic write",
        ));
    }
    if rt.host().writes.len() >= 64 {
        return Err(TjsError::runtime("native write queue budget"));
    }
    let job = rt
        .host()
        .storage()?
        .begin_write(name, writer.finish().into())
        .map_err(err)?;
    rt.host_mut().record.avi.remove(&h.0);
    rt.host_mut().writes.push_back(job);
    rt.request_suspend();
    Ok(())
}

fn open_avi(
    rt: &mut Rt,
    t: Option<ObjectHandle>,
    a: Vec<Variant>,
    compressed: bool,
) -> Result<Variant> {
    let method = if compressed {
        "Layer.openCompressedAVI"
    } else {
        "Layer.openAVI"
    };
    let h = this_of(rt, t, method)?;
    let name = a
        .first()
        .ok_or_else(TjsError::bad_param_count)?
        .to_tjs_string()?;
    let fps = a
        .get(1)
        .ok_or_else(TjsError::bad_param_count)?
        .to_integer()?;
    let fps = u32::try_from(fps).map_err(|_| TjsError::runtime("AVIFileCreateStream"))?;
    let layer = rt.host().layer(h)?;
    let (w, height) = (layer.image_width as u32, layer.image_height as u32);
    if crate::storage::overlay_path(&name).map_err(err)?.is_none()
        || rt.host().storage()?.asset_collision(&name)
    {
        return Err(TjsError::runtime(format!("{name}:can't open")));
    }
    let stream = Some("KIRIKIRI".to_owned());
    if !compressed {
        let writer = AviWriter::new(w, height, fps, stream)
            .map_err(|_| TjsError::runtime("AVIFileCreateStream"))?;
        close_avi(rt, h)?;
        rt.host_mut().record.avi.insert(h.0, (name, writer, -1));
        return Ok(Variant::Void);
    }
    let mjpeg = AviWriter::mjpeg(w, height, fps, stream.clone(), 90).map_err(err)?;
    // WMV3 needs even dimensions. Offer only formats the writer accepts.
    let wmv3 = AviWriter::wmv3(w, height, fps, stream, 80).ok();
    let mut buttons = vec![DialogButton {
        id: 1,
        label: "MJPEG".into(),
    }];
    if wmv3.is_some() {
        buttons.push(DialogButton {
            id: 2,
            label: "WMV3".into(),
        });
    }
    // Mixer choices require an already started, granted capture on this
    // layer. Selecting an encoder never opens an input device.
    let pcm = rt.host().record.wav.get(&h.0).is_some_and(|c| {
        c.started && c.rate >= fps && (c.running || !c.pcm.captured().is_empty())
    });
    if pcm {
        buttons.push(DialogButton { id: 3, label: "MJPEG + PCM".into() });
        if wmv3.is_some() {
            buttons.push(DialogButton { id: 4, label: "WMV3 + PCM".into() });
        }
    }
    buttons.push(DialogButton {
        id: 0,
        label: "Cancel".into(),
    });
    let dialog = DialogSpec {
        id: 0,
        title: "AVI compression".into(),
        message: format!("{w} × {height}   {fps} fps"),
        buttons,
        default: 1,
        cancel: Some(0),
        font: rt.host().font.clone(),
        text_size: 18,
    };
    close_avi(rt, h)?;
    let value = crate::message_dialog::open(rt, method, dialog)?;
    let id = rt.host().dialog_serial;
    rt.host_mut().record.choice = Some(AviChoice {
        id,
        layer: h,
        name,
        mjpeg,
        wmv3,
        pcm,
    });
    Ok(value)
}

fn record_avi(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "Layer.recordAVI")?;
    let frame = a
        .first()
        .ok_or_else(TjsError::bad_param_count)?
        .to_integer()?;
    let Some((_, writer, last)) = rt.host().record.avi.get(&h.0) else {
        return Err(TjsError::runtime("AVI file not opened"));
    };
    if frame <= *last {
        return Ok(Variant::Void);
    }
    let size = writer.size();
    let layer = rt.host().layer(h)?;
    if [layer.image_width, layer.image_height] != [i64::from(size[0]), i64::from(size[1])] {
        return Err(TjsError::runtime("layer size has changed"));
    }
    if frame < 0 || frame > i64::from(u32::MAX) {
        return Err(TjsError::runtime("AVIStreamWrite"));
    }
    let compressed = writer.is_compressed();
    writer.check_position(frame as u32).map_err(err)?;
    if compressed && !rt.host().can_suspend {
        return Err(unsupported("Layer.recordAVI", "a resumable encoder worker"));
    }
    let (_, rgba) = crate::province_ex::pixels(rt, h, "Layer.recordAVI")?;
    let state = &mut rt.host_mut().record;
    if compressed {
        let permit = state.reserve()?;
        let (name, mut writer, previous) = state.avi.remove(&h.0).unwrap();
        let task = permit
            .spawn(move |cancel| {
                cancel.check()?;
                let result = writer.push_rgba(frame as u32, rgba.to_vec());
                let last = if result.is_ok() { frame } else { previous };
                Ok((Recording::Avi(writer, last), result))
            })
            .map_err(err)?;
        state.pending = Some(Pending {
            owner: h,
            name,
            task,
        });
        rt.request_suspend();
    } else {
        let (_, writer, last) = state.avi.get_mut(&h.0).unwrap();
        writer
            .push_rgba(frame as u32, rgba.to_vec())
            .map_err(|e| TjsError::runtime(format!("AVIStreamWrite: {e}")))?;
        *last = frame;
    }
    Ok(Variant::Void)
}

fn declined(rt: &mut Rt, member: &str, capability: &str) -> TjsError {
    rt.host_mut().log.push(format!(
        "{member}: declined, the player does not provide {capability}"
    ));
    unsupported(member, capability)
}

pub(crate) fn install_layer_ex_avi(rt: &mut Rt) {
    let Some(class) = rt.global_member("Layer").object_handle() else {
        return;
    };
    methods(
        rt,
        class,
        &[
            ("openAVI", |rt, t, a| open_avi(rt, t, a, false)),
            ("openCompressedAVI", |rt, t, a| open_avi(rt, t, a, true)),
            ("recordAVI", record_avi),
            ("closeAVI", |rt, t, _| {
                let h = this_of(rt, t, "Layer.closeAVI")?;
                close_avi(rt, h)?;
                Ok(Variant::Void)
            }),
            ("openWAV", open_wav),
            ("startWAV", |rt, t, _| {
                let h = this_of(rt, t, "Layer.startWAV")?;
                if let Some(c) = rt.host_mut().record.wav.get_mut(&h.0) {
                    if !c.started {
                        c.started = true;
                        c.running = true;
                        if rt.host().can_suspend {
                            rt.request_suspend();
                        }
                    }
                }
                Ok(Variant::Void)
            }),
            ("stopWAV", |rt, t, _| {
                let h = this_of(rt, t, "Layer.stopWAV")?;
                let now = rt.host().now;
                if let Some(c) = rt.host_mut().record.wav.get_mut(&h.0) {
                    c.stop(now).map_err(err)?;
                }
                Ok(Variant::Void)
            }),
            ("closeWAV", |rt, t, _| {
                let h = this_of(rt, t, "Layer.closeWAV")?;
                close_wav(rt, h)?;
                Ok(Variant::Void)
            }),
        ],
    );
}

const ENCODER_PROPERTIES: [(&str, i64); 6] = [
    ("videoQuality", 50),
    ("secondPerKey", 5),
    ("videoTimeScale", 1),
    ("videoTimeRate", 30),
    ("videoWidth", 640),
    ("videoHeight", 480),
];

pub(crate) fn install_video_encoder(rt: &mut Rt) {
    if rt.global_member("videoEncoder").object_handle().is_some() {
        return;
    }
    fn members(rt: &mut Rt, h: ObjectHandle) {
        for (name, default) in ENCODER_PROPERTIES {
            rt.set_object_member(
                h,
                &format!("__videoEncoder_{name}"),
                Variant::Integer(default),
            );
            rt.register_object_native_property(
                h,
                name,
                move |rt, t| {
                    let h = this_of(rt, t, name)?;
                    Ok(rt.object_member(h, &format!("__videoEncoder_{name}")))
                },
                move |rt, t, v| {
                    let h = this_of(rt, t, name)?;
                    // NCB long properties: integer conversion of the value.
                    let v = v.to_integer()? as i32;
                    rt.set_object_member(
                        h,
                        &format!("__videoEncoder_{name}"),
                        Variant::Integer(i64::from(v)),
                    );
                    Ok(())
                },
            );
        }
        methods(
            rt,
            h,
            &[
                ("open", open_wmv),
                ("close", |rt, t, _| {
                    let h = this_of(rt, t, "videoEncoder.close")?;
                    close_wmv(rt, h)?;
                    Ok(Variant::Void)
                }),
                ("encodeVideoSample", encode_sample),
            ],
        );
    }
    let class = rt.alloc_native_constructor(|rt: &mut Rt, this: Option<ObjectHandle>, _| {
        let instance = this
            .map(|h| rt.bound_this(h).unwrap_or(h))
            .filter(|h| *h != rt.global_handle())
            .unwrap_or_else(|| rt.alloc_ordinary_object());
        rt.add_object_class_info(instance, "videoEncoder");
        members(rt, instance);
        Ok(Variant::Object(instance))
    });
    rt.add_object_class_info(class, "videoEncoder");
    rt.set_global_member("videoEncoder", Variant::Object(class));
}

fn close_wmv(rt: &mut Rt, h: ObjectHandle) -> Result<()> {
    if !rt.host().record.wmv.contains_key(&h.0) {
        return Ok(());
    }
    if !rt.host().can_suspend || rt.host().writes.len() >= 64 {
        return Err(unsupported(
            "videoEncoder.close",
            "a resumable storage write",
        ));
    }
    let storage = rt.host().storage()?;
    let (name, writer) = rt.host().record.wmv.get(&h.0).unwrap();
    let job = storage
        .begin_write(name, writer.finish().into())
        .map_err(err)?;
    rt.host_mut().record.wmv.remove(&h.0);
    rt.host_mut().writes.push_back(job);
    rt.request_suspend();
    Ok(())
}
fn open_wmv(rt: &mut Rt, t: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "videoEncoder.open")?;
    let name = args
        .first()
        .ok_or_else(TjsError::bad_param_count)?
        .to_tjs_string()?;
    close_wmv(rt, h)?;
    let get = |key: &str| -> Result<u32> {
        let n = rt
            .object_member(h, &format!("__videoEncoder_{key}"))
            .to_integer()?;
        Ok(n.try_into().unwrap_or(0))
    };
    let writer = WmvWriter::new_wmv3(
        [get("videoWidth")?, get("videoHeight")?],
        get("videoTimeRate")?,
        get("videoTimeScale")?,
        get("videoQuality")?,
    );
    let Ok(mut writer) = writer else {
        return Ok(Variant::Integer(0));
    };
    // WMVEncoder.cpp AddVideoStream targets 1/30 of the input bit rate.
    let [width,height] = writer.size();
    let target = u64::from(width) * u64::from(height) * 32 * u64::from(get("videoTimeRate")?)
        / u64::from(get("videoTimeScale")?) / 30;
    writer.set_compression(get("secondPerKey")?,target.max(1)).map_err(err)?;
    if crate::storage::overlay_path(&name).map_err(err)?.is_none()
        || rt.host().storage()?.asset_collision(&name)
        || rt.host().record.wmv.len() >= 4
    {
        return Ok(Variant::Integer(0));
    }
    rt.host_mut().record.wmv.insert(h.0, (name, writer));
    Ok(Variant::Integer(1))
}
fn encode_sample(rt: &mut Rt, t: Option<ObjectHandle>, args: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "videoEncoder.encodeVideoSample")?;
    let value = args.first().ok_or_else(TjsError::bad_param_count)?;
    let layer = object_arg(value)
        .filter(|&v| rt.host().layer(v).is_ok())
        .ok_or_else(|| TjsError::runtime("invalid type"))?;
    let size = rt
        .host()
        .record
        .wmv
        .get(&h.0)
        .ok_or_else(|| TjsError::runtime("not opened"))?
        .1
        .size();
    let l = rt.host().layer(layer)?;
    if [l.image_width, l.image_height] != size.map(i64::from) {
        return Err(TjsError::runtime("invalid layer size"));
    }
    if !rt.host().can_suspend {
        return Err(unsupported(
            "encodeVideoSample",
            "a resumable encoder worker",
        ));
    }
    let (_, rgba) = crate::province_ex::pixels(rt, layer, "videoEncoder.encodeVideoSample")?;
    let state = &mut rt.host_mut().record;
    let permit = state.reserve()?;
    let (name, mut writer) = state.wmv.remove(&h.0).unwrap();
    let task = permit
        .spawn(move |cancel| {
            cancel.check()?;
            let result = writer.push(&rgba);
            Ok((Recording::Wmv(writer), result))
        })
        .map_err(err)?;
    state.pending = Some(Pending {
        owner: h,
        name,
        task,
    });
    rt.request_suspend();
    Ok(Variant::Void)
}
pub(crate) fn poll(
    rt: &mut Rt,
    host: &mut dyn crysirror_core::service::HostServices,
    client: crysirror_core::state::ClientId,
) -> anyhow::Result<bool> {
    for wav in rt.host_mut().record.wav.values_mut().filter(|w| w.running) {
        if wav.stream.is_none() {
            let input = host.open_audio_capture(client, wav.rate)?;
            anyhow::ensure!(input.sample_rate() == wav.rate, "capture rate mismatch");
            wav.stream = Some(input);
        }
        wav.read(host.now_ms())?;
    }
    let state = &mut rt.host_mut().record;
    if let Some(mut pending) = state.pending.take() {
        let Some((writer, result)) = pending.task.try_take()? else {
            state.pending = Some(pending);
            return Ok(false);
        };
        match writer {
            Recording::Wmv(w) => {
                state.wmv.insert(pending.owner.0, (pending.name, w));
            }
            Recording::Avi(w, last) => {
                state.avi.insert(pending.owner.0, (pending.name, w, last));
            }
        }
        result?;
    }
    Ok(true)
}

struct Capture {
    path: String,
    rate: u32,
    channels: u8,
    bits: u8,
    started: bool,
    running: bool,
    stream: Option<Box<dyn crysirror_core::service::AudioCaptureStream>>,
    pcm: crysirror_audio::capture::PcmCaptureBuffer,
    mux_start:Option<usize>,
}
impl Capture {
    fn avi_pcm(&self, samples:&[u8]) -> (u32, u16, u16, Vec<u8>) {
        let width = usize::from(self.bits / 8);
        let data = if width <= 2 {
            samples.to_vec()
        } else {
            samples.chunks_exact(width)
                .flat_map(|v| [v[width - 2], v[width - 1]]).collect()
        };
        (self.rate, self.channels.into(), self.bits.min(16).into(), data)
    }

    fn read(&mut self, now: u64) -> anyhow::Result<()> {
        if let Some(stream) = &mut self.stream {
            let mut frames = vec![];
            stream.read(now, &mut frames)?;
            if self.pcm.append(&frames) {
                self.stream = None;
                self.running = false;
            }
        }
        Ok(())
    }
    fn stop(&mut self, now: u64) -> anyhow::Result<()> {
        self.read(now)?;
        self.stream = None;
        self.running = false;
        Ok(())
    }
    fn bytes(&self) -> &[u8] {
        if self.started { self.pcm.bytes() } else { &[] }
    }
}
fn open_wav(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "Layer.openWAV")?;
    rt.host().layer(h)?;
    let [name, channels, rate, bits, interval, ..] = a.as_slice() else {
        return Err(TjsError::bad_param_count());
    };
    if !rt.host().record.capture_available {
        return Err(declined(
            rt,
            "Layer.openWAV",
            "a granted audio capture source",
        ));
    }
    let path = name.to_tjs_string()?;
    if crate::storage::overlay_path(&path).map_err(err)?.is_none()
        || rt.host().storage()?.asset_collision(&path)
    {
        return Err(err("cannot create WAV file"));
    }
    let rate = u32::try_from(rate.to_integer()?).map_err(err)?;
    let interval = u32::try_from(interval.to_integer()?).map_err(err)?;
    if !(8000..=192000).contains(&rate) || !(1..=60000).contains(&interval) {
        return Err(err("waveInOpen"));
    }
    let frames = u64::from(rate) * u64::from(interval) / 1000;
    let channels = u8::try_from(channels.to_integer()?).map_err(err)?;
    let bits = u8::try_from(bits.to_integer()?).map_err(err)?;
    let other: usize = rt
        .host()
        .record
        .wav
        .iter()
        .filter(|(id, _)| **id != h.0)
        .map(|(_, c)| c.pcm.bytes().len())
        .sum();
    if other as u64 + frames * u64::from(channels) * u64::from(bits) / 8 > 32 << 20
        || (rt.host().record.wav.len() >= 4 && !rt.host().record.wav.contains_key(&h.0))
    {
        return Err(err("capture budget"));
    }
    let pcm = crysirror_audio::capture::PcmCaptureBuffer::new(channels, bits, frames as usize)
        .map_err(err)?;
    close_wav(rt, h)?;
    rt.host_mut().record.wav.insert(
        h.0,
        Capture {
            path,
            rate,
            channels,
            bits,
            started: false,
            running: false,
            mux_start:None,
            stream: None,
            pcm,
        },
    );
    Ok(Variant::Void)
}
fn close_wav(rt: &mut Rt, h: ObjectHandle) -> Result<()> {
    let now = rt.host().now;
    let Some(c) = rt.host_mut().record.wav.get_mut(&h.0) else {
        return Ok(());
    };
    c.stop(now).map_err(err)?;
    rt.host_mut().record.finish_mix(h.0,None).map_err(err)?;
    if rt.host().writes.len() >= 64 {
        return Err(err("capture write budget"));
    }
    let c = &rt.host().record.wav[&h.0];
    let job = rt
        .host()
        .storage()?
        .begin_write(&c.path, c.bytes().into())
        .map_err(err)?;
    rt.host_mut().record.wav.remove(&h.0);
    rt.host_mut().writes.push_back(job);
    if rt.host().can_suspend {
        rt.request_suspend();
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn live_mix_excludes_earlier_samples_and_unfilled_capture_tail() -> anyhow::Result<()> {
    let mut state = State::default();
    let mut pcm = crysirror_audio::capture::PcmCaptureBuffer::new(2, 24, 128)?;
    pcm.append(&[[0.; 2]; 3]);
    let start = pcm.captured().len();
    pcm.append(&[[0.; 2]; 8]);
    state.wav.insert(1, Capture {
        path: "savedata/interval.pcm".into(), rate: 8000, channels: 2, bits: 24,
        running: false, started: true, stream: None, pcm, mux_start: Some(start),
    });
    let mut writer = AviWriter::mjpeg(16, 16, 25, None, 90)?;
    writer.push_rgba(0, [0, 0, 0, 255].repeat(256))?;
    state.avi.insert(1, ("savedata/test.avi".into(), writer, 0));
    state.finish_mix(1, None)?;
    state.finish_mix(1, None)?;
    assert_eq!(state.wav[&1].bytes().len(), 128 * 6);
    let file = state.avi[&1].1.finish();
    let mut reader = crysirror_video::avi::stream::Movie::open(std::io::Cursor::new(file))?;
    let mut count = 0;
    reader.pcm(|| false, |_, rate, channels, data| {
        assert_eq!((rate, channels), (8000, 2));
        count += data.len();
        Ok(true)
    })?;
    assert_eq!(count, 16);
    // Reuse a stopped interval. Keep WAV padding out of the new AVI.
    state.choice = Some(AviChoice {
        id: 1, layer: ObjectHandle(1), name: "savedata/stopped.avi".into(),
        mjpeg: AviWriter::mjpeg(16, 16, 25, None, 90)?, wmv3: None, pcm: true,
    });
    assert_eq!(state.dialog_result(1, 3, 0), 1);
    let writer = &mut state.avi.get_mut(&1).unwrap().1;
    writer.push_rgba(0, [0, 0, 0, 255].repeat(256))?;
    let mut reader = crysirror_video::avi::stream::Movie::open(std::io::Cursor::new(writer.finish()))?;
    let mut captured = 0;
    reader.pcm(|| false, |_, _, _, data| {
        captured += data.len();
        Ok(true)
    })?;
    assert_eq!(captured, 22);
    Ok(())
}
