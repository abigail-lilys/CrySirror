// SPDX-License-Identifier: MPL-2.0
//! LB/CB messages used by WIN32GenericDialogEX. Only visible rows own
//! widgets. Indices and item data remain stable across scrolls.
use super::*;
pub(super) mod tabs;
pub(super) mod tree;
pub(super) mod view;
use Variant::Integer as I;
#[derive(Default, Clone)]
struct Item {
    combo_attrs: [u32; 4],
    data: i64,
    marked: bool,
}
pub(super) struct List {
    pub visible: bool,
    pub(super) tabs: tabs::Tabs,
    pub(super) tree: Option<tree::Tree>,
    pub(super) view: Option<view::View>,
    header: bool,
    dropped: bool,
    drop_height: f32,
    data: Vec<Item>,
    top: usize,
    anchor: usize,
    height: usize,
    rows: usize,
    bar: bool,
}
impl List {
    pub(super) fn combo(&self) -> bool {
        self.drop_height > 0.
    }
    pub(super) fn needs_layout(&self) -> bool {
        self.visible || self.combo()
    }

    pub(super) fn new(visible: bool, drop_height: f32) -> Self {
        Self {
            visible,
            tabs: Default::default(),
            tree: None,
            view: None,
            header: false,
            dropped: false,
            drop_height,
            data: vec![],
            top: 0,
            anchor: 0,
            height: 22,
            rows: 0,
            bar: false,
        }
    }
}
pub(super) fn combo_ex(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    ptr: i64,
    mut a: Vec<u32>,
) -> Result<Variant> {
    let insert = matches!(msg, 1025 | 1035);
    let get = matches!(msg, 1028 | 1037);
    let ansi = msg < 1035;
    if a.len() < 9 {
        return Ok(I(if insert { -1 } else { 0 }));
    }
    let mask = a[0];
    let mut i = a[1] as i32 as i64;
    let value = if !get && mask & 1 != 0 {
        Some(blob::string_field(rt, ptr, a[2], ansi)?)
    } else {
        None
    };
    if insert {
        i = message(
            rt,
            h,
            id,
            0x14a,
            i,
            Some(&Variant::String(value.clone().unwrap_or_default())),
        )?
        .to_integer()?;
        if i < 0 {
            return Ok(I(i));
        }
    }
    let c = control(rt, h, id).ok_or_else(TjsError::invalid_param)?;
    let Some(item) = c.list.data.get_mut(i as usize) else {
        return Ok(I(0));
    };
    for (j, flag) in [2, 4, 8, 16].into_iter().enumerate() {
        if mask & flag != 0 {
            if get {
                a[j + 4] = item.combo_attrs[j]
            } else {
                item.combo_attrs[j] = a[j + 4]
            }
        }
    }
    if mask & 32 != 0 {
        if get {
            a[8] = item.data as u32
        } else {
            item.data = a[8] as i32 as i64
        }
    }
    if get {
        let text = c.items[i as usize].clone();
        view::put(rt, ptr, &a)?;
        if mask & 1 != 0 {
            blob::put_field(rt, ptr, 8, a[2], a[3], ansi, &text)?;
        }
    } else if let Some(text) = value {
        c.items[i as usize] = text.clone();
        c.dirty = true;
        if i == c.selected {
            set_item_text(rt, Some(h), vec![I(id), Variant::String(text)])?;
        }
    }
    Ok(I(if insert { i } else { 1 }))
}

