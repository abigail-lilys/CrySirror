// SPDX-License-Identifier: MPL-2.0
//! wamsoft/windowExProgress 7c7f23df91d6, Main.cpp. The registered
//! interface has three methods. The manual's message setter is not exported.
use crate::{
    host::KrkrHost,
    natives::{Rt, object_arg, this_of},
};
use crysirror_core::{
    service::{EngineQuery, HostServices},
    state::ClientId,
};
use crysirror_scene::ui::UiEvent;
use crysirror_tjs2::{
    Result, TjsError,
    runtime::{ObjectHandle as H, Variant as V},
};
use serde_json::json;
use std::collections::BTreeMap;
#[derive(Default)]
pub(crate) struct State {
    displays: BTreeMap<usize, Display>,
    serial: u32,
    yield_at: Option<u64>,
}
struct Display {
    root: u32,
    bar: Option<[i64; 4]>,
    vertical: bool,
    color: [u8; 4],
    percent: i64,
    cancelled: bool,
}
pub(crate) fn remove(host: &mut KrkrHost, h: H) -> bool {
    if let Some(d) = host.progress.displays.remove(&h.0) {
        host.ui_op(json!({"op":"remove","id":d.root}));
        return true;
    }
    false
}
fn checkpoint(rt: &mut Rt) {
    if rt.host().can_suspend {
        rt.host_mut().progress.yield_at = Some(rt.host().now);
        rt.request_suspend();
    }
}
pub(crate) fn poll(rt: &mut Rt, h: &mut dyn HostServices, id: ClientId) -> anyhow::Result<bool> {
    let now = rt.host().now;
    let state = &mut rt.host_mut().progress;
    if state.yield_at == Some(now) {
        return Ok(false);
    }
    state.yield_at = None;
    for d in state.displays.values_mut() {
        let events: Vec<UiEvent> =
            serde_json::from_slice(&h.query_engine(id, EngineQuery::UiSubtreeEvents(d.root))?)?;
        d.cancelled |= events
            .iter()
            .any(|e| e.widget.id == d.root + 3 && e.kind == "activate");
    }
    Ok(true)
}
fn start(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let h = this_of(rt, t, "Window.startProgress")?;
    if rt.host().progress.displays.contains_key(&h.0) {
        return Err(TjsError::runtime("already running progress"));
    }
    let init = a.first().and_then(object_arg);
    let opt = |name: &str| init.map(|d| rt.object_member(d, name)).unwrap_or(V::Void);
    let num = |name: &str, default: i64| match opt(name) {
        V::Void => Ok(default),
        v => v.to_integer(),
    };
    let color = |name: &str, default: [u8; 4]| -> Result<[u8; 4]> {
        let v = num(name, -1)?;
        Ok(if v < 0 || v == 0xff000000 {
            default
        } else {
            [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]
        })
    };
    let [w, height] = rt.host().canvas.map(i64::from);
    let dim = |name: &str, fallback: i64| -> Result<i64> {
        let v = num(name, -1)?;
        Ok(if v < 0 { fallback } else { v }.clamp(1, 32768))
    };
    let coord = |name: &str, fallback: i64| -> Result<i64> {
        let v = num(name, -1)?;
        Ok(if v < 0 { fallback.max(0) } else { v.min(32768) })
    };
    let bw = dim("progressBarWidth", w / 3)?;
    let bh = dim("progressBarHeight", height / 10)?;
    let bar = (num("progressBarEnable", 1)? != 0).then_some([
        coord("progressBarLeft", (w - bw) / 2)?,
        coord("progressBarTop", (height - bh) / 2)?,
        bw,
        bh,
    ]);
    let vertical = num("progressBarStyle", 0)? & 4 != 0;
    let fill = color("progressBarColor", [6, 176, 37, 255])?;
    let back = color("progressBarBackColor", [220, 222, 225, 255])?;
    let caption = match opt("cancelButtonCaption") {
        V::Void => "Cancel".to_owned(),
        v => v.to_tjs_string()?,
    };
    let cw = dim(
        "cancelButtonWidth",
        caption.encode_utf16().count() as i64 * 16 + 8,
    )?;
    let ch = dim("cancelButtonHeight", 24)?;
    let button = (num("cancelButtonEnable", 1)? != 0).then_some([
        coord("cancelButtonLeft", (w - cw) / 2)?,
        coord("cancelButtonTop", height - ch * 3)?,
        cw,
        ch,
    ]);
    let host = rt.host_mut();
    host.progress.serial = host
        .progress
        .serial
        .checked_add(1)
        .filter(|n| *n < 0x100000)
        .ok_or_else(|| TjsError::runtime("progress ID limit"))?;
    let root = 0x6d00_0000 + host.progress.serial * 4;
    host.ui_op(json!({"op":"put","widget":{"id":root,"rect":[0,0,w,height],"color":[240,240,240,255],"modal":true,"z":19000,"keyboard_focusable":false}}));
    if let Some(rect) = bar {
        host.ui_op(json!({"op":"put","widget":{"id":root+1,"parent":root,"rect":rect,"color":back,"keyboard_focusable":false}}));
    }
    if let Some(rect) = button {
        host.ui_op(json!({"op":"put","widget":{"id":root+3,"parent":root,"kind":"button","rect":rect,"text":caption,"font":host.font,"text_size":14,"text_inset":[4,2],"text_color":[0,0,0,255],"color":[211,216,224,255],"keyboard_activation":true}}));
    }
    host.progress.displays.insert(
        h.0,
        Display {
            root,
            bar,
            vertical,
            color: fill,
            percent: 0,
            cancelled: false,
        },
    );
    checkpoint(rt);
    Ok(V::Void)
}
fn update(rt: &mut Rt, t: Option<H>, a: Vec<V>) -> Result<V> {
    let h = this_of(rt, t, "Window.doProgress")?;
    let value = a
        .first()
        .ok_or_else(TjsError::bad_param_count)?
        .to_integer()?
        .clamp(0, 100);
    let d = rt
        .host_mut()
        .progress
        .displays
        .get_mut(&h.0)
        .ok_or_else(|| TjsError::runtime("not running progress"))?;
    let cancelled = d.cancelled;
    if value != d.percent {
        d.percent = value;
        if let Some([x, y, w, height]) = d.bar {
            let (root, color) = (d.root, d.color);
            let fill = if d.vertical {
                [
                    x,
                    y + height - height * value / 100,
                    w,
                    height * value / 100,
                ]
            } else {
                [x, y, w * value / 100, height]
            };
            let op = if fill[2] == 0 || fill[3] == 0 {
                json!({"op":"remove","id":root+2})
            } else {
                json!({"op":"put","widget":{"id":root+2,"parent":root,"rect":fill,"color":color,"z":1,"keyboard_focusable":false}})
            };
            rt.host_mut().ui_op(op);
        }
    }
    checkpoint(rt);
    Ok(V::Integer(cancelled.into()))
}
pub(crate) fn install(rt: &mut Rt) -> Result<()> {
    let class = rt
        .global_member("Window")
        .object_handle()
        .ok_or_else(|| TjsError::runtime("no Window class"))?;
    rt.set_object_member(class, "PBS_SMOOTH", V::Integer(1));
    rt.set_object_member(class, "PBS_VERTICAL", V::Integer(4));
    rt.register_object_native(class, "startProgress", start);
    rt.register_object_native(class, "doProgress", update);
    rt.register_object_native(class, "endProgress", |rt: &mut Rt, t, _| {
        let h = this_of(rt, t, "Window.endProgress")?;
        if !remove(rt.host_mut(), h) {
            return Err(TjsError::runtime("not running progress"));
        }
        Ok(V::Void)
    });
    Ok(())
}

