// SPDX-License-Identifier: MPL-2.0
//! gameswf.dll: `SWFMovie` and `Layer.drawSWF` (krkr2_extra_plugin
//! a2b1f666e2729f44541ff9512094dbb50c033640, gameswf/{gameswf,SWFMovie,
//! layerExSWF,cairoHandler}.cpp) on the shared Ruffle worker.
//!
//! The plug-in drives tu-testbed gameswf (movie_interface; clock rules from
//! gameswf_impl.cpp at e3f0d8fcc9dcde9787fb6da762c7ad17ebcaea0d): the movie
//! advances only when the script calls `update(ms)`, at most one frame per
//! call, with the remainder kept modulo the frame time. Frame numbers are
//! 0-based; `goto_frame` clamps to the timeline and stops; `restart` plays
//! from frame 0. No sound handler is registered, so the movie is silent.
//! `drawSWF` composites over the layer at a uniform scale anchored at the
//! origin, without the stage background (cairoHandler `begin_display`).
use super::{Player, State};
use crate::natives::{Rt, object_arg, this_of};
use crysirror_core::{image_processing::ImageResource, service::buttons};
use crysirror_flash::{InlineOptions, InlineSwf};
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use serde_json::json;

pub(super) const OPTIONS: InlineOptions =
    InlineOptions { autoplay: true, transparent: true, timeline_transport: true };

#[derive(Clone, Copy, Debug)]
pub(super) enum Wait {
    Load,
    Update,
    Transport,
}

/// The script-owned clock of one movie.
pub(super) struct Clock {
    /// sprite_instance::m_time_remainder, in seconds.
    remainder: f32,
    /// Whole frames decided by `update` and not yet sent to the worker.
    pub(super) frames: u32,
    /// SWFMovie::lastFrame.
    last: i64,
    /// The suspended native call waiting for the worker to settle.
    pub(super) wait: Option<Wait>,
}
impl Clock {
    /// The native result of `wait`, now that the worker is settled.
    pub(super) fn finish(&mut self, wait: Wait, session: &InlineSwf) -> Option<V> {
        match wait {
            Wait::Update => {
                let frame = current(session);
                let changed = frame != self.last;
                self.last = frame;
                Some(V::Integer(changed.into()))
            }
            Wait::Load | Wait::Transport => None,
        }
    }
}

/// movie_interface::get_current_frame (0-based).
fn current(s: &InlineSwf) -> i64 {
    i64::from(s.position.frame.saturating_sub(1))
}
fn err(e: impl std::fmt::Display) -> TjsError {
    TjsError::runtime(e.to_string())
}
fn movie_of(state: &mut State, h: H) -> Result<&mut Player> {
    state
        .players
        .get_mut(&h.0)
        .filter(|p| p.script.is_some())
        .ok_or_else(|| err("use SWFMovie class Object"))
}
fn movie(rt: &mut Rt, t: Option<H>) -> Result<&mut Player> {
    let h = this_of(rt, t, "SWFMovie")?;
    movie_of(&mut rt.host_mut().flash, h)
}
fn clock(p: &mut Player) -> &mut Clock {
    p.script.as_mut().expect("SWFMovie clock")
}
/// Suspend until the worker reflects the change, where the caller can wait.
fn settle(rt: &mut Rt, t: Option<H>, wait: Wait) -> Result<()> {
    if rt.host().can_suspend {
        clock(movie(rt, t)?).wait = Some(wait);
        rt.request_suspend();
    }
    Ok(())
}

fn load(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let name = a.first().ok_or_else(TjsError::bad_param_count)?.to_tjs_string()?;
    movie(rt, t)?;
    // swfload: TVPGetLocalName throws for archive members.
    if name.contains('>') {
        return Err(err(format!("cannot convert storage name {name} to a local file name")));
    }
    let Some(resolved) = rt.host().storage()?.resolve(&name) else {
        // SWFMovie::load: get_movie_info fails, error_log, the movie is kept.
        rt.host_mut().push_log(format!("error: cannot read movie information of {name}"));
        return Ok(V::Void);
    };
    if !resolved.to_ascii_lowercase().ends_with(".swf") {
        return Err(err(format!("SWFMovie.load needs a .swf movie: {name}")));
    }
    if !rt.host().can_suspend {
        return Err(err("SWFMovie.load needs a resumable script"));
    }
    let path = crysirror_core::path::VfsPath::new(crysirror_core::path::Mount::Asset, &resolved).map_err(err)?;
    let p = movie(rt, t)?;
    let old = p.frame.take();
    *p = Player {
        path: Some(path),
        source: name,
        script: Some(Clock { remainder: 0.0, frames: 0, last: -1, wait: Some(Wait::Load) }),
        ..Player::new([1, 1])
    };
    if let Some((old, _)) = old {
        rt.host_mut().retired_images.push(old);
    }
    rt.request_suspend();
    Ok(V::Void)
}

