// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! `VideoOverlay` over the shared engine media service (`MediaRequest`, the
//! runtime's MPEG/ASF/AVI/OMV decoders). The facade keeps only native status and
//! event naming:
//!
//! - `open` resolves the storage; `prepare` checks the container is one the
//!   shared decoders accept and then reports `onPeriod(perPrepare)` (there is
//!   no separate pre-roll; decoding starts at `play`).
//! - `play`/`stop`/`close` become `MediaRequest::Play/Stop`; status changes
//!   reach the script as `onStatusChanged(status)` through the deferred
//!   dispatch queue, and media `Ended`/`Failed` becomes `"stop"`.
//! - Layer mode (`vomLayer`) paints the media texture into `layer1`/`layer2`
//!   (scaled to their image size); overlay/mixer modes show it in an engine
//!   layer above every KiriKiri layer at the overlay's bounds.
//! - `pause` freezes the shared media clock (status `"pause"`), `play`
//!   resumes it; `rewind` and `frame = n` seek the shared media (krkrz
//!   VideoOvlImpl.cpp Pause/Rewind/SetFrame), keeping the current state.
//!   `frame` reads the presented picture index. Segment rewind posts perSegLoop.
use crate::natives::*;
use crysirror_core::{
    deferred_dispatch::DispatchPhase,
    service::{HostServices, MediaPhase, MediaRequest},
    state::ClientId,
};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle, Variant},
};
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};

/// Engine media identities owned by this adapter (RealLive uses 0).
const MEDIA_BASE: u32 = 512;
/// Engine layer ids for overlay-mode output, above every KiriKiri layer.
const OVERLAY_LAYER: u32 = 0x7e00_0000;
const MAX_OVERLAYS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Status {
    Unload,
    Stop,
    Play,
    Pause,
}

impl Status {
    fn name(&self) -> &'static str {
        match self {
            Status::Unload => "unload",
            Status::Stop => "stop",
            Status::Play => "play",
            Status::Pause => "pause",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Overlay {
    media: u32,
    asset: Option<String>,
    streams: Option<usize>,
    selected: usize,
    status: Status,
    texture: Option<String>,
    shown: bool,
    statuses: VecDeque<&'static str>,
    periods: VecDeque<i64>,
}

#[derive(Debug)]
enum Request {
    Play(usize),
    Stop(usize),
    Pause(usize),
    Resume(usize),
    /// Seek to a picture index.
    Seek(usize, i64),
    Audio(usize, u32),
}

#[derive(Debug, Default)]
pub struct Videos {
    overlays: BTreeMap<usize, Overlay>,
    requests: VecDeque<Request>,
}

fn overlay<'a>(rt: &'a mut Rt, h: ObjectHandle, what: &str) -> Result<&'a mut Overlay> {
    rt.host_mut()
        .videos
        .overlays
        .get_mut(&h.0)
        .ok_or_else(|| TjsError::runtime(format!("{what}: VideoOverlay is not constructed")))
}

/// Queue `onStatusChanged(status)` (deferred kind 2) or `onPeriod(type)`
/// (kind 3) for this object.
fn post(rt: &mut Rt, h: ObjectHandle, status: Option<&'static str>, period: Option<i64>) -> Result<()> {
    let o = overlay(rt, h, "VideoOverlay event")?;
    let kind = match (status, period) {
        (Some(s), _) => {
            o.statuses.push_back(s);
            2
        }
        (None, Some(p)) => {
            o.periods.push_back(p);
            3
        }
        _ => return Ok(()),
    };
    let client = rt.host().client;
    rt.host_mut()
        .deferred
        .post(
            client,
            crate::async_trigger::target(h.0, kind),
            DispatchPhase::Exclusive,
            false,
        )
        .map_err(|e| TjsError::runtime(e.to_string()))
}

