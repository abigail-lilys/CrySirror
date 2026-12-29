// SPDX-License-Identifier: MPL-2.0
//! FlashPlayer (krkr2_extra_plugin a2b1f666, flashPlayer/main.cpp).
//! The TJS owner drives one shared embedded Ruffle worker per movie.
use crate::natives::{Rt, object_arg, this_of};
use crysirror_core::{
    image_processing::{ImageInput, ImageResource, RgbaImage},
    path::{Mount, VfsPath},
    service::{HostServices, InputFrame, buttons},
    state::ClientId,
};
use crysirror_flash::InlineSwf;
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use serde_json::json;
use std::{collections::BTreeMap, sync::Arc};

mod gameswf;
mod controls;
pub(crate) use gameswf::install as install_gameswf;

#[derive(Default)]
pub(crate) struct State {
    players: BTreeMap<usize, Player>,
}
struct Player {
    size: [u32; 2],
    controls: controls::State,
    source: String,
    path: Option<VfsPath>,
    session: Option<InlineSwf>,
    frame: Option<(String, Arc<RgbaImage>)>,
    last: Option<u64>,
    playing: bool,
    input: InputFrame,
    notify: bool,
    dirty: bool,
    refresh: bool,
    looping: bool,
    overlay_gain: Option<f32>,
    /// FSCommands of an overlay movie not yet delivered as
    /// `onCallbackCommand` (krflash `TFlashContainerForm::FlashFSCommand`).
    commands: std::collections::VecDeque<(String, String)>,
    /// A gameswf `SWFMovie`: the script owns the clock (see `gameswf`).
    script: Option<gameswf::Clock>,
}
impl Player {
    fn new(size: [u32; 2]) -> Self {
        Self {
            size,
            controls: Default::default(),
            source: String::new(),
            path: None,
            session: None,
            frame: None,
            last: None,
            playing: true,
            input: InputFrame::default(),
            notify: false,
            dirty: false,
            refresh: false,
            looping: true,
            overlay_gain: None,
            commands: Default::default(),
            script: None,
        }
    }
    fn control(&mut self, frame: Option<u16>, play: bool) {
        self.playing = play;
        self.refresh = true;
        if let Some(session) = &mut self.session {
            session.control(frame, play);
        }
    }
}
impl State {
    // krkr2 dec49af97e174d31059c3ccd7efc700ba3c6b788,
    // kirikiri2/trunk/kirikiri2/src/core/visual/win32/krflash/krflashmain.cpp
    // exports only GetVideoOverlayObject and GetAPIVersion: the owner is a
    // VideoOverlay, not a second FlashPlayer TJS class. FSCommands reach the
    // overlay's onCallbackCommand (WM_CALLBACKCMD, VideoOvlImpl.cpp).
    pub(crate) fn start_overlay(
        &mut self,
        h: H,
        session: InlineSwf,
        looping: bool,
        gain: f32,
        start: i64,
    ) -> anyhow::Result<()> {
        let mut p = Player::new([1, 1]);
        p.session = Some(session);
        p.overlay_gain = Some(gain);
        p.looping = looping;
        if start > 0 {
            p.control(Some(timeline_frame(start)?), true);
        }
        self.players.insert(h.0, p);
        Ok(())
    }
    pub(crate) fn transport(
        &mut self,
        h: H,
        frame: Option<i64>,
        play: Option<bool>,
    ) -> anyhow::Result<bool> {
        let Some(p) = self
            .players
            .get_mut(&h.0)
            .filter(|p| p.overlay_gain.is_some())
        else {
            return Ok(false);
        };
        p.control(
            frame.map(timeline_frame).transpose()?,
            play.unwrap_or(p.playing),
        );
        Ok(true)
    }
    pub(crate) fn is_overlay(&self, h: H) -> bool {
        self.players
            .get(&h.0)
            .is_some_and(|p| p.overlay_gain.is_some())
    }
    pub(crate) fn observe_overlay(
        &mut self,
        h: H,
        input: Option<InputFrame>,
        rect: [i64; 4],
        gain: f32,
        looping: bool,
    ) -> anyhow::Result<Option<(String, i64, bool)>> {
        let Some(p) = self.players.get_mut(&h.0) else {
            return Ok(None);
        };
        p.overlay_gain = Some(gain);
        p.looping = looping;
        let (Some((name, _)), Some(session)) = (&p.frame, &mut p.session) else {
            return Ok(None);
        };
        let [x, y, w, height] = rect;
        let scale = |v: i32, start: i64, len: i64, n: u32| {
            ((i128::from(v) - i128::from(start)) * i128::from(n) / i128::from(len.max(1)))
                .clamp(i32::MIN as i128, i32::MAX as i128) as i32
        };
        let mut next = input.unwrap_or_default();
        next.pointer_x = scale(next.pointer_x, x, w, p.size[0]);
        next.pointer_y = scale(next.pointer_y, y, height, p.size[1]);
        if input.is_none()
            || next.pointer_x < 0
            || next.pointer_y < 0
            || next.pointer_x as u32 >= p.size[0]
            || next.pointer_y as u32 >= p.size[1]
        {
            next = InputFrame {
                pointer_x: -1,
                pointer_y: -1,
                ..Default::default()
            };
        }
        if next != p.input || next.buttons_pressed != 0 {
            session.input(next)?;
            p.input = next;
            p.refresh = true;
        }
        let pos = session.position.frame;
        Ok(Some((
            name.clone(),
            i64::from(pos.saturating_sub(1)),
            !looping && !p.playing && session.total_frames() == Some(pos),
        )))
    }
    /// FSCommands an overlay movie issued since the last call, in order.
    pub(crate) fn take_commands(&mut self, h: H) -> Vec<(String, String)> {
        self.players.get_mut(&h.0).map(|p| p.commands.drain(..).collect()).unwrap_or_default()
    }
    pub(crate) fn roots(&self, out: &mut Vec<H>) {
        out.extend(
            self.players
                .iter()
                .filter(|(_, p)| p.path.is_some() && p.frame.is_none())
                .map(|(&id, _)| H(id)),
        );
    }
    pub(crate) fn invalidate(&mut self, h: H, retired: &mut Vec<String>) {
        if let Some((name, _)) = self.players.remove(&h.0).and_then(|p| p.frame) {
            retired.push(name);
        }
    }
    pub(crate) fn updates(&mut self) -> Vec<H> {
        self.players
            .iter_mut()
            .filter_map(|(&id, p)| std::mem::take(&mut p.notify).then_some(H(id)))
            .collect()
    }
}
fn timeline_frame(frame: i64) -> anyhow::Result<u16> {
    Ok(u16::try_from(frame)?
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("SWF frame outside timeline"))?)
}
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}
fn player(rt: &mut Rt, t: Option<H>) -> Result<&mut Player> {
    let h = this_of(rt, t, "FlashPlayer")?;
    rt.host_mut()
        .flash
        .players
        .get_mut(&h.0)
        .ok_or_else(|| err("FlashPlayer invalidated"))
}
fn size(a: &[V]) -> Result<[u32; 2]> {
    let [w, h, ..] = a else {
        return Err(TjsError::bad_param_count());
    };
    let size = [
        u32::try_from(w.to_integer()?).map_err(err)?,
        u32::try_from(h.to_integer()?).map_err(err)?,
    ];
    crysirror_image::rgba_len(size[0], size[1]).map_err(err)?;
    Ok(size)
}
fn open(rt: &mut Rt, t: Option<H>, source: String) -> Result<V> {
    let target = player(rt, t)?.size;
    let settings = player(rt,t)?.controls.settings.clone();
    if source.is_empty() {
        if let Some((old, _)) = player(rt, t)?.frame.take() {
            rt.host_mut().retired_images.push(old);
        }
        *player(rt, t)? = Player::new(target);
        player(rt,t)?.controls.settings=settings;
        return Ok(V::Integer(1));
    }
    if !rt.host().can_suspend {
        return Err(err("FlashPlayer.initMovie needs a resumable script"));
    }
    let Some(name) = rt.host().storage()?.resolve(&source) else {
        return Ok(V::Integer(0));
    };
    let path = VfsPath::new(Mount::Asset, &name).map_err(err)?;
    if !name.to_ascii_lowercase().ends_with(".swf") {
        return Ok(V::Integer(0));
    }
    if let Some((old, _)) = player(rt, t)?.frame.take() {
        rt.host_mut().retired_images.push(old);
    }
    *player(rt, t)? = Player {
        path: Some(path),
        controls: controls::State{settings,..Default::default()},
        source,
        ..Player::new(target)
    };
    rt.request_suspend();
    Ok(V::Integer(1))
}
pub(crate) fn poll(rt: &mut Rt, host: &mut dyn HostServices, id: ClientId) -> anyhow::Result<bool> {
    let mut ready = true;
    let mut resume = None;
    let mut reply = None;
    let now = host.now_ms();
    let state = rt.host_mut();
    for p in state.flash.players.values_mut() {
        if p.session.is_none() {
            let Some(path) = &p.path else { continue };
            p.session = Some(if p.script.is_some() {
                InlineSwf::start_with(host.storage(id)?, path.clone(), gameswf::OPTIONS)?
            } else {
                if p.overlay_gain.is_some() {
                    InlineSwf::start(host.storage(id)?, path.clone(), p.playing)?
                } else {
                    InlineSwf::start_controlled(host.storage(id)?,path.clone(),p.controls.settings.clone())?
                }
            });
        }
        let session = p.session.as_mut().unwrap();
        if let Some(mut f) = session.poll()? {
            if p.overlay_gain.is_some() {
                anyhow::ensure!(p.commands.len() + f.commands.len() <= 1024, "Flash FSCommand queue limit");
                p.commands.extend(std::mem::take(&mut f.commands));
            }
            if let Some(gain) = p.overlay_gain {
                p.size = f.size;
                for sample in f.pcm.iter_mut().flatten() {
                    *sample *= gain;
                }
            }
            if p.script.is_some() {
                // The plug-in registers no gameswf sound handler.
                p.size = f.size;
                f.pcm.clear();
            }
            if !f.pcm.is_empty() {
                host.submit_pcm(id, InlineSwf::SAMPLE_RATE, &f.pcm)?;
            }
            p.controls.stage=f.size;
            let rgba = if let Some(view)=p.controls.view {
                crysirror_image::overlap_resample::sample_view(&crysirror_image::ImageSurface {
                    width:f.size[0],height:f.size[1],rgba:f.rgba,
                },p.size,view)?.rgba
            } else if f.size == p.size {
                f.rgba
            } else {
                crysirror_image::overlap_resample::stepped_nearest(
                    &crysirror_image::ImageSurface {
                        width: f.size[0],
                        height: f.size[1],
                        rgba: f.rgba,
                    },
                    p.size,
                )?
                .rgba
            };
            let image = Arc::new(RgbaImage::new(id, p.size, rgba.into())?);
            let asset = host.publish_image_resource(
                id,
                0x7f00_0000u32.wrapping_add(state.client),
                image.clone(),
            )?;
            let name = asset.path.relative().to_owned();
            if let Some((previous, _)) = p.frame.replace((name, image)) {
                state.retired_images.push(previous);
            }
            p.notify = p.overlay_gain.is_none() && p.script.is_none();
            p.dirty = true;
            if !p.refresh {
                p.playing = session.position.playing;
                if !p.looping && session.total_frames() == Some(session.position.frame) {
                    p.playing = false;
                    session.control(None, false);
                }
            }
        }
        if let Some(clock) = &mut p.script {
            if !session.busy() && (p.frame.is_none() || p.refresh || clock.frames > 0) {
                let n = clock.frames.min(64);
                if session.tick_frames(n)? {
                    clock.frames -= n;
                    p.refresh = false;
                }
            }
            let settled = p.frame.is_some() && !session.busy() && !p.refresh && clock.frames == 0;
            if let Some(wait) = clock.wait {
                if settled {
                    clock.wait = None;
                    resume = clock.finish(wait, session);
                } else {
                    ready = false;
                }
            }
            continue;
        }
        if let Some(kind) = p.controls.wait {
            match session.poll_command() {
                Ok(None) => { ready = false; continue; }
                Ok(Some(v)) => {
                    p.controls.wait = None;
                    p.refresh = true;
                    if let controls::Return::Level(level, loaded) = kind {
                        if loaded {
                            p.controls.levels.insert(level);
                        } else {
                            p.controls.levels.remove(&level);
                        }
                        // A preceding frame can still be in flight. Resume only
                        // after a new capture with the modified display list.
                        p.controls.awaiting_composite = true;
                    } else {
                        reply = Some((kind, v));
                    }
                }
                Err(error) => {
                    p.controls.wait = None;
                    p.controls.error = error.to_string();
                    resume = Some(V::Void);
                }
            }
        }
        if p.controls.awaiting_composite {
            if session.busy() || p.refresh {
                if !session.busy() && session.tick_frames(0)? {
                    p.refresh = false;
                }
                ready = false;
                continue;
            }
            p.controls.awaiting_composite = false;
            resume = Some(V::Void);
        }
        let dt = p.last.map_or(0, |ms| now.saturating_sub(ms));
        let running = p.playing || !p.controls.levels.is_empty();
        if (p.frame.is_none() || p.refresh || (running && dt > 0)) && session.tick(dt)? {
            p.last = Some(now);
            p.refresh = false;
        }
        ready &= p.overlay_gain.is_some() || p.frame.is_some();
    }
    if let Some((kind,v))=reply { resume=Some(controls::decode(rt,kind,v).map_err(|e|anyhow::anyhow!("{e}"))?); }
    if let Some(v) = resume {
        rt.set_resume_value(v);
    }
    Ok(ready)
}
fn draw(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let h = a
        .first()
        .and_then(object_arg)
        .ok_or_else(TjsError::bad_param_count)?;
    let p = player(rt, t)?;
    if a.get(1).is_some_and(V::is_truthy) && !p.dirty {
        return Ok(V::Void);
    }
    let (asset, image) = p
        .frame
        .clone()
        .ok_or_else(|| err("FlashPlayer has no frame"))?;
    p.dirty = false;
    let [w, height] = image.size();
    let l = rt.host_mut().layer_mut(h)?;
    let slot = l.slot;
    l.blank = false;
    l.full_alpha = None;
    l.image_modified = true;
    l.dirty = true;
    rt.host_mut().canvas_op(json!({"op":"set","id":slot,"layer":{"id":0,"rect":[0,0,w,height],"paint":{"kind":"image","asset":asset}}}));
    // Canvas mutations invalidate the cached source. Restore the exact frame after enqueueing.
    let l = rt.host_mut().layer_mut(h)?;
    l.image_source = ([l.image_width, l.image_height] == [i64::from(w), i64::from(height)])
        .then_some(ImageInput::Resource(image));
    Ok(V::Void)
}
fn frame(p: &Player) -> i64 {
    p.session
        .as_ref()
        .map_or(0, |s| i64::from(s.position.frame.saturating_sub(1)))
}
fn total(p: &Player) -> i64 {
    i64::from(
        p.session
            .as_ref()
            .and_then(InlineSwf::total_frames)
            .unwrap_or(0),
    )
}
fn seek(p: &mut Player, n: i64) -> Result<()> {
    if n < 0 || n >= total(p) {
        return Err(err("Flash frame out of range"));
    }
    p.control(Some(n as u16 + 1), false);
    Ok(())
}
fn members(rt: &mut Rt, h: H) {
    controls::install(rt,h);
    rt.register_object_native(h, "draw", draw);
    for name in [
        "clearMovie",
        "initMovie",
        "setSize",
        "hitTest",
        "play",
        "stop",
        "stopPlay",
        "isPlaying",
        "rewind",
        "back",
        "forward",
        "gotoFrame",
        "getFrameLoaded",
        "doMouseMove",
        "doMouseDown",
        "doMouseUp",
        "doKeyDown",
        "doKeyUp",
    ] {
        rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| {
            let arg = |n: usize| a.get(n).ok_or_else(TjsError::bad_param_count)?.to_integer();
            if name == "initMovie" {
                return open(
                    rt,
                    t,
                    a.first()
                        .ok_or_else(TjsError::bad_param_count)?
                        .to_tjs_string()?,
                );
            }
            if name == "clearMovie" {
                return open(rt, t, String::new());
            }
            let p = player(rt, t)?;
            match name {
                "setSize" => {
                    p.size = size(&a)?;
                    p.refresh = true;
                }
                "isPlaying" => return Ok(V::Integer((p.playing && p.frame.is_some()).into())),
                "play" | "stop" | "stopPlay" => p.control(None, name == "play"),
                "rewind" => seek(p, 0)?,
                "gotoFrame" => seek(p, arg(0)?)?,
                "back" => seek(p, (frame(p) - 1).max(0))?,
                "forward" => seek(p, (frame(p) + 1).min(total(p) - 1))?,
                "getFrameLoaded" => return Ok(V::Integer((0..total(p)).contains(&arg(0)?).into())),
                "hitTest" => {
                    let (x, y) = (arg(0)?, arg(1)?);
                    let hit = p.frame.as_ref().is_some_and(|(_, im)| {
                        let [w, h] = im.size();
                        (0..i64::from(w)).contains(&x)
                            && (0..i64::from(h)).contains(&y)
                            && im.rgba()[((y * i64::from(w) + x) * 4 + 3) as usize] != 0
                    });
                    return Ok(V::Integer(hit.into()));
                }
                "doKeyDown" | "doKeyUp" => {
                    let vk = arg(0)?;
                    let Some(session) = &mut p.session else { return Ok(V::Integer(0)) };
                    let sent = session.virtual_key(vk, name == "doKeyDown").map_err(err)?;
                    p.refresh |= sent;
                    return Ok(V::Integer(sent.into()));
                }
                _ => {
                    p.input.pointer_x = arg(0)? as i32;
                    p.input.pointer_y = arg(1)? as i32;
                    let mask = if name == "doMouseMove" {
                        0
                    } else {
                        match arg(2)? {
                            0 => buttons::MOUSE_LEFT,
                            1 => buttons::MOUSE_RIGHT,
                            2 => buttons::MOUSE_MIDDLE,
                            _ => return Err(err("unknown mouse button")),
                        }
                    };
                    if name.ends_with("Down") {
                        p.input.buttons_down |= mask;
                    } else {
                        p.input.buttons_down &= !mask;
                    }
                    if let Some(s) = &mut p.session {
                        s.input(p.input).map_err(err)?;
                        p.refresh = true;
                    }
                }
            }
            Ok(V::Void)
        });
    }
    for name in [
        "readyState",
        "playing",
        "loop",
        "movie",
        "totalFrames",
        "frameNum",
        "currentFrame",
        "percentLoaded",
    ] {
        rt.register_object_native_property(
            h,
            name,
            move |rt, t| {
                let p = player(rt, t)?;
                Ok(match name {
                    "movie" => V::String(p.source.clone()),
                    "playing" => V::Integer((p.playing && p.frame.is_some()).into()),
                    "loop" => V::Integer(p.looping.into()),
                    "totalFrames" => V::Integer(total(p)),
                    "frameNum" | "currentFrame" => V::Integer(frame(p)),
                    "percentLoaded" => V::Integer(if p.frame.is_some() { 100 } else { 0 }),
                    _ => V::Integer(if p.frame.is_some() {
                        4
                    } else if p.path.is_some() {
                        1
                    } else {
                        0
                    }),
                })
            },
            move |rt, t, v| {
                match name {
                    "movie" => {
                        open(rt, t, v.to_tjs_string()?)?;
                    }
                    "playing" => player(rt, t)?.control(None, v.is_truthy()),
                    "loop" => player(rt, t)?.looping = v.is_truthy(),
                    "frameNum" => seek(player(rt, t)?, v.to_integer()?)?,
                    _ => return Err(err(format!("FlashPlayer.{name} read-only"))),
                }
                Ok(())
            },
        );
    }
}
pub(crate) fn install(rt: &mut Rt) {
    let class = rt.alloc_native_constructor(|rt: &mut Rt, t: Option<H>, a: Vec<V>| {
        if rt.host().flash.players.len() >= 8 {
            return Err(err("Flash player budget"));
        }
        let size = size(&a)?;
        let h = t
            .map(|x| rt.bound_this(x).unwrap_or(x))
            .filter(|x| *x != rt.global_handle())
            .unwrap_or_else(|| rt.alloc_ordinary_object());
        rt.add_object_class_info(h, "FlashPlayer");
        rt.host_mut().flash.players.insert(h.0, Player::new(size));
        members(rt, h);
        Ok(V::Object(h))
    });
    rt.add_object_class_info(class, "FlashPlayer");
    rt.set_global_member("FlashPlayer", V::Object(class));
}