fn multi(c: &Control) -> bool {
    c.list.visible && c.longs[&-16] & 0x808 != 0
}
fn selected(c: &Control, i: usize) -> bool {
    if let Some(v) = &c.list.view {
        v.state(i) & 2 != 0
    } else if c.list.tree.is_some() {
        i as i64 == c.selected
    } else if multi(c) {
        c.list.data[i].marked
    } else {
        i as i64 == c.selected
    }
}
fn header(c: &Control) -> bool {
    c.list
        .view
        .as_ref()
        .is_some_and(|v| v.header(c.longs[&-16]))
        && c.rect[3] > 24.
}
fn height(c: &Control) -> f32 {
    if c.list.combo() {
        c.list.drop_height
    } else {
        c.rect[3] - if header(c) { 22. } else { 0. }
    }
}
fn capacity(c: &Control) -> usize {
    ((height(c) as usize) / c.list.height).clamp(1, 126)
}
fn limit(c: &Control) -> usize {
    c.items.len().saturating_sub(capacity(c))
}
fn reveal(c: &mut Control, i: usize) {
    c.list.top = c
        .list
        .top
        .min(i)
        .max((i + 1).saturating_sub(capacity(c)))
        .min(limit(c));
}
pub(super) fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    l: Option<&Variant>,
) -> Result<Variant> {
    let c = control(rt, h, id).ok_or_else(TjsError::invalid_param)?;
    let lp = || {
        l.map(Variant::to_integer)
            .transpose()
            .map(|v| v.unwrap_or_default())
    };
    let text = || {
        l.map(Variant::to_tjs_string)
            .transpose()
            .map(|v| v.unwrap_or_default())
    };
    let n = c.items.len();
    let i = w as usize;
    let mut answer = 0;
    let mut buffer = None;
    let before = c.selected;
    match msg {
        0x14f if c.list.combo() => {
            c.list.dropped = w != 0;
            answer = 1
        }
        0x157 if c.list.combo() => return Ok(I(c.list.dropped.into())),
        0x15f if c.list.combo() => return Ok(I(c.rect[2] as i64)),

        0x143 | 0x180 | 0x14a | 0x181 => {
            if n >= 4096 {
                return Ok(I(-2));
            }
            let s = text()?;
            let sorted = c.longs[&-16] & if c.list.visible { 2 } else { 0x100 } != 0;
            let at = if matches!(msg, 0x14a | 0x181) {
                if w == -1 {
                    n
                } else if i <= n {
                    i
                } else {
                    return Ok(I(-1));
                }
            } else if sorted {
                let key = s.to_lowercase();
                c.items.partition_point(|v| v.to_lowercase() <= key)
            } else {
                n
            };
            let mut item = Item::default();
            if c.draw_type != 0 && matches!(l, Some(I(_))) {
                item.data = lp()?
            }
            c.items.insert(at, s);
            c.list.data.insert(at, item);
            if c.selected >= at as i64 {
                c.selected += 1
            }
            answer = at as i64;
        }
        0x144 | 0x182 if i < n => {
            c.items.remove(i);
            c.list.data.remove(i);
            if w == c.selected {
                c.selected = -1
            } else if w < c.selected {
                c.selected -= 1
            }
            answer = (n - 1) as i64;
        }
        0x14b | 0x184 => {
            c.items.clear();
            c.list.data.clear();
            c.selected = -1;
            c.list.anchor = 0;
        }
        0x146 | 0x18b => return Ok(I(n as i64)),
        0x147 | 0x188 | 0x19f => return Ok(I(c.selected)),
        0x187 if i < n => return Ok(I(selected(c, i).into())),
        0x190 if multi(c) => return Ok(I(c.list.data.iter().filter(|r| r.marked).count() as i64)),
        0x191 if multi(c) && w >= 0 => {
            let bytes = c
                .list
                .data
                .iter()
                .enumerate()
                .filter(|(_, r)| r.marked)
                .take(i)
                .flat_map(|(j, _)| (j as u32).to_le_bytes())
                .collect::<Vec<_>>();
            answer = (bytes.len() / 4) as i64;
            buffer = Some(bytes)
        }
        0x189 | 0x148 | 0x18a | 0x149 if i < n => {
            let s = &c.items[i];
            answer = s.encode_utf16().count() as i64;
            if matches!(msg, 0x18a | 0x149) {
                return Ok(I(answer));
            }
            buffer = Some(
                s.encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_le_bytes)
                    .collect(),
            )
        }
        0x185 if multi(c) => {
            let at = lp()?;
            if at == -1 || at == 0xffffffff {
                for r in &mut c.list.data {
                    r.marked = w != 0
                }
            } else if let Some(r) = c.list.data.get_mut(at as usize) {
                r.marked = w != 0
            } else {
                return Ok(I(-1));
            }
        }
        0x183 | 0x19b if multi(c) => {
            let (start, end, mark) = if msg == 0x183 {
                (i, lp()? as usize, w <= lp()?)
            } else {
                let v = lp()? as u32;
                ((v & 65535) as usize, (v >> 16) as usize, w != 0)
            };
            if start.max(end) >= n {
                return Ok(I(-1));
            }
            for r in &mut c.list.data[start.min(end)..=start.max(end)] {
                r.marked = mark
            }
        }
        0x19c if i < n => c.list.anchor = i,
        0x19d => return Ok(I(c.list.anchor as i64)),
        0x14e | 0x186 | 0x19e => {
            if msg == 0x186 && multi(c) {
                return Ok(I(-1));
            }
            if w == -1 {
                c.selected = -1
            } else if i < n {
                c.selected = w;
                reveal(c, i)
            } else {
                return Ok(I(-1));
            }
            if msg != 0x19e {
                answer = c.selected
            }
        }
        0x14c | 0x14d | 0x158 | 0x18c | 0x18f | 0x1a2 => {
            let key = text()?.to_lowercase();
            let Some(j) = (0..n).map(|k| (i.wrapping_add(1) % n + k) % n).find(|&j| {
                let s = c.items[j].to_lowercase();
                if matches!(msg, 0x158 | 0x1a2) {
                    s == key
                } else {
                    s.starts_with(&key)
                }
            }) else {
                return Ok(I(-1));
            };
            if !matches!(msg, 0x14d | 0x18c) {
                return Ok(I(j as i64));
            }
            answer = j as i64;
            c.selected = answer;
            reveal(c, j)
        }
        0x150 | 0x199 if i < n => return Ok(I(c.list.data[i].data)),
        0x151 | 0x19a if i < n => c.list.data[i].data = lp()?,
        0x18e | 0x15b => return Ok(I(c.list.top as i64)),
        0x197 | 0x15c if i < n => c.list.top = i,
        0x1a0 | 0x153 if (1..=4096).contains(&lp()?) => c.list.height = lp()? as usize,
        0x1a1 | 0x154 => return Ok(I(c.list.height as i64)),
        0x198 if i < n => {
            let y = (i as i32 - c.list.top as i32) * c.list.height as i32;
            buffer = Some(
                [0, y, width(c) as i32, y + c.list.height as i32]
                    .into_iter()
                    .flat_map(i32::to_le_bytes)
                    .collect(),
            )
        }
        0x1a9 if n > 0 => {
            let pt = lp()? as i32;
            let (x, y) = (pt as i16, pt >> 16);
            let j = (c.list.top + y.max(0) as usize / c.list.height).min(n - 1);
            let outside = x < 0 || y < 0 || x as f32 >= c.rect[2] || y as f32 >= c.rect[3];
            return Ok(I(j as i64 | ((outside as i64) << 16)));
        }
        0x1b2 => return Ok(I(capacity(c) as i64)),
        _ => return Ok(I(-1)),
    }
    if let Some(bytes) = buffer {
        blob::write(rt, lp()?, &bytes)?;
        return Ok(I(answer));
    }
    c.list.top = c.list.top.min(limit(c));
    c.dirty = true;
    if before != c.selected {
        let s = c
            .items
            .get(c.selected as usize)
            .cloned()
            .unwrap_or_default();
        let (widget, visible) = (c.widget, c.list.visible);
        rt.set_object_member(h, &item_key(id), Variant::String(s.clone()));
        if !visible {
            controls::publish(rt, h, json!({"op":"set_text","id":widget,"text":s}))
        }
    }
    Ok(I(answer))
}
// 23 bits for the original dialog control, 7 bits for the visible
// row/scrollbar, one extra bit for each owner-drawn bitmap.
pub(super) fn base(c: &Control) -> u32 {
    0x8000_0000 | ((c.widget - 0x6e00_0000) << 7)
}
fn width(c: &Control) -> f32 {
    (c.rect[2] - if limit(c) > 0 { 14. } else { 0. }).max(1.)
}
pub(super) fn toggle(c: &mut Control, events: &[UiEvent]) -> Option<i64> {
    if !c.list.combo() {
        return None;
    }
    let id = if c.field {
        c.widget | 0x0080_0000
    } else {
        c.widget
    };
    if events
        .iter()
        .any(|e| e.kind == "activate" && e.widget.id == id)
    {
        c.list.dropped = !c.list.dropped;
        c.dirty = true;
        return Some(if c.list.dropped { 7 } else { 8 });
    }
    None
}
pub(super) fn input(c: &mut Control, events: &[UiEvent]) -> bool {
    let b = base(c);
    for e in events {
        let Some(slot) = e.widget.id.checked_sub(b) else {
            continue;
        };
        if slot == 127 && e.kind == "change" {
            c.list.top = (e.value.clamp(0., 1.) * limit(c) as f32).round() as usize;
            c.dirty = true;
        } else if e.kind == "activate" && (slot as usize) < c.list.rows {
            let j = c.list.top + slot as usize;
            if j >= c.items.len() {
                continue;
            }
            if c.list.tree.is_some() {
                tree::click(c, j);
                return true;
            }
            if let Some(v) = &mut c.list.view {
                v.click(j, c.list.data[j].data, c.longs[&-16] & 4 != 0);
            } else if multi(c) {
                c.list.data[j].marked ^= true
            }
            c.selected = j as i64;
            c.list.dropped = false;
            c.dirty = true;
            return true;
        }
    }
    false
}
pub(super) struct Row {
    pub parent: u32,
    pub bitmap: u32,
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    pub item: i64,
    pub data: i64,
    pub selected: bool,
}
pub(super) fn layout(c: &mut Control, font: &str, ops: &mut Vec<serde_json::Value>) -> Vec<Row> {
    if c.tab {
        return tab_headers(c, font, ops);
    }
    if c.list.combo() && c.field {
        ops.push(json!({"op":"put","widget":{"id":c.widget|0x00800000,"parent":c.widget,"kind":"button","rect":[(c.rect[2]-22.).max(0.),0,22,c.rect[3]],"enabled":c.enabled,"font":font,"text":"▾","keyboard_focusable":true,"keyboard_activation":true}}))
    }
    if !c.list.visible && !c.list.dropped {
        if c.list.combo() {
            let b = base(c);
            for slot in 0..c.list.rows {
                ops.push(json!({"op":"remove","id":b+slot as u32}))
            }
            if c.list.bar {
                ops.push(json!({"op":"remove","id":b+127}))
            }
            c.list.rows = 0;
            c.list.bar = false;
        }
        return vec![Row {
            x: 0,
            parent: c.widget,
            bitmap: c.widget | 0x00800000,
            y: 0,
            w: c.rect[2].round() as i64,
            h: c.rect[3].round() as i64,
            item: c.selected.max(0),
            data: c
                .list
                .data
                .get(c.selected as usize)
                .map_or_else(|| *c.longs.get(&-21).unwrap_or(&0), |r| r.data),
            selected: c.checked != 0,
        }];
    }
    let b = base(c);
    let max = limit(c);
    c.list.top = c.list.top.min(max);
    let extent = height(c);
    let offset = if c.list.combo() {
        c.rect[3]
    } else if header(c) {
        22.
    } else {
        0.
    };
    if let Some(v) = &c.list.view {
        let show = header(c);
        if show {
            ops.push(json!({"op":"put","widget":{"id":b+126,"parent":c.widget,"kind":"label","rect":[0,0,c.rect[2],22],"font":font,"text":v.label(None),"text_size":14,"text_color":[22,33,44,255],"color":[219,224,230,255],"keyboard_focusable":false}}));
        } else if c.list.header {
            ops.push(json!({"op":"remove","id":b+126}));
        }
        c.list.header = show;
    }
    let (fg, bg) = c
        .list
        .view
        .as_ref()
        .map(view::View::color)
        .unwrap_or(([24, 31, 41, 255], [246, 248, 252, 255]));
    let z = if c.list.combo() { 500 } else { 0 };
    let height = c.list.height;
    let count = (c.items.len() - c.list.top).min(
        (extent.ceil() as usize)
            .div_ceil(height)
            .min(if c.list.view.is_some() { 126 } else { 127 }),
    );
    let w = width(c);
    for slot in count..c.list.rows {
        ops.push(json!({"op":"remove","id":b+slot as u32}))
    }
    if max > 0 {
        ops.push(json!({"op":"put","widget":{"id":b+127,"parent":c.widget,"kind":"slider","slider_axis":"vertical","z":z,"rect":[w,offset,14,extent],"value":c.list.top as f32/max as f32,"enabled":c.enabled,"keyboard_focusable":true}}));
    } else if c.list.bar {
        ops.push(json!({"op":"remove","id":b+127}))
    }
    c.list.rows = count;
    c.list.bar = max > 0;
    (0..count).map(|slot|{
        let i=c.list.top+slot;
        let y=slot*height;
        let parent=b+slot as u32;
        let mark=selected(c,i);
        let text=if c.draw_type==0{c.items[i].as_str()}else{""};
        ops.push(json!({"op":"put","widget":{"id":parent,"parent":c.widget,"kind":"button","z":z,"rect":[0,offset+y as f32,w,(height as f32).min(extent-y as f32)],"clip_children":true,"keyboard_focusable":true,"keyboard_activation":true,"enabled":c.enabled,"font":font,"text":text,"text_size":14,"text_color":if mark{[255;4]}else{fg},"color":if mark{[42,92,168,255]}else{bg}}}));
        Row{parent,x:0,bitmap:parent|0x4000_0000,y:y as i64,w:w.round() as i64,h:height as i64,item:i as i64,data:c.list.data[i].data,selected:mark}
    }).collect()
}