/// krkrz `SetStatus` (VideoOvlIntf.cpp:84-108): the native call itself
/// fires `onStatusChanged` (TVP_EPT_IMMEDIATE) after cancelling this
/// object's undelivered events (TVPCancelSourceEvents).
fn set_status(rt: &mut Rt, h: ObjectHandle, status: Status) -> Result<()> {
    let o = overlay(rt, h, "VideoOverlay")?;
    if o.status == status {
        return Ok(());
    }
    o.status = status.clone();
    o.statuses.clear();
    o.periods.clear();
    let client = rt.host().client;
    for kind in [2, 3] {
        rt.host_mut()
            .deferred
            .cancel(client, crate::async_trigger::target(h.0, kind));
    }
    rt.call_object_method(h, "onStatusChanged", vec![Variant::String(status.name().into())])?;
    Ok(())
}

/// krkrz `SetStatusAsync` (:110-133): media-driven changes are posted.
fn set_status_async(rt: &mut Rt, h: ObjectHandle, status: Status) -> Result<()> {
    let o = overlay(rt, h, "VideoOverlay")?;
    if o.status == status {
        return Ok(());
    }
    o.status = status.clone();
    o.statuses.clear();
    o.periods.clear();
    let client = rt.host().client;
    for kind in [2, 3] {
        rt.host_mut()
            .deferred
            .cancel(client, crate::async_trigger::target(h.0, kind));
    }
    post(rt, h, Some(status.name()), None)
}

/// KiriKiri movie quality selectors can ship a same-stem MPEG low-quality
/// copy. Preserve the requested movie when the engine supports its audio.
fn compatible_movie(storage: &crate::storage::Storage, name: &str, primary: &str) -> Option<String> {
    let (stem, extension) = name.rsplit_once('.')?;
    if !extension.eq_ignore_ascii_case("wmv") {
        return None;
    }
    let sibling = storage.resolve(&format!("{stem}_sd.mpg"))?;
    let head = storage.read_prefix(&sibling, 4).ok()?;
    if !head.starts_with(&[0, 0, 1, 0xba]) && !head.starts_with(&[0, 0, 1, 0xb3]) {
        return None;
    }
    let header = storage.read_prefix(primary, 64 * 1024).ok()?;
    let unsupported = crysirror_video::asf::has_unsupported_audio(
        &mut std::io::Cursor::new(header),
    ).ok()?;
    unsupported.then_some(sibling)
}

fn open(rt: &mut Rt, t: Option<ObjectHandle>, a: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "VideoOverlay.open")?;
    let name = string(&a, 0, "VideoOverlay.open")?;
    let storage = rt.host().storage()?;
    let mut path = storage
        .resolve(&name)
        .ok_or_else(|| TjsError::runtime(format!("video storage absent: {name}")))?;
    if let Some(sibling) = compatible_movie(storage, &name, &path) {
        rt.host_mut().log.push(format!("VideoOverlay: unsupported ASF audio in {path}; using {sibling}"));
        path = sibling;
    }
    if active(overlay(rt, h, "VideoOverlay.open")?) {
        rt.host_mut().videos.requests.push_back(Request::Stop(h.0));
    }
    let o = overlay(rt, h, "VideoOverlay.open")?;
    o.asset = Some(path);
    o.streams = None;
    o.selected = 0;
    rt.set_object_member(h, "__frame", Variant::Integer(0));
    set_status(rt, h, Status::Stop)?;
    Ok(Variant::Void)
}

fn swf(asset:&str)->bool {
    cfg!(all(feature="flash",not(target_arch="wasm32"))) && asset.to_ascii_lowercase().ends_with(".swf")
}

