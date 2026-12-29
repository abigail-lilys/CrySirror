// SPDX-License-Identifier: MPL-2.0
//! Translate retained widget changes into WIN32Dialog callbacks. NMHDR
//! snapshots use the source plugin's 32-bit layout on every host.
use super::*;
use Variant::{Integer as I, Object as O};
use crysirror_tjs2::runtime::NativeArgCount;

pub(super) fn invoke(rt: &mut Rt, h: ObjectHandle, name: &str, msg: i64, word: i64) -> Result<()> {
    if name == "onCommand"
        && !rt.object_member(h, "__picker").is_truthy()
        && let Some(c) = control(rt, h, word & 65535)
    {
        let widget = i64::from(c.widget);
        let id = c.id;
        c.dirty = true;
        if c.custom.is_some(){
            return rt.call_object_method(h,name,vec![I(msg),I(word),I(widget)]).map(|_|());
        }
        let notice = c.strip.as_mut().and_then(|s| s.notice.take()).or_else(|| c.common.notice());
        if c.tab || c.list.view.is_some() || c.list.tree.is_some() || notice.is_some() {
            let change = c
                .list
                .view
                .as_mut()
                .and_then(|v| v.change.take())
                .map(Vec::from)
                .or_else(|| c.list.tree.as_mut().and_then(|t| t.change.take()));
            let code = i64::from(
                (if c.tab {
                    -551i32
                } else if c.list.tree.is_some() {
                    -451i32
                } else {
                    -101i32
                }) as u32,
            );
            let (code, change) = notice.map_or((code, change), |(n, words)| {
                (i64::from(n as u32), Some(words))
            });
            let o = rt.alloc_ordinary_object();
            rt.add_object_class_info(o, "Notify");
            for (key, v) in [("hwndFrom", widget), ("idFrom", id), ("code", code)] {
                rt.set_object_member(o, key, I(v));
            }
            let bytes: Vec<u8> = [widget, id, code]
                .into_iter()
                .chain(change.into_iter().flatten())
                .flat_map(|n| (n as u32).to_le_bytes())
                .collect();
            rt.set_object_member(o, "data", Variant::Octet(bytes));
            for key in ["getByte", "getWord", "getDWord"] {
                rt.register_object_native_with_arg_count(
                    o,
                    key,
                    NativeArgCount::AtLeast(1),
                    move |rt: &mut Rt, this, a| blob::access(rt, this, a, key),
                );
            }
            return rt
                .call_object_method(h, "onNotify", vec![I(id), O(o)])
                .map(|_| ());
        }
        if c.slider {
            let (method, m) = if c.vertical {
                ("onVScroll", 0x115)
            } else {
                ("onHScroll", 0x114)
            };
            let wp = ((c.scroll.pos & 65535) << 16) | 5;
            return rt
                .call_object_method(h, method, vec![I(m), I(wp), I(widget)])
                .map(|_| ());
        }
    }
    rt.call_object_method(h, name, vec![I(msg), I(word), I(0)])
        .map(|_| ())
}