fn tab_capacity(c: &Control) -> usize {
    ((c.rect[2] / c.list.tabs.width()) as usize).clamp(1, 125)
}
pub(super) fn reveal_tab(c: &mut Control) {
    let slots = tab_capacity(c);
    c.list.top = c.list.top.min(c.items.len().saturating_sub(slots));
    if let Ok(selected) = usize::try_from(c.selected) {
        c.list.top = c
            .list
            .top
            .min(selected)
            .max((selected + 1).saturating_sub(slots));
    }
}
pub(super) fn tab_input(c: &mut Control, events: &[UiEvent]) -> bool {
    let base = base(c);
    for e in events.iter().filter(|e| e.kind == "activate") {
        let Some(slot) = e.widget.id.checked_sub(base) else {
            continue;
        };
        let top = c.list.top;
        match slot {
            126 => c.list.top = top.saturating_sub(1),
            127 => c.list.top = (top + 1).min(c.items.len().saturating_sub(tab_capacity(c))),
            n if (n as usize) < c.list.rows => {
                let i = top + n as usize;
                if i < c.items.len() && c.selected != i as i64 {
                    c.selected = i as i64;
                    c.dirty = true;
                    return true;
                }
            }
            _ => continue,
        }
        c.dirty |= c.list.top != top;
    }
    false
}
fn tab_headers(c: &mut Control, font: &str, ops: &mut Vec<serde_json::Value>) -> Vec<Row> {
    let b = base(c);
    let slots = tab_capacity(c);
    let bar = c.items.len() > slots;
    let count = c.items.len().saturating_sub(c.list.top).min(slots);
    let height = c.list.tabs.height(c);
    let arrow = if bar { (c.rect[2] / 4.).min(20.) } else { 0. };
    let width = c.list.tabs.actual_width(c);
    for i in count..c.list.rows {
        ops.push(json!({"op":"remove","id":b+i as u32}));
    }
    for (slot, x, label, enabled) in [
        (126, 0., "‹", c.list.top > 0),
        (
            127,
            c.rect[2] - arrow,
            "›",
            c.list.top + count < c.items.len(),
        ),
    ] {
        if bar {
            ops.push(json!({"op":"put","widget":{"id":b+slot,"parent":c.widget,"kind":"button","rect":[x,0,arrow,height],"enabled":c.enabled&&enabled,"keyboard_focusable":true,"keyboard_activation":true,"text":label,"font":font,"text_size":14}}));
        } else if c.list.bar {
            ops.push(json!({"op":"remove","id":b+slot}));
        }
    }
    c.list.bar = bar;
    c.list.rows = count;
    (0..count).map(|slot|{
        let i=c.list.top+slot;
        let x=arrow+width*slot as f32;
        let parent=b+slot as u32;
        let selected=c.selected==i as i64;
        let label=if c.draw_type==0{&c.items[i]}else{""};
        let highlighted=c.list.tabs.items[i].state&2!=0;
        let inset=c.list.tabs.inset.unwrap_or([5,2]);
        ops.push(json!({"op":"put","widget":{"id":parent,"parent":c.widget,"kind":"button","rect":[x,0,width,height],"keyboard_focusable":true,"keyboard_activation":true,"enabled":c.enabled,"clip_children":true,"font":font,"text":label,"text_size":14,"text_inset":inset,"text_color":if selected{[255;4]}else{[24,31,41,255]},"color":if highlighted{[174,91,24,255]}else if selected{[42,92,168,255]}else{[211,226,243,255]}}}));
        Row{parent,bitmap:parent|0x4000_0000,x:x.round() as i64,y:0,w:width.round() as i64,h:height.round() as i64,item:i as i64,data:c.list.tabs.items[i].param as i32 as i64,selected}
    }).collect()
}