fn prepare(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "VideoOverlay.prepare")?;
    // krkrz Prepare returns without posting a period event once the movie is closed.
    let Some(asset) = overlay(rt, h, "VideoOverlay.prepare")?.asset.clone() else {
        return Ok(Variant::Void);
    };
    // Accept only containers the shared decoders handle, so a later play
    // cannot have been reported ready for a format that will fail.
    let head = rt
        .host()
        .storage()?
        .read_prefix(&asset, 16)
        .map_err(|e| TjsError::runtime(format!("{asset}: {e}")))?;
    const ASF: [u8; 4] = [0x30, 0x26, 0xb2, 0x75];
    let mpeg = head.starts_with(&[0, 0, 1, 0xba]) || head.starts_with(&[0, 0, 1, 0xb3]);
    if crysirror_video::avi::is_avi(&head) {
        // Use the same track parser as the playback worker. A RIFF signature
        // alone says nothing about whether its video codec is available.
        let reader = rt.host().storage()?.movie_reader(&asset)
            .map_err(|e| TjsError::runtime(format!("{asset}: {e}")))?;
        crysirror_runtime::media::probe::probe_reader(ClientId(rt.host().client), reader)
            .map_err(|e| TjsError::runtime(format!("VideoOverlay.prepare {asset}: {e}")))?;
    } else if !(head.starts_with(&ASF) || mpeg || head.starts_with(b"OggS")
        || (swf(&asset) && head.len()>=8 && matches!(&head[..3], b"FWS" | b"CWS" | b"ZWS"))) {
        return Err(unsupported(
            "VideoOverlay.prepare",
            "a shared decoder for this video container",
        ));
    }
    // krkr perPrepare (2): the video is ready to start.
    rt.host_mut().log.push(format!("VideoOverlay.prepare {asset}"));
    post(rt, h, None, Some(2))?;
    Ok(Variant::Void)
}

fn play(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "VideoOverlay.play")?;
    if overlay(rt, h, "VideoOverlay.play")?.asset.is_none() {
        return Err(TjsError::runtime("VideoOverlay.play: no video is open"));
    }
    let request = match overlay(rt, h, "VideoOverlay.play")?.status {
        Status::Pause => Request::Resume(h.0),
        Status::Play => return Ok(Variant::Void),
        _ => Request::Play(h.0),
    };
    rt.host_mut().videos.requests.push_back(request);
    set_status(rt, h, Status::Play)?;
    Ok(Variant::Void)
}

fn active(o: &Overlay) -> bool {
    matches!(o.status, Status::Play | Status::Pause)
}

fn pause(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "VideoOverlay.pause")?;
    if overlay(rt, h, "VideoOverlay.pause")?.status == Status::Play {
        rt.host_mut().videos.requests.push_back(Request::Pause(h.0));
        set_status(rt, h, Status::Pause)?;
    }
    Ok(Variant::Void)
}

/// krkrz Rewind: back to the first picture in the current state.
fn rewind(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "VideoOverlay.rewind")?;
    seek_frame(rt, h, 0)?;
    Ok(Variant::Void)
}

fn seek_frame(rt: &mut Rt, h: ObjectHandle, frame: i64) -> Result<()> {
    if frame < 0 {
        return Err(TjsError::runtime("VideoOverlay frame must be non-negative"));
    }
    rt.set_object_member(h, "__frame", Variant::Integer(frame));
    if active(overlay(rt, h, "VideoOverlay")?) {
        rt.host_mut().videos.requests.push_back(Request::Seek(h.0, frame));
    }
    Ok(())
}

fn stop(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "VideoOverlay.stop")?;
    if active(overlay(rt, h, "VideoOverlay.stop")?) {
        rt.host_mut().log.push("VideoOverlay.stop native".into());
        rt.host_mut().videos.requests.push_back(Request::Stop(h.0));
        set_status(rt, h, Status::Stop)?;
    }
    Ok(Variant::Void)
}

fn close(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "VideoOverlay.close")?;
    if rt.host().videos.overlays.get(&h.0).is_none() {
        return Ok(Variant::Void);
    }
    if active(overlay(rt, h, "VideoOverlay.close")?) {
        rt.host_mut().log.push("VideoOverlay.close native while playing".into());
        rt.host_mut().videos.requests.push_back(Request::Stop(h.0));
    }
    overlay(rt, h, "VideoOverlay.close")?.asset = None;
    set_status(rt, h, Status::Unload)?;
    Ok(Variant::Void)
}