fn update(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let advance = a.first().ok_or_else(TjsError::bad_param_count)?.to_integer()?;
    let can_suspend = rt.host().can_suspend;
    let p = movie(rt, t)?;
    let Some(session) = &p.session else {
        return Ok(V::Integer(0));
    };
    let rate = session.frame_rate().ok_or_else(|| err("SWFMovie is still loading"))?;
    let frame = current(session);
    if advance > 0 {
        // movie_root::advance(advance / 1000.0f) -> sprite_instance::advance.
        let frame_time = 1.0f32 / rate as f32;
        let c = clock(p);
        c.remainder += advance as f32 / 1000.0;
        if c.remainder >= frame_time {
            c.remainder -= frame_time;
            c.frames += 1;
        }
        c.remainder %= frame_time;
    }
    // Mouse state and frame events are processed on every advance.
    p.refresh = true;
    if can_suspend {
        settle(rt, t, Wait::Update)?;
        return Ok(V::Void);
    }
    // Without a resumable caller, report what the worker last presented.
    let c = clock(p);
    let changed = frame != c.last;
    c.last = frame;
    Ok(V::Integer(changed.into()))
}

fn transport(rt: &mut Rt, t: Option<H>, name: &str, a: &[V]) -> Result<V> {
    let p = movie(rt, t)?;
    let Some(session) = &p.session else {
        return Ok(V::Void);
    };
    let last = i64::from(session.total_frames().unwrap_or(1).saturating_sub(1));
    let target = match name {
        "play" | "stop" => {
            // set_play_state only when the state changes.
            if p.playing != (name == "play") {
                p.control(None, name == "play");
            }
            return Ok(V::Void);
        }
        "restart" => {
            p.control(Some(1), true);
            return settle(rt, t, Wait::Transport).map(|_| V::Void);
        }
        "back" => current(session) - 1,
        "next" => current(session) + 1,
        _ => a.first().ok_or_else(TjsError::bad_param_count)?.to_integer()?,
    };
    // sprite_instance::goto_frame: clamp, then stop.
    let frame = u16::try_from(target.clamp(0, last)).map_err(err)? + 1;
    p.control(Some(frame), false);
    settle(rt, t, Wait::Transport)?;
    Ok(V::Void)
}

fn notify_mouse(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let arg = |n: usize| a.get(n).ok_or_else(TjsError::bad_param_count)?.to_integer();
    let (x, y, pressed) = (arg(0)?, arg(1)?, arg(2)?);
    let p = movie(rt, t)?;
    let Some(session) = &mut p.session else {
        return Ok(V::Void);
    };
    // Stage pixels; movie_root reads only bit 0 (the primary button).
    p.input.pointer_x = i32::try_from(x).map_err(err)?;
    p.input.pointer_y = i32::try_from(y).map_err(err)?;
    if pressed & 1 != 0 {
        p.input.buttons_down |= buttons::MOUSE_LEFT;
    } else {
        p.input.buttons_down &= !buttons::MOUSE_LEFT;
    }
    session.input(p.input).map_err(err)?;
    Ok(V::Void)
}

fn draw_swf(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    const M: &str = "Layer.drawSWF";
    let layer = this_of(rt, t, M)?;
    let h = a.first().and_then(object_arg).ok_or_else(TjsError::bad_param_count)?;
    let h = rt.bound_this(h).unwrap_or(h);
    let Some((asset, image)) = movie_of(&mut rt.host_mut().flash, h)?.frame.clone() else {
        return Ok(V::Void);
    };
    let l = rt.host().layer(layer)?;
    if !l.has_image {
        return Err(err(format!("{M} requires a drawable image")));
    }
    let (slot, width, height) = (l.slot, l.image_width as f64, l.image_height as f64);
    let [mw, mh] = image.size().map(f64::from);
    // render_handler_cairo::begin_display: uniform scale min(sx, sy) at the
    // viewport origin, background fill disabled.
    let scale = (width / mw).min(height / mh);
    if !(scale > 0.0) {
        return Ok(V::Void);
    }
    let host = rt.host_mut();
    let l = host.layer_mut(layer)?;
    l.blank = false;
    l.full_alpha = None;
    l.dirty = true;
    host.canvas_op(json!({"op":"draw","id":slot,"layer":{"id":0,"rect":[0.0,0.0,mw*scale,mh*scale],
        "paint":{"kind":"image","asset":asset}}}));
    host.api_calls += 1;
    Ok(V::Void)
}

pub(crate) fn install(rt: &mut Rt) {
    let class = rt.alloc_native_constructor(|rt: &mut Rt, t: Option<H>, _a: Vec<V>| {
        if rt.host().flash.players.len() >= 8 {
            return Err(err("Flash player budget"));
        }
        let h = t
            .map(|x| rt.bound_this(x).unwrap_or(x))
            .filter(|x| *x != rt.global_handle())
            .unwrap_or_else(|| rt.alloc_ordinary_object());
        rt.add_object_class_info(h, "SWFMovie");
        let clock = Clock { remainder: 0.0, frames: 0, last: -1, wait: None };
        rt.host_mut().flash.players.insert(h.0, Player { script: Some(clock), ..Player::new([1, 1]) });
        rt.register_object_native(h, "load", load);
        rt.register_object_native(h, "update", update);
        rt.register_object_native(h, "notifyMouse", notify_mouse);
        for name in ["play", "stop", "restart", "back", "next", "gotoFrame"] {
            rt.register_object_native(h, name, move |rt: &mut Rt, t, a: Vec<V>| transport(rt, t, name, &a));
        }
        Ok(V::Object(h))
    });
    rt.add_object_class_info(class, "SWFMovie");
    rt.set_global_member("SWFMovie", V::Object(class));
    if let Some(layer) = rt.global_member("Layer").object_handle() {
        crate::natives::methods(rt, layer, &[("drawSWF", draw_swf)]);
    }
}
