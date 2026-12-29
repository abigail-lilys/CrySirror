// SPDX-License-Identifier: MPL-2.0
//! IrrlichtBase.cpp:46-228. All callbacks are synchronous, with the device
//! as the first argument. A handler can disable later stages of this frame.
use super::*;
use V::{Integer as I, Object as O};
pub(super) const MASKS: [(&str, i64); 7] = [
    ("EMASK_ATTACH", 1),
    ("EMASK_DETACH", 2),
    ("EMASK_EVENT", 4),
    ("EMASK_BEFORE_SCENE", 8),
    ("EMASK_AFTER_SCENE", 16),
    ("EMASK_BEFORE_GUI", 32),
    ("EMASK_AFTER_GUI", 64),
];
fn send(rt: &mut Rt, h: H, mask: i64, method: &str, event: Option<V>) -> Result<bool> {
    if !rt.object_valid(h) || integer(rt, h, "eventMask")? & mask == 0 {
        return Ok(false);
    }
    if !rt.has_object_member(h, method) {
        return Ok(false);
    }
    let callback = rt.resolve_object_member(h, method)?;
    if !callback
        .object_handle()
        .is_some_and(|c| rt.object_is_callable(c))
    {
        return Ok(false);
    }
    let mut args = vec![O(h)];
    args.extend(event);
    Ok(rt.call_object_method(h, method, args)?.is_truthy())
}
pub(super) fn input(rt: &mut Rt, h: H, e: V) -> Result<bool> {
    send(rt, h, 4, "onEvent", Some(e))
}
pub(crate) fn attach(rt: &mut Rt, h: H) -> Result<()> {
    if rt.object_member(h, "__irrAttached").is_truthy() {
        return Ok(());
    }
    rt.set_object_member(h, "__irrAttached", I(1));
    send(rt, h, 1, "onAttach", None)?;
    Ok(())
}
pub(crate) fn detach(rt: &mut Rt, h: H) -> Result<()> {
    if !rt.object_member(h, "__irrAttached").is_truthy() {
        return Ok(());
    }
    rt.set_object_member(h, "__irrAttached", I(0));
    send(rt, h, 2, "onDetach", None)?;
    Ok(())
}
pub(super) fn show(rt: &mut Rt, h: H) -> Result<()> {
    if rt.object_member(h, "__irrDrawing").is_truthy() {
        return Err(err("recursive device presentation"));
    }
    rt.set_object_member(h, "__irrDrawing", I(1));
    let result = (|| {
        attach(rt, h)?;
        for (flag, key) in [
            (8, "onBeforeScene"),
            (16, "onAfterScene"),
            (32, "onBeforeGUI"),
            (64, "onAfterGUI"),
        ] {
            if !rt.object_valid(h) || !rt.object_member(h, "__irrAttached").is_truthy() {
                break;
            }
            send(rt, h, flag, key, None)?;
            if flag == 8 && rt.object_valid(h) && rt.object_member(h, "__irrAttached").is_truthy() {
                let m = field(rt, h, "sceneManager")?;
                rt.call_object_method(m, "drawAll", vec![])?;
            }
        }
        Ok(())
    })();
    if rt.object_valid(h) {
        rt.set_object_member(h, "__irrDrawing", I(0));
    }
    result
}
pub(super) fn register(rt: &mut Rt, h: H, kind: &'static str, driver: H) {
    rt.set_object_member(driver, "__irrDevice", O(h));
    rt.set_object_member(h, "__irrType", V::String(kind.into()));
    rt.host_mut().irr_devices.insert(h.0);
    rt.register_object_native(h, "finalize", move |rt: &mut Rt, _, _| {
        rt.host_mut().irr_devices.remove(&h.0);
        detach(rt, h)?;
        if let Some(l) = rt.object_member(h, "__irrSurface").object_handle()
            && let Some(state) = rt.host_mut().layers.get_mut(&l.0)
        {
            state.visible = false;
            state.dirty = true;
        }
        Ok(V::Void)
    });
}
pub(crate) fn tick(rt: &mut Rt) -> Result<()> {
    let ids: Vec<_> = rt.host().irr_devices.iter().copied().collect();
    for id in ids {
        let h = H(id);
        if !rt.object_valid(h) || !rt.host().irr_devices.contains(&id) {
            continue;
        }
        let kind = rt.object_member(h, "__irrType").to_tjs_string()?;
        let window = if kind == "DrawDevice" {
            crate::classic_device::owner(rt, h).map(H)
        } else {
            rt.object_member(h, "__window").object_handle()
        };
        if !window.is_some_and(|w| rt.host().windows.contains_key(&w.0) && rt.object_valid(w)) {
            detach(rt, h)?;
            continue;
        }
        attach(rt, h)?;
        if kind != "SimpleDevice"
            && rt.object_valid(h)
            && rt.object_member(h, "__irrVisible").is_truthy()
        {
            show(rt, h)?;
        }
    }
    Ok(())
}