/// Invalidation: release the media without script events (krkrz clears
/// CanDeliverEvents before the native finalizer closes the video).
fn finalize(rt: &mut Rt, t: Option<ObjectHandle>, _: Vec<Variant>) -> Result<Variant> {
    let h = this_of(rt, t, "VideoOverlay.finalize")?;
    let Some(o) = rt.host_mut().videos.overlays.get_mut(&h.0) else {
        return Ok(Variant::Void);
    };
    let playing = active(o);
    o.asset = None;
    o.status = Status::Unload;
    o.statuses.clear();
    o.periods.clear();
    if playing {
        rt.host_mut().videos.requests.push_back(Request::Stop(h.0));
    }
    Ok(Variant::Void)
}

fn stream_count(rt: &mut Rt, h: ObjectHandle) -> Result<usize> {
    let o = overlay(rt, h, "VideoOverlay")?;
    let Some(path) = o.asset.clone() else { return Ok(0); };
    if swf(&path) { return Ok(0); }
    if let Some(n) = o.streams { return Ok(n); }
    let storage = rt.host().storage()?;
    let header = storage.read_prefix(&path, 16).map_err(|e| TjsError::runtime(e.to_string()))?;
    let streams = if crysirror_video::avi::is_avi(&header) {
        let reader = storage.movie_reader(&path).map_err(|e| TjsError::runtime(e.to_string()))?;
        crysirror_runtime::media::probe::avi_audio_streams(reader)
            .map_err(|e| TjsError::runtime(format!("VideoOverlay.open {path}: {e}")))?
    } else { 1 };
    overlay(rt, h, "VideoOverlay")?.streams = Some(streams);
    Ok(streams)
}

fn select_audio(rt: &mut Rt, h: ObjectHandle, stream: i64) -> Result<()> {
    if stream < 0 || stream >= stream_count(rt, h)? as i64 {
        return Err(TjsError::runtime("VideoOverlay audio stream out of range"));
    }
    let o = overlay(rt, h, "VideoOverlay.selectAudioStream")?;
    if o.selected != stream as usize {
        o.selected = stream as usize;
        if active(o) {
            rt.host_mut().videos.requests.push_back(Request::Audio(h.0, stream as u32));
        }
    }
    Ok(())
}