pub(super) fn paint(rt: &mut Rt, h: ObjectHandle) -> Result<()> {
    let now = rt.host().now;
    panels::animate(rt, h, now);
    if let Some(p) = modeless::find_mut(rt, h) {
        let ops: Vec<_> = p
            .controls
            .iter_mut()
            .filter(|c| c.range.progress && Some(c.widget) != p.updates.locked)
            .flat_map(|c| controls::ranges::paint(c, now))
            .collect();
        for op in ops {
            rt.host_mut().ui_op(op);
        }
    }
    let Some(p) = modeless::find(rt, h) else {
        return Ok(());
    };
    if !p.controls.iter().any(|c| {
        (c.draw_type != 0 || c.tab || c.strip.is_some() || c.list.needs_layout() || matches!(c.common, common::Common::Date(_))) && c.dirty
    }) {
        return Ok(());
    }
    let suspended = rt.is_suspended();
    if suspended {
        rt.park_suspended_call()?
    }
    let old = rt.host().can_suspend;
    rt.host_mut().can_suspend = false;
    let result = paint_inner(rt, h);
    rt.host_mut().can_suspend = old;
    if suspended {
        rt.restore_parked_call(Variant::Void)?
    }
    result
}
fn paint_inner(rt: &mut Rt, h: ObjectHandle) -> Result<()> {
    let font = rt.host().font.clone();
    let count = modeless::find(rt, h).unwrap().controls.len();
    for index in 0..count {
        let Some(p) = modeless::find_mut(rt, h) else {
            break;
        };
        let Some(c) = p.controls.get_mut(index) else {
            break;
        };
        if matches!(c.common, common::Common::Date(_)) && c.dirty && p.updates.locked != Some(c.widget) {
            c.dirty = false;
            for op in common::calendar_widgets(c, &font, p.rect) {
                rt.host_mut().ui_op(op)
            }
            continue;
        }
        if c.strip.is_some() && c.dirty && p.updates.locked != Some(c.widget) {
            c.dirty = false;
            for op in strip::paint(c, &font) {
                rt.host_mut().ui_op(op)
            }
            continue;
        }
        if (c.draw_type == 0 && !c.tab && !c.list.needs_layout())
            || !c.dirty
            || p.updates.locked == Some(c.widget)
        {
            continue;
        }
        c.dirty = false;
        let custom_state = c.custom.as_ref().map(custom::Custom::draw_state);
        let (widget, id, ty, enabled) = (c.widget, c.id, c.draw_type, c.enabled);
        let mut ops = vec![];
        let rows = lists::layout(c, &font, &mut ops);
        for op in ops {
            rt.host_mut().ui_op(op)
        }
        if ty == 0 || !rt.has_object_member(h, "onDrawItem") {
            continue;
        }
        for lists::Row {
            parent,
            bitmap: bitmap_id,
            x: left,
            y: offset,
            w,
            h: height,
            item,
            data,
            selected,
        } in rows
        {
            if modeless::find(rt, h).is_none_or(|p| p.closed.is_some()) {
                break;
            }
            let state = if enabled { 0 } else { 4 } | match custom_state {
                Some(bits) => bits | (i64::from(selected) << 3),
                None => i64::from(selected),
            };
            let o = rt.alloc_ordinary_object();
            rt.add_object_class_info(o, "DrawItem");
            for (key, n) in [
                ("ctrlType", ty),
                ("ctrlID", id),
                ("itemID", item),
                ("itemAction", 1),
                ("itemState", state),
                ("itemData", data),
                ("hwndItem", i64::from(widget)),
            ] {
                rt.set_object_member(o, key, I(n));
            }
            let bounds = rt.alloc_dictionary_object();
            for (key, n) in [("x", left), ("y", offset), ("w", w), ("h", height)] {
                rt.set_object_member(bounds, key, I(n))
            }
            rt.set_object_member(o, "itemRect", O(bounds));
            rt.register_object_native_with_arg_count(o,"draw",NativeArgCount::AtLeast(3),
            move |rt:&mut Rt,_,a:Vec<Variant>| {
                let Some(bitmap)=a[0].object_handle() else{return Ok(Variant::Void)};
                if !modeless::find(rt,h).is_some_and(|p|p.controls.iter().any(|c|c.widget==widget)){
                    return Err(TjsError::runtime("expired DrawItem"))
                }
                let layer=rt.object_member(bitmap,"layer");
                let l=rt.host().layer(layer.object_handle().ok_or_else(TjsError::invalid_param)?)?;
                let (width,height)=(l.image_width,l.image_height);
                let (x,y)=(a[1].to_integer()?.clamp(-65535,65535),a[2].to_integer()?.clamp(-65535,65535));
                let image=crate::menus::control_bitmap(rt,&layer)?;
                // The upper half of the dialog ID range is reserved for
                // retained owner-draw bitmap children.
                rt.host_mut().ui_op(json!({"op":"put","widget":{"id":bitmap_id,"parent":parent,
                    "kind":"label","rect":[x-left,y-offset,width,height],"bitmap":image,"keyboard_focusable":false,"color":[0,0,0,0]}}));
                Ok(Variant::Void)
            });
            rt.call_object_method(h, "onDrawItem", vec![I(id), O(o)])?;
        }
    }
    Ok(())
}