/// WIN32Dialog uses the same progress widget and cancellation channel as Window.
pub(crate) fn install_dialog(rt: &mut Rt, handle: H) {
    use crysirror_tjs2::runtime::NativeArgCount;
    rt.register_object_native_with_arg_count(
        handle,
        "openProgress",
        NativeArgCount::AtLeast(1),
        |rt: &mut Rt, this, a: Vec<V>| {
            let owner = this_of(rt, this, "openProgress")?;
            let id = a[0].to_integer()?;
            let target = rt
                .object_member(owner, "__hasDialogTemplate")
                .object_handle()
                .and_then(|h| rt.array_elements(h))
                .and_then(|parts| {
                    parts
                        .iter()
                        .skip(1)
                        .filter_map(V::object_handle)
                        .find(|&p| rt.object_member(p, "id").to_integer().ok() == Some(id))
                });
            let Some(bar) = target else {
                return Ok(V::Integer(0));
            };
            let cfg = rt.alloc_dictionary_object();
            for (from, to) in [("cx", "progressBarWidth"), ("cy", "progressBarHeight")] {
                let n = rt.object_member(bar, from).to_integer()?;
                if n > 0 {
                    rt.set_object_member(cfg, to, V::Integer(n.saturating_mul(2)))
                }
            }
            start(rt, Some(owner), vec![V::Object(cfg)])?;
            Ok(V::Integer(1))
        },
    );
    rt.register_object_native(handle, "closeProgress", |rt: &mut Rt, this, _| {
        let h = this_of(rt, this, "closeProgress")?;
        remove(rt.host_mut(), h);
        Ok(V::Void)
    });
    for name in ["progress", "progressValue", "progressCanceled"] {
        rt.register_object_native_property(
            handle,
            name,
            move |rt, t| {
                let h = this_of(rt, t, name)?;
                let d = rt.host().progress.displays.get(&h.0);
                Ok(match name {
                    "progressValue" => V::Real(d.map_or(0., |p| p.percent as f64)),
                    "progressCanceled" => V::Integer(i64::from(d.is_some_and(|p| p.cancelled))),
                    _ => V::Integer(i64::from(d.is_some())),
                })
            },
            move |rt, t, v| {
                let h = this_of(rt, t, name)?;
                if let Some(d) = rt.host_mut().progress.displays.get_mut(&h.0) {
                    if name == "progressValue" {
                        if d.percent != v.to_integer()?.clamp(0, 100) {
                            update(rt, Some(h), vec![v])?;
                        }
                    } else if name == "progressCanceled" {
                        d.cancelled = v.is_truthy()
                    }
                }
                Ok(())
            },
        );
    }
}