pub fn install(rt: &mut Rt) {
    let c = native_class(rt, "VideoOverlay", |rt, t, _| {
        let h = this_of(rt, t, "VideoOverlay")?;
        for (n, v) in [
            ("mode", 0),
            ("visible", 0),
            ("loop", 0),
            ("periodEventFrame", -1),
            ("left", 0),
            ("top", 0),
            ("width", 0),
            ("height", 0),
            ("volume", 100000),
            ("pan", 0),
            ("audioVolume", 100000),
            ("audioBalance", 0),
            ("segmentLoopStartFrame", -1),
            ("segmentLoopEndFrame", -1),
        ] {
            rt.set_object_member(h, n, Variant::Integer(v));
        }
        rt.set_object_member(h, "playRate", Variant::Real(1.0));
        rt.set_object_member(h, "__frame", Variant::Integer(0));
        for layer in ["layer1", "layer2"] {
            rt.set_object_member(h, layer, Variant::Null);
        }
        let videos = &mut rt.host_mut().videos;
        if !videos.overlays.contains_key(&h.0) {
            if videos.overlays.len() >= MAX_OVERLAYS {
                return Err(TjsError::runtime("VideoOverlay limit"));
            }
            let media = (0..MAX_OVERLAYS as u32)
                .map(|i| MEDIA_BASE + i)
                .find(|m| !videos.overlays.values().any(|o| o.media == *m))
                .expect("bounded above");
            videos.overlays.insert(
                h.0,
                Overlay {
                    media,
                    asset: None,
                    streams: None,
                    selected: 0,
                    status: Status::Unload,
                    texture: None,
                    shown: false,
                    statuses: VecDeque::new(),
                    periods: VecDeque::new(),
                },
            );
        }
        Ok(Variant::Void)
    });
    methods(
        rt,
        c,
        &[
            ("finalize", finalize),
            ("open", open),
            ("prepare", prepare),
            ("play", play),
            ("stop", stop),
            ("close", close),
            ("pause", pause),
            ("rewind", rewind),
            // (-1, -1) is "no segment loop" (what a save without one restores).
            ("setSegmentLoop", |rt, t, a| {
                let h = this_of(rt, t, "VideoOverlay.setSegmentLoop")?;
                let (start, end) = (int(&a, 0, -1)?, int(&a, 1, -1)?);
                rt.set_object_member(h, "segmentLoopStartFrame", Variant::Integer(start));
                rt.set_object_member(h, "segmentLoopEndFrame", Variant::Integer(end));
                Ok(Variant::Void)
            }),
            ("selectAudioStream", |rt, t, a| {
                let h = this_of(rt, t, "VideoOverlay.selectAudioStream")?;
                select_audio(rt, h, int(&a, 0, 0)?)?;
                Ok(Variant::Void)
            }),
            // Deferred dispatch targets: one queued event per post.
            ("__crysirror_notify_status", |rt, t, _| {
                let h = this_of(rt, t, "VideoOverlay")?;
                let Some(status) = overlay(rt, h, "VideoOverlay")?.statuses.pop_front() else {
                    return Ok(Variant::Void);
                };
                rt.call_object_method(h, "onStatusChanged", vec![Variant::String(status.into())])
            }),
            ("__crysirror_notify_fade", |rt, t, _| {
                let h = this_of(rt, t, "VideoOverlay")?;
                let Some(period) = overlay(rt, h, "VideoOverlay")?.periods.pop_front() else {
                    return Ok(Variant::Void);
                };
                rt.call_object_method(h, "onPeriod", vec![Variant::Integer(period)])
            }),
            ("onStatusChanged", |_, _, _| Ok(Variant::Void)),
            ("onPeriod", |_, _, _| Ok(Variant::Void)),
            ("onCallbackCommand", |_, _, _| Ok(Variant::Void)),
        ],
    );
    // Geometry/mixing state is recorded and applied to the engine output.
    methods(
        rt,
        c,
        &[
            ("setPos", |rt, t, a| {
                let h = this_of(rt, t, "VideoOverlay.setPos")?;
                for (i, k) in ["left", "top"].iter().enumerate() {
                    rt.set_object_member(h, *k, Variant::Integer(int(&a, i, 0)?));
                }
                Ok(Variant::Void)
            }),
            ("setSize", |rt, t, a| {
                let h = this_of(rt, t, "VideoOverlay.setSize")?;
                for (i, k) in ["width", "height"].iter().enumerate() {
                    rt.set_object_member(h, *k, Variant::Integer(int(&a, i, 0)?));
                }
                Ok(Variant::Void)
            }),
            ("setBounds", |rt, t, a| {
                let h = this_of(rt, t, "VideoOverlay.setBounds")?;
                for (i, k) in ["left", "top", "width", "height"].iter().enumerate() {
                    rt.set_object_member(h, *k, Variant::Integer(int(&a, i, 0)?));
                }
                Ok(Variant::Void)
            }),
        ],
    );
    rt.register_object_native_property(
        c, "numberOfAudioStream",
        |rt, t| {
            let h = this_of(rt, t, "VideoOverlay")?;
            Ok(Variant::Integer(stream_count(rt, h)? as i64))
        }, read_only,
    );
    rt.register_object_native_property(
        c, "enabledAudioStream",
        |rt, t| {
            let h = this_of(rt, t, "VideoOverlay")?;
            let n = stream_count(rt, h)?;
            Ok(Variant::Integer(if n > 0 { overlay(rt, h, "VideoOverlay")?.selected as i64 } else { -1 }))
        },
        |rt, t, v| {
            let h = this_of(rt, t, "VideoOverlay")?;
            select_audio(rt, h, v.to_integer()?)
        },
    );
    // Frame positioning is a shared media seek; reads give the presented
    // picture index (updated once per frame by `observe`).
    rt.register_object_native_property(
        c,
        "frame",
        |rt, t| {
            let h = this_of(rt, t, "VideoOverlay.frame")?;
            Ok(rt.object_member(h, "__frame"))
        },
        |rt, t, v| {
            let h = this_of(rt, t, "VideoOverlay.frame")?;
            seek_frame(rt, h, v.to_integer()?)
        },
    );
    rt.register_object_native_property(
        c,
        "status",
        |rt, t| {
            let h = this_of(rt, t, "VideoOverlay.status")?;
            Ok(Variant::String(
                rt.host()
                    .videos
                    .overlays
                    .get(&h.0)
                    .map_or("unload", |o| o.status.name())
                    .into(),
            ))
        },
        read_only,
    );
}

