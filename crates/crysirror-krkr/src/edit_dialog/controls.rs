// SPDX-License-Identifier: MPL-2.0
//! win32dialog d2c94f61 tab, scroll and static-image controls.
use super::*;
pub(super) mod ranges;
#[derive(Clone, Default)]
pub(super) struct Scroll {
    pub(super) min: i64,
    pub(super) max: i64,
    page: i64,
    pub(super) pos: i64,
}
impl Scroll {
    pub(super) fn new() -> Self { Self { max: 100, ..Default::default() } }
    fn last(&self) -> i64 {
        (self.max - (self.page - 1).max(0)).max(self.min)
    }
    pub(super) fn change(&mut self, value: f32) {
        self.pos = self.min + ((self.last() - self.min) as f32 * value.clamp(0., 1.)).round() as i64
    }
    fn read(&self, rt: &mut Rt) -> Variant {
        let dict = rt.alloc_dictionary_object();
        for (k, v) in [
            ("min", self.min),
            ("max", self.max),
            ("pos", self.pos),
            ("trackpos", self.pos),
            ("page", self.page),
        ] {
            rt.set_object_member(dict, k, Variant::Integer(v))
        }
        Variant::Object(dict)
    }
}
pub(crate) fn call(
    rt: &mut Rt,
    this: Option<ObjectHandle>,
    args: Vec<Variant>,
    name: &str,
) -> Result<Variant> {
    let h = this_of(rt, this, name)?;
    let id = args[0].to_integer()?;
    if name == "setItemBitmap" {
        let Some(widget) = control(rt, h, id).map(|c| c.widget) else {
            return Ok(Variant::Integer(0));
        };
        let mut source = args[1].clone();
        if let Some(o) = source.object_handle()
            && rt.object_class_infos(o).iter().any(|s| s == "Bitmap")
        {
            source = rt.object_member(o, "layer")
        }
        let image = crate::menus::control_bitmap(rt, &source)?;
        publish(rt, h, json!({"op":"set_bitmap","id":widget,"bitmap":image}));
        let k = format!("__dialogBitmap{id}");
        let prev = rt.object_member(h, &k);
        rt.set_object_member(h, k, source);
        return Ok(if matches!(prev, Variant::Void) {
            Variant::Integer(0)
        } else {
            prev
        });
    }
    let Some(c) = control(rt, h, id) else {
        return Ok(match name {
            "getScrollInfo" => Scroll::default().read(rt),
            "setScrollInfo" => Variant::Void,
            _ => Variant::Integer(0),
        });
    };
    let widget = c.widget;
    let arg = |i: usize, default: i64| -> Result<i64> {
        match args.get(i) {
            None | Some(Variant::Void) => Ok(default),
            Some(v) => Ok(i64::from(v.to_integer()? as i32)),
        }
    };
    match name {
        "getScrollInfo" => {
            let s = c.scroll.clone();
            return Ok(s.read(rt));
        }
        "setScrollInfo" => {
            let mut s = c.scroll.clone();
            if args.len() >= 4 {
                s.min = arg(2, s.min)?;
                s.max = arg(3, s.max)?.max(s.min);
            }
            s.page = arg(4, s.page)?.clamp(0, s.max - s.min + 1);
            s.pos = arg(1, s.pos)?.clamp(s.min, s.last());
            let value = (s.pos - s.min) as f32 / (s.last() - s.min).max(1) as f32;
            c.scroll = s;
            c.checked = (value * 100.).round() as i64;
            publish(rt, h, json!({"op":"set_value","id":widget,"value":value}));
            return Ok(Variant::Void);
        }
        "getItemLong" | "setItemLong" => {
            let index = arg(1, 0)?;
            let prev = c.longs.get(&index).copied().unwrap_or(0);
            if name == "setItemLong" {
                if c.longs.len() >= 128 && !c.longs.contains_key(&index) {
                    return Err(TjsError::runtime("dialog control metadata limit"));
                }
                let v = arg(2, 0)?;
                c.longs.insert(index, v);
                if index == -16 {
                    c.dirty = true;
                    c.enabled = v & 0x08000000 == 0;
                    let enabled = c.enabled;
                    publish(
                        rt,
                        h,
                        json!({"op":"set_enabled","id":widget,"enabled":enabled}),
                    );
                    publish(
                        rt,
                        h,
                        json!({"op":"set_visible","id":widget,"visible":v & 0x10000000!=0}),
                    );
                }
            }
            return Ok(Variant::Integer(prev));
        }
        "getCurSel" => return Ok(Variant::Integer(c.selected)),
        _ => (),
    }
    if !c.tab {
        return Ok(Variant::Integer(-1));
    }
    let pos = arg(1, 0)?;
    let mut answer = 0;
    match name {
        "insertTab" | "insertMessage" => {
            if c.items.len() >= 1024 {
                return Err(TjsError::runtime("tab count limit"));
            }
            let i = pos.clamp(0, c.items.len() as i64);
            c.items.insert(i as usize, args[2].to_tjs_string()?);
            c.list.tabs.items.insert(i as usize,Default::default());
            if c.selected >= i {
                c.selected += 1
            } else if c.selected < 0 {
                c.selected = 0
            }
            if name == "insertMessage" {
                answer = i
            }
        }
        "deleteTab" => {
            if (0..c.items.len() as i64).contains(&pos) {
                c.items.remove(pos as usize);
                c.list.tabs.items.remove(pos as usize);
                if c.selected > pos || c.selected >= c.items.len() as i64 {
                    c.selected -= 1
                }
            }
        }
        "deleteAllTab" => {
            c.items.clear();
            c.list.tabs.items.clear();
            c.selected = -1
        }
        "setCurSel" => {
            if !(-1..c.items.len() as i64).contains(&pos) {
                return Ok(Variant::Integer(-1));
            }
            answer = c.selected;
            c.selected = pos;
        }
        _ => return Err(TjsError::invalid_param()),
    }
    let text = c
        .items
        .get(c.selected as usize)
        .cloned()
        .unwrap_or_default();
    c.dirty = true;
    lists::reveal_tab(c);
    rt.set_object_member(h, item_key(id), Variant::String(text));
    Ok(Variant::Integer(answer))
}

