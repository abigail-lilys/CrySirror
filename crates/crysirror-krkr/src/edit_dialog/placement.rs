// SPDX-License-Identifier: MPL-2.0
//! Geometry and placement belong to the retained panel, in canvas pixels.
use super::*;
pub(crate) fn property(rt: &Rt, h: ObjectHandle, k: &str) -> i64 {
    let Some(p) = modeless::find(rt, h) else {
        return 0;
    };
    match k {
        "isValid" => 1,
        "propsheet" => i64::from(p.sheet.is_some()),
        "HWND" => i64::from(p.root + 1),
        "left" => p.rect[0].round() as i64,
        "top" => p.rect[1].round() as i64,
        "width" => p.rect[2].round() as i64,
        "height" => p.rect[3].round() as i64,
        _ => 0,
    }
}
fn bounds(rt: &mut Rt, rect: [f32; 4]) -> Variant {
    let o = rt.alloc_dictionary_object();
    for (k, v) in ["left", "top", "right", "bottom"].into_iter().zip(rect) {
        rt.set_object_member(o, k, Variant::Integer(v.round() as i64))
    }
    Variant::Object(o)
}
pub(crate) fn call(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
    name: &str,
) -> Result<Variant> {
    let h = this_of(rt, this, name)?;
    let in_rect = |rt: &Rt| -> Result<[f32; 4]> {
        let o = args
            .first()
            .and_then(Variant::object_handle)
            .ok_or_else(TjsError::invalid_param)?;
        let mut rect = [0.; 4];
        for (v, key) in rect.iter_mut().zip(["left", "top", "right", "bottom"]) {
            *v = rt.object_member(o, key).to_integer()?.clamp(-65536, 65536) as f32
        }
        Ok(rect)
    };
    let mut rect = modeless::find(rt, h).map(|p| p.rect);
    if name == "mapRect" {
        return Ok(bounds(rt, in_rect(rt)?.map(|v| v * 2.)));
    }
    let placement = if name == "setPlacement" {
        Some(in_rect(rt)?)
    } else {
        None
    };
    let Some(mut r) = rect.take() else {
        return Ok(match name {
            "getWindowRect" | "getClientRect" => bounds(rt, [0.; 4]),
            "maximize" | "restoreMaximize" => Variant::Integer(0),
            _ => Variant::Void,
        });
    };
    let canvas = rt.host().canvas;
    let p = modeless::find_mut(rt, h).unwrap();
    let panel = p.root + 1;
    let mut result = Variant::Void;
    match name {
        "getClientRect" => return Ok(bounds(rt, [0., 0., r[2], (r[3] - 30.).max(0.)])),
        "getPlacement" | "getWindowRect" => {
            return Ok(bounds(rt, [r[0], r[1], r[0] + r[2], r[1] + r[3]]));
        }
        "setPlacement" => {
            let [x, y, right, bottom] = placement.unwrap();
            r = [x, y, right - x, bottom - y];
        }
        "setPos" | "setSize" => {
            let i = if name == "setSize" { 2 } else { 0 };
            r[i] = args[0].to_integer()? as f32;
            r[i + 1] = args[1].to_integer()? as f32
        }
        "maximize" => {
            p.restore.get_or_insert(r);
            r = [0., 0., canvas[0] as f32, canvas[1] as f32];
            result = Variant::Integer(1)
        }
        "restoreMaximize" => {
            r = p.restore.take().unwrap_or(r);
            result = Variant::Integer(1)
        }
        "show" => {
            let visible = args[0].is_truthy();
            rt.host_mut()
                .ui_op(json!({"op":"set_visible","id":panel,"visible":visible}));
            return Ok(result);
        }
        "setActive" | "bringToFront" => {
            if let Some(c) = p
                .controls
                .iter()
                .find(|c| c.enabled && c.interactive && !c.readonly)
            {
                let id = c.widget;
                rt.host_mut().ui_op(json!({"op":"focus","id":id}))
            }
            return Ok(result);
        }
        _ => return Err(TjsError::invalid_param()),
    }
    for (i, n) in r.iter_mut().enumerate() {
        *n = n.clamp(if i < 2 { -65535. } else { 1. }, 65535.)
    }
    p.rect = r;
    rt.host_mut()
        .ui_op(json!({"op":"set_rect","id":panel,"rect":r}));
    rt.host_mut()
        .ui_op(json!({"op":"set_rect","id":panel+1,"rect":[0,0,r[2],30.]}));
    Ok(result)
}