fn member_int(rt: &Rt, h: ObjectHandle, name: &str) -> i64 {
    rt.object_member(h, name).to_integer().unwrap_or(0)
}

/// Paint the media texture where the native mode puts it.
fn present(rt: &mut Rt, h: ObjectHandle) -> anyhow::Result<()> {
    let Some(o) = rt.host().videos.overlays.get(&h.0) else {
        return Ok(());
    };
    let (texture, media, playing) = (o.texture.clone(), o.media, active(o));
    let mode = member_int(rt, h, "mode");
    if mode == 1 {
        // vomLayer: frames go into layer1/layer2 at their image size.
        let Some(texture) = texture.filter(|_| playing) else {
            return Ok(());
        };
        for name in ["layer1", "layer2"] {
            let Some(layer) = object_arg(&rt.object_member(h, name)) else {
                continue;
            };
            let Ok(l) = rt.host().layer(layer) else {
                continue;
            };
            let (slot, w, height) = (l.slot, l.image_width.max(1), l.image_height.max(1));
            rt.host_mut().canvas_op(json!({"op":"set","id":slot,"layer":{"id":0,"rect":[0,0,w,height],"paint":{"kind":"image","asset":texture}}}));
            if let Ok(l) = rt.host_mut().layer_mut(layer) {
                l.blank = false;
                l.dirty = true;
            }
        }
        return Ok(());
    }
    let id = OVERLAY_LAYER + media;
    let visible = playing && rt.object_member(h, "visible").is_truthy();
    match texture.filter(|_| visible) {
        Some(texture) => {
            let [cw, ch] = rt.host().canvas.map(i64::from);
            let (w, height) = match (member_int(rt, h, "width"), member_int(rt, h, "height")) {
                (w, height) if w > 0 && height > 0 => (w, height),
                _ => (cw, ch),
            };
            let (x, y) = (member_int(rt, h, "left"), member_int(rt, h, "top"));
            rt.host_mut().layer_op(json!({"op":"put","layer":{"id":id,"rect":[x,y,w,height],"order":[1_000_000,0],"paint":{"kind":"image","asset":texture}}}));
            overlay(rt, h, "VideoOverlay").map_err(|e| anyhow::anyhow!("{e}"))?.shown = true;
        }
        None => {
            let o = overlay(rt, h, "VideoOverlay").map_err(|e| anyhow::anyhow!("{e}"))?;
            if o.shown {
                o.shown = false;
                rt.host_mut().layer_op(json!({"op":"remove","id":id}));
            }
        }
    }
    Ok(())
}