// Coalesce changes to the locked control. The script sees the new data
// immediately, while the retained widget receives it on unlock.
#[derive(Default)]
pub(super) struct Updates {
    pub(super) locked: Option<u32>,
    changes: Vec<serde_json::Value>,
}
pub(super) fn publish(rt: &mut Rt, h: ObjectHandle, op: serde_json::Value) {
    if let Some(p) = modeless::find_mut(rt, h)
        && let Some(locked) = p.updates.locked
        && op["id"].as_u64() == Some(locked as u64)
        && op["op"] != "focus"
    {
        p.updates.changes.retain(|old| old["op"] != op["op"]);
        p.updates.changes.push(op);
    } else {
        rt.host_mut().ui_op(op)
    }
}
pub(crate) fn refresh(
    rt: &mut Rt,
    t: Option<ObjectHandle>,
    a: Vec<Variant>,
    name: &str,
) -> Result<Variant> {
    let h = this_of(rt, t, name)?;
    if name == "setMessageResult" {
        let result = a[0].to_integer()?;
        if let Some(p) = modeless::find_mut(rt, h) {
            p.message_result = result;
        }
        return Ok(Variant::Void);
    }
    if name == "invalidateRect" && a[0].object_handle().is_none() {
        return Ok(Variant::Integer(0));
    }
    let Some(p) = modeless::find_mut(rt, h) else {
        return Ok(Variant::Integer(0));
    };
    match name {
        "lockItemUpdate" => {
            let id = a[0].to_integer()?;
            if p.updates.locked.is_some() {
                return Ok(Variant::Integer(0));
            }
            p.updates.locked = p.controls.iter().find(|c| c.id == id).map(|c| c.widget);
            return Ok(Variant::Integer(p.updates.locked.is_some().into()));
        }
        "unlockItemUpdate" => {
            if p.updates.locked.take().is_none() {
                return Ok(Variant::Integer(0));
            }
            for op in std::mem::take(&mut p.updates.changes) {
                rt.host_mut().ui_op(op)
            }
        }
        "invalidateAll" | "invalidateRect" => {
            // The retained renderer repaints the entire panel on the next frame.
            for c in &mut p.controls {
                c.dirty = true;
            }
            let panel = p.root + 1;
            let mut rect = p.rect;
            if p.parent.is_some() {
                rect[0] = 0.;
                rect[1] = 0.;
            }
            rt.host_mut()
                .ui_op(json!({"op":"set_rect","id":panel,"rect":rect}));
        }
        _ => return Err(TjsError::invalid_param()),
    }
    Ok(Variant::Integer(1))
}