// IrrlichtWindow.cpp:58ff and IrrlichtDrawDevice.cpp:288ff. Child windows
// intercept local messages. Draw devices mirror pointer events to the scene
// before the normal KiriKiri layer delivery. No OS window or raw handle needed.
pub(crate) fn route(
    rt: &mut Rt,
    parent: H,
    msg: i64,
    w: i64,
    point: [i64; 2],
    flags: i64,
) -> Result<bool> {
    if rt.host().irr_devices.is_empty() {
        return Ok(false);
    }
    let key = matches!(msg, 0x100 | 0x101);
    let action = match msg {
        0x201 => 0,
        0x204 => 1,
        0x202 => 3,
        0x205 => 4,
        0x200 => 6,
        0x20a => 7,
        0x100 | 0x101 => 0,
        _ => return Ok(false),
    };
    let down = matches!(msg, 0x201 | 0x204);
    let up = matches!(msg, 0x202 | 0x205);
    let mut focused = None;
    let mut children = Vec::new();
    for &id in rt.host().irr_devices.iter().rev() {
        let h = H(id);
        if !rt.object_valid(h)
            || rt.object_member(h, "__window").object_handle() != Some(parent)
            || !matches!(rt.object_member(h,"__irrType"),V::String(s) if s=="Window")
            || !rt.object_member(h, "__irrVisible").is_truthy()
        {
            continue;
        }
        if rt.object_member(h, "__irrFocus").is_truthy() {
            focused = Some(h);
        }
        let capture = integer(rt, h, "__irrCapture")?;
        let local = [
            point[0] - integer(rt, h, "__irrLeft")?.clamp(-65535, 65535),
            point[1] - integer(rt, h, "__irrTop")?.clamp(-65535, 65535),
        ];
        let [width, height] = size(rt, field(rt, h, "videoDriver")?)?;
        let inside =
            (0..i64::from(width)).contains(&local[0]) && (0..i64::from(height)).contains(&local[1]);
        let hit = if key {
            focused == Some(h)
        } else {
            capture != 0 || inside
        };
        if hit {
            children.push((h, local, capture));
        }
    }
    if down && let Some(old) = focused {
        rt.set_object_member(old, "__irrFocus", I(0));
    }
    if let Some((h, local, capture)) = children.into_iter().max_by_key(|(h, _, c)| (*c != 0, h.0))
        && (capture != 0 || !rt.object_member(h, "transparentEvent").is_truthy())
    {
        if down || up {
            let bit = if matches!(msg, 0x201 | 0x202) { 1 } else { 2 };
            if down {
                rt.set_object_member(h, "__irrFocus", I(1));
            }
            rt.set_object_member(
                h,
                "__irrCapture",
                I(if down { capture | bit } else { capture & !bit }),
            );
        }
        let wheel = ((w >> 16) as i16) as f64 / 120.;
        let fields = if key {
            vec![
                ("Key", I(w)),
                ("PressedDown", I((msg == 0x100).into())),
                ("Shift", I(flags & 1)),
                ("Control", I((flags >> 2) & 1)),
            ]
        } else {
            mouse_fields(action, local, wheel)
        };
        dispatch(rt, h, key, fields)?;
        return Ok(true);
    }
    if !key
        && let Some(h) = rt.object_member(parent, "__drawDevice").object_handle()
        && rt.host().irr_devices.contains(&h.0)
        && rt.object_valid(h)
    {
        let dims = size(rt, field(rt, h, "videoDriver")?)?;
        let inner = rt.host().windows[&parent.0].inner;
        let p = std::array::from_fn(|i| point[i] * i64::from(dims[i]) / inner[i].max(1));
        dispatch(
            rt,
            h,
            false,
            mouse_fields(action, p, ((w >> 16) as i16) as f64),
        )?;
    }
    Ok(false)
}
fn mouse_fields(action: i64, [x, y]: [i64; 2], wheel: f64) -> Vec<(&'static str, V)> {
    vec![
        ("Event", I(action)),
        ("X", I(x)),
        ("Y", I(y)),
        ("Wheel", V::Real(wheel)),
    ]
}
fn dispatch(rt: &mut Rt, h: H, key: bool, fields: Vec<(&str, V)>) -> Result<()> {
    attach(rt, h)?;
    if !rt.object_valid(h) {
        return Ok(());
    }
    let event = rt.alloc_ordinary_object();
    rt.add_object_class_info(event, "SEvent");
    let details = rt.alloc_dictionary_object();
    for (k, v) in fields {
        rt.set_object_member(details, k, v);
    }
    rt.set_object_member(event, "EventType", I(if key { 2 } else { 1 }));
    rt.set_object_member(
        event,
        if key { "KeyInput" } else { "MouseInput" },
        O(details),
    );
    if !input(rt, h, O(event))? && rt.object_valid(h) {
        let m = field(rt, h, "sceneManager")?;
        rt.call_object_method(m, "postEventFromUser", vec![O(event)])?;
    }
    Ok(())
}