/// Execute queued requests against the shared media service.
pub fn drive(rt: &mut Rt, host: &mut dyn HostServices, client: ClientId) -> anyhow::Result<()> {
    while let Some(request) = rt.host_mut().videos.requests.pop_front() {
        match request {
            Request::Play(id) => {
                let h = ObjectHandle(id);
                let Some(o) = rt.host().videos.overlays.get(&id) else {
                    continue;
                };
                let (media, asset, selected) = (o.media, o.asset.clone(), o.selected);
                let Some(asset) = asset else { continue };
                let looping = rt.object_member(h, "loop").is_truthy();
                let gain = (member_int(rt, h, "volume") as f32 / 100_000.).clamp(0., 1.);
                let mode = member_int(rt, h, "mode");
                rt.host_mut().log.push(format!("VideoOverlay play {asset} media={media} mode={mode}"));
                #[cfg(all(feature="flash",not(target_arch="wasm32")))]
                if swf(&asset) {
                    let path=crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset,&asset)?;
                    let session=crysirror_flash::InlineSwf::start(host.storage(client)?,path,true)?;
                    let start=member_int(rt,h,"__frame");
                    rt.host_mut().flash.start_overlay(h,session,looping,gain,start)?;
                    continue;
                }
                let texture = host.media_request(
                    client,
                    MediaRequest::Play {
                        id: media,
                        asset,
                        looping,
                        audio: true,
                        gain,
                    },
                )?;
                if let Some(o) = rt.host_mut().videos.overlays.get_mut(&id) {
                    o.texture = Some(texture.relative().to_owned());
                }
                if selected != 0 {
                    host.media_request(client, MediaRequest::SelectAudioStream { id: media, stream: selected as u32 })?;
                }
                // A frame set while stopped is where playback starts.
                let start = member_int(rt, h, "__frame");
                if start > 0 {
                    rt.host_mut().videos.requests.push_front(Request::Seek(id, start));
                }
                present(rt, h)?;
            }
            Request::Pause(id) | Request::Resume(id) => {
                #[cfg(all(feature="flash",not(target_arch="wasm32")))]
                if rt.host_mut().flash.transport(ObjectHandle(id), None, Some(matches!(request, Request::Resume(_))))? { continue; }
                let Some(media) = rt.host().videos.overlays.get(&id).map(|o| o.media) else {
                    continue;
                };
                let request = if matches!(request, Request::Pause(_)) {
                    MediaRequest::Pause { id: media }
                } else {
                    MediaRequest::Resume { id: media }
                };
                host.media_request(client, request)?;
            }
            Request::Audio(id, stream) => {
                if let Some(o) = rt.host().videos.overlays.get(&id) {
                    host.media_request(client, MediaRequest::SelectAudioStream { id: o.media, stream })?;
                }
            }
            Request::Seek(id, frame) => {
                #[cfg(all(feature="flash",not(target_arch="wasm32")))]
                if rt.host_mut().flash.transport(ObjectHandle(id), Some(frame), None)? { continue; }
                let Some(media) = rt.host().videos.overlays.get(&id).map(|o| o.media) else {
                    continue;
                };
                // Before the decoder reports its picture duration only the
                // first picture has a known position.
                let frame_ms = host.media_info(client, media).map(|i| i.frame_ms).unwrap_or(0);
                if frame > 0 && frame_ms == 0 {
                    rt.host_mut().videos.requests.push_back(Request::Seek(id, frame));
                    break;
                }
                let position_ms = u64::try_from(frame).unwrap_or(0).saturating_mul(frame_ms);
                host.media_request(client, MediaRequest::Seek { id: media, position_ms })?;
            }
            Request::Stop(id) => {
                #[cfg(all(feature="flash",not(target_arch="wasm32")))]
                if rt.host().flash.is_overlay(ObjectHandle(id)) {
                    let state=rt.host_mut();
                    state.flash.invalidate(ObjectHandle(id),&mut state.retired_images);
                    if let Some(o)=state.videos.overlays.get_mut(&id){o.texture=None;}
                    present(rt,ObjectHandle(id))?;
                    continue;
                }
                let Some(media) = rt.host().videos.overlays.get(&id).map(|o| o.media) else {
                    continue;
                };
                rt.host_mut().log.push(format!("VideoOverlay stop media={media}"));
                // A video that already ended may have been released by the
                // media service; stopping it is then a no-op.
                match host.media_request(client, MediaRequest::Stop { id: media }) {
                    Ok(_) | Err(crysirror_core::Error::NotFound) => {}
                    Err(e) if e.to_string().contains("media handle not found") => {}
                    Err(e) => return Err(e.into()),
                }
                if let Some(o) = rt.host_mut().videos.overlays.get_mut(&id) {
                    o.texture = None;
                }
                present(rt, ObjectHandle(id))?;
            }
        }
    }
    Ok(())
}

/// Once per frame: playback that ended or failed becomes `"stop"`, and
/// overlay geometry/visibility follows the script's members.
pub fn observe(rt: &mut Rt, host: &mut dyn HostServices, client: ClientId) -> anyhow::Result<()> {
    let playing: Vec<(usize, u32)> = rt
        .host()
        .videos
        .overlays
        .iter()
        .filter(|(_, o)| active(o) && (o.texture.is_some() || o.asset.as_deref().is_some_and(swf)))
        .map(|(id, o)| (*id, o.media))
        .collect();
    for (id, media) in playing {
        let h = ObjectHandle(id);
        #[cfg(all(feature="flash",not(target_arch="wasm32")))]
        if rt.host().flash.is_overlay(h) {
            let visible=rt.object_member(h,"visible").is_truthy() && member_int(rt,h,"mode")!=1;
            let input=visible.then_some(rt.host().input);
            let mut rect=["left","top","width","height"].map(|key|member_int(rt,h,key));
            if rect[2]<=0 || rect[3]<=0 { rect[2..].copy_from_slice(&rt.host().canvas.map(i64::from)); }
            let gain=(member_int(rt,h,"volume") as f32/100_000.).clamp(0.,1.);
            let looping=rt.object_member(h,"loop").is_truthy();
            // FireCallbackCommand: always delivered synchronously.
            for (command,arg) in rt.host_mut().flash.take_commands(h) {
                rt.call_object_method(h,"onCallbackCommand",vec![Variant::String(command),Variant::String(arg)])
                    .map_err(|e|anyhow::anyhow!("{e}"))?;
            }
            if let Some((texture,frame,ended))=rt.host_mut().flash.observe_overlay(h,input,rect,gain,looping)? {
                let o=rt.host_mut().videos.overlays.get_mut(&id).unwrap();
                o.texture=Some(texture);
                let stop=ended && o.status==Status::Play;
                rt.set_object_member(h,"__frame",Variant::Integer(frame));
                present(rt,h)?;
                if stop {
                    rt.host_mut().videos.requests.push_back(Request::Stop(id));
                    set_status_async(rt,h,Status::Stop).map_err(|e|anyhow::anyhow!("{e}"))?;
                }
            }
            continue;
        }
        let info = host.media_info(client, media).ok();
        if let Some(info) = info.filter(|i| i.frame_ms > 0 && i.published_frames > 0) {
            let frame = (info.position_ms / info.frame_ms) as i64;
            let end = member_int(rt, h, "segmentLoopEndFrame");
            if !info.paused && matches!(info.phase, MediaPhase::Playing | MediaPhase::Ended)
                && end > 0 && frame >= end
            {
                let start = member_int(rt, h, "segmentLoopStartFrame").max(0);
                host.media_request(client, MediaRequest::Seek {
                    id: media, position_ms: (start as u64).saturating_mul(info.frame_ms),
                })?;
                rt.set_object_member(h, "__frame", Variant::Integer(start));
                post(rt, h, None, Some(3)).map_err(|e| anyhow::anyhow!("{e}"))?;
                continue;
            }
            rt.set_object_member(h, "__frame", Variant::Integer(frame));
        }
        let phase = info.map(|i| i.phase);
        match phase {
            Some(MediaPhase::Loading | MediaPhase::Playing) => present(rt, h)?,
            Some(MediaPhase::Failed) => {
                rt.host_mut().log.push("VideoOverlay: shared media decoding failed".into());
                rt.host_mut().videos.requests.push_back(Request::Stop(id));
                set_status_async(rt, h, Status::Stop).map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            other => {
                rt.host_mut().log.push(format!("VideoOverlay media={media} ended: {other:?}"));
                rt.host_mut().videos.requests.push_back(Request::Stop(id));
                set_status_async(rt, h, Status::Stop).map_err(|e| anyhow::anyhow!("{e}"))?;
            }
        }
    }
    Ok(())
}
