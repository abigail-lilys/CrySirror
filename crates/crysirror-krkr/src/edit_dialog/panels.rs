// SPDX-License-Identifier: MPL-2.0
//! Common controls named by win32dialog d2c94f61 main.cpp:2448.
//! Win32 handles in these records must identify widgets of the owning dialog.
use super::*;
use Variant::Integer as I;
use crysirror_scene::ui::{WidgetInteraction, menu::MenuBitmap};
use serde_json::Value;

pub(super) enum Panel {
    Animation(Clip),
    Pager(Pager),
    Rebar(Bar),
    Tips(Tips),
}
impl Panel {
    pub(super) fn new(class: &str, style: i64) -> Option<Box<Self>> {
        Some(Box::new(match class {
            "sysanimate32" => Self::Animation(Clip {
                autoplay: style & 4 != 0,
                transparent: style & 2 != 0,
                ..Default::default()
            }),
            "syspager" => Self::Pager(Pager {
                axis: usize::from(style & 1 == 0),
                button: 12,
                ..Default::default()
            }),
            "rebarwindow32" => Self::Rebar(Bar::default()),
            "tooltips_class32" => Self::Tips(Tips {
                enabled: true,
                width: -1,
                ..Default::default()
            }),
            _ => return None,
        }))
    }
}
pub(super) fn text(rt: &Rt, param: &Variant, ansi: bool) -> Result<String> {
    let s = if let Variant::String(s) = param {
        s.clone()
    } else {
        let ptr = param.to_integer()?;
        if ptr == 0 {
            return Ok(String::new());
        }
        blob::string_field(rt, ptr, ptr as u32, ansi)?
    };
    if s.len() > 65536 {
        return Err(TjsError::invalid_param());
    }
    Ok(s)
}
fn write(rt: &mut Rt, ptr: i64, words: &[u32]) -> Result<Variant> {
    blob::write(
        rt,
        ptr,
        &words
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    )?;
    Ok(I(1))
}
#[derive(Default)]
pub(super) struct Clip {
    autoplay: bool,
    transparent: bool,
    frames: Vec<MenuBitmap>,
    step: f64,
    start: u64,
    range: [usize; 2],
    repeat: u32,
    last: Option<usize>,
}
impl Clip {
    // This is the silent, small Win32 animation control. Keep only previews,
    // never a full movie on the UI owner. VideoOverlay streams large movies.
    fn load(bytes: Vec<u8>, transparent: bool) -> anyhow::Result<(f64, Vec<MenuBitmap>)> {
        let mut decoder = crysirror_video::avi::stream::Movie::open(std::io::Cursor::new(bytes))?;
        let meta = decoder.metadata();
        let [w, h] = meta.size;
        anyhow::ensure!(
            (1..=1024).contains(&w) && (1..=1024).contains(&h),
            "dialog AVI dimensions"
        );
        let mut frames = Vec::new();
        let limit = (8_388_608 / (w * h)).min(512) as usize;
        while let Some(frame) = decoder.next_picture(|| false)? {
            anyhow::ensure!(
                frames.len() < limit
                    && frame.width == w
                    && frame.height == h
                    && frame.rgba.len() == (w * h * 4) as usize,
                "dialog AVI size"
            );
            frames.push(MenuBitmap::sample([w, h], |[x, y]| {
                let i = ((y * w + x) * 4) as usize;
                let mut color: [u8; 4] = frame.rgba[i..i + 4].try_into()?;
                if transparent && color[..3] == frame.rgba[..3] {
                    color[3] = 0;
                }
                Ok(color)
            })?)
        }
        anyhow::ensure!(!frames.is_empty(), "empty animation");
        Ok((meta.frame_ms.unwrap_or(100.).max(1.), frames))
    }
    fn update(&mut self, widget: u32, now: u64) -> Option<Value> {
        if self.frames.is_empty() {
            return None;
        }
        let [first, last] = self.range;
        let width = last - first + 1;
        let step = (now.saturating_sub(self.start) as f64 / self.step) as usize;
        let index = if self.repeat == 0 {
            self.last.unwrap_or(first)
        } else if self.repeat != u32::MAX && step / width >= self.repeat as usize {
            self.repeat = 0;
            last
        } else {
            first + step % width
        };
        if self.last.replace(index) == Some(index) {
            return None;
        }
        Some(json!({"op":"set_bitmap","id":widget,"bitmap":self.frames[index]}))
    }
}
pub(super) fn animate(rt: &mut Rt, h: ObjectHandle, now: u64) {
    let Some(p) = modeless::find_mut(rt, h) else {
        return;
    };
    let mut ops = Vec::new();
    for c in &mut p.controls {
        if p.updates.locked != Some(c.widget)
            && let Some(Panel::Animation(a)) = c.panel.as_deref_mut()
            && let Some(op) = a.update(c.widget, now)
        {
            ops.push(op)
        }
    }
    for op in ops {
        rt.host_mut().ui_op(op);
    }
}
#[derive(Default)]
pub(super) struct Pager {
    axis: usize,
    child: u32,
    button: i64,
    border: i64,
    pos: i64,
    max: i64,
    color: i64,
}
#[derive(Default)]
pub(super) struct Bar {
    bands: Vec<Band>,
    rows: Vec<u32>,
    colors: [i64; 2],
}
#[derive(Default, Clone)]
struct Band {
    data: [u32; 20],
    text: String,
    rect: [u32; 4],
}
impl Bar {
    fn layout(&mut self, rect: [f32; 4], ops: &mut Vec<Value>) {
        self.rows.clear();
        let (mut x, mut y) = (0u32, 0u32);
        let limit = rect[2].clamp(1., 65535.) as u32;
        for b in &mut self.bands {
            let d = &b.data;
            let visible = d[2] & 8 == 0;
            if d[8] != 0 {
                ops.push(json!({"op":"set_visible","id":d[8],"visible":visible}));
            }
            if !visible {
                b.rect = [0; 4];
                continue;
            }
            let w = d[11].max(d[9]).clamp(1, limit);
            let height = d[14].max(d[10]).clamp(1, 65535);
            if x != 0 && (x + w > limit || d[2] & 1 != 0) {
                y += self.rows.last().copied().unwrap_or(0);
                x = 0;
            }
            if x == 0 {
                self.rows.push(height)
            } else if let Some(last) = self.rows.last_mut() {
                *last = (*last).max(height)
            }
            b.rect = [x, y, x + w, y + height];
            if d[8] != 0 {
                ops.push(json!({"op":"set_rect","id":d[8],"rect":[rect[0]+x as f32,rect[1]+y as f32,w,height]}));
            }
            x += w;
        }
    }
}
#[derive(Default)]
pub(super) struct Tips {
    enabled: bool,
    tools: Vec<Tool>,
    current: Option<u32>,
    tracking: bool,
    title: String,
    width: i64,
}
struct Tool {
    key: u32,
    widget: u32,
    name: String,
    data: [u32; 11],
}
impl Tips {
    fn show(&mut self, id: u32, key: Option<u32>, ops: &mut Vec<Value>) {
        let name = key
            .filter(|_| self.enabled)
            .and_then(|k| self.tools.iter().find(|t| t.key == k));
        self.current = name.map(|t| t.key);
        if let Some(t) = name {
            let label = if self.title.is_empty() {
                t.name.clone()
            } else {
                format!("{}  {}", self.title, t.name)
            };
            ops.push(json!({"op":"set_text","id":id,"text":label}));
        }
        ops.push(json!({"op":"set_visible","id":id,"visible":name.is_some()}));
    }
}
pub(super) fn hover(
    controls: &mut [Control],
    host: &mut dyn HostServices,
    client: ClientId,
    ops: &mut Vec<Value>,
) -> anyhow::Result<()> {
    for c in controls {
        let Some(Panel::Tips(tips)) = c.panel.as_deref_mut() else {
            continue;
        };
        if !tips.enabled || tips.tracking {
            continue;
        }
        let mut key = None;
        for tool in tips
            .tools
            .iter()
            .filter(|t| t.widget != 0 && t.data[1] & 0x20 == 0)
        {
            let state: Option<WidgetInteraction> = serde_json::from_slice(
                &host.query_engine(client, EngineQuery::UiInteraction(tool.widget))?,
            )?;
            if state.is_some_and(|q| q.hovered) {
                key = Some(tool.key);
                break;
            }
        }
        if tips.current != key {
            tips.show(c.widget, key, ops)
        }
    }
    Ok(())
}

pub(super) fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    param: &Variant,
) -> Result<Variant> {
    let now = rt.host().now;
    let p = modeless::find(rt, h).ok_or_else(TjsError::invalid_param)?;
    let c = p
        .controls
        .iter()
        .find(|c| c.id == id)
        .ok_or_else(TjsError::invalid_param)?;
    let local = |widget: u32| {
        p.controls
            .iter()
            .find(|child| child.widget == widget && child.id != id)
    };
    let mut ops = Vec::new();
    let mut result = 1;
    let widget = c.widget;
    let rect = c.rect;
    let kind = c.panel.as_deref().ok_or_else(TjsError::invalid_param)?;
    let l = if matches!(param, Variant::String(_)) {
        0
    } else {
        param.to_integer()?
    };
    let i = w as usize;
    match kind {
        Panel::Animation(old) => {
            let data = if matches!(msg, 1124 | 1127)
                && !matches!(param, Variant::Void | Variant::Null | I(0))
            {
                if w != 0 {
                    return Ok(I(0));
                }
                let name = text(rt, param, msg == 1124)?;
                let Ok(bytes) = rt.host().storage()?.read_limited(&name, 4 << 20) else {
                    return Ok(I(0));
                };
                let Ok(data) = Clip::load(bytes, old.transparent) else {
                    return Ok(I(0));
                };
                Some(data)
            } else {
                None
            };
            let Some(Panel::Animation(a)) = control(rt, h, id).and_then(|c| c.panel.as_deref_mut())
            else {
                return Ok(I(0));
            };
            if let Some(op) = a.update(widget, now) {
                ops.push(op)
            }
            match msg {
                1124 | 1127 => {
                    a.last = None;
                    a.start = now;
                    if let Some((step, frames)) = data {
                        a.step = step;
                        a.frames = frames;
                        a.range = [0, a.frames.len() - 1];
                        a.repeat = if a.autoplay { u32::MAX } else { 0 };
                    } else {
                        a.frames.clear();
                        a.repeat = 0;
                        ops.push(json!({"op":"set_bitmap","id":widget,"bitmap":null}));
                    }
                }
                1125 if !a.frames.is_empty() => {
                    let first = (l & 65535) as usize;
                    let last = (((l >> 16) & 65535) as usize).min(a.frames.len() - 1);
                    if last < first {
                        return Ok(I(0));
                    }
                    a.start = now;
                    a.last = None;
                    a.range = [first, last];
                    a.repeat = w as u32;
                }
                1126 => a.repeat = 0,
                1128 => result = (a.repeat != 0) as i64,
                _ => return Ok(I(0)),
            }
            if let Some(op) = a.update(widget, now) {
                ops.push(op)
            }
        }
        Panel::Pager(pager) => {
            let child = if msg == 5121 { l as u32 } else { pager.child };
            let size = local(child).map(|c| c.rect);
            if child != 0 && size.is_none() {
                return Ok(I(0));
            }
            let Some(Panel::Pager(g)) = control(rt, h, id).and_then(|c| c.panel.as_deref_mut())
            else {
                return Ok(I(0));
            };
            match msg {
                5121 => {
                    g.child = child;
                    g.pos = 0;
                }
                5122 => {}
                5124 => result = std::mem::replace(&mut g.color, l),
                5125 => return Ok(I(g.color)),
                5126 => result = std::mem::replace(&mut g.border, l.clamp(0, 65535)),
                5127 => return Ok(I(g.border)),
                5128 => g.pos = l,
                5129 => return Ok(I(g.pos)),
                5130 => result = std::mem::replace(&mut g.button, l.clamp(0, 65535)),
                5131 => return Ok(I(g.button)),
                5132 => return Ok(I(i64::from(if l == 0 { g.pos > 0 } else { g.pos < g.max }))),
                _ => return Ok(I(0)),
            }
            if let Some(mut r) = size {
                let inset = g.border as f32;
                let axis = g.axis;
                g.max = (r[axis + 2] - rect[axis + 2] + 2. * inset).max(0.) as i64;
                g.pos = g.pos.clamp(0, g.max);
                r[0] = rect[0] + inset;
                r[1] = rect[1] + inset;
                r[axis] -= g.pos as f32;
                ops.push(json!({"op":"set_rect","id":child,"rect":r}));
            }
        }
        Panel::Rebar(bar) => {
            let n = bar.bands.len();
            let mut band = None;
            let insert = matches!(msg, 1025 | 1034);
            let ansi = matches!(msg, 1025 | 1030 | 1053);
            match msg {
                1036 => return Ok(I(n as i64)),
                1037 => return Ok(I(bar.rows.len() as i64)),
                1038 => return Ok(I(bar.rows.get(i).copied().unwrap_or(0).into())),
                1040 => {
                    return Ok(I(bar
                        .bands
                        .iter()
                        .position(|b| b.data[13] == w as u32)
                        .map_or(-1, |i| i as i64)));
                }
                1044 | 1046 => return Ok(I(bar.colors[((msg - 1044) / 2) as usize])),
                1051 => return Ok(I(bar.rows.iter().sum::<u32>().into())),
                1033 if i < n => {
                    let r = bar.bands[i].rect;
                    return write(rt, l, &r);
                }
                1025 | 1034 | 1030 | 1035 | 1052 | 1053 => {
                    if (insert && n >= 120) || (!insert && i >= n) {
                        return Ok(I(0));
                    }
                    let mut data = blob::fields(rt, l)?;
                    if data.len() < 14 || data[0] < 56 {
                        return Ok(I(0));
                    }
                    let get = matches!(msg, 1052 | 1053);
                    let mut b = if insert {
                        Band::default()
                    } else {
                        bar.bands[i].clone()
                    };
                    let mask = data[1];
                    for (k, bit) in [
                        0, 0, 1, 2, 2, 0, 0, 8, 16, 32, 32, 64, 128, 256, 32, 32, 32, 512, 1024,
                        2048,
                    ]
                    .into_iter()
                    .enumerate()
                    .take(data.len().min(data[0] as usize / 4))
                    {
                        if mask & bit != 0 {
                            if get {
                                data[k] = b.data[k]
                            } else {
                                b.data[k] = data[k]
                            }
                        }
                    }
                    if get {
                        write(rt, l, &data)?;
                        if mask & 4 != 0 {
                            blob::put_field(rt, l, 20, data[5], data[6], ansi, &b.text)?;
                        }
                        return Ok(I(1));
                    }
                    if b.data[8] != 0 && local(b.data[8]).is_none() {
                        return Ok(I(0));
                    }
                    if mask & 4 != 0 {
                        b.text = blob::string_field(rt, l, data[5], ansi)?;
                        if b.text.len() > 4096 {
                            return Ok(I(0));
                        }
                    }
                    band = Some(b);
                }
                _ => {}
            }
            let Some(Panel::Rebar(b)) = control(rt, h, id).and_then(|c| c.panel.as_deref_mut())
            else {
                return Ok(I(0));
            };
            match msg {
                1025 | 1034 => b.bands.insert(i.min(n), band.unwrap()),
                1030 | 1035 => b.bands[i] = band.unwrap(),
                1026 if i < n => {
                    b.bands.remove(i);
                }
                1043 | 1045 => {
                    result = std::mem::replace(&mut b.colors[((msg - 1043) / 2) as usize], l)
                }
                1059 if i < n => {
                    if l != 0 {
                        b.bands[i].data[2] &= !8
                    } else {
                        b.bands[i].data[2] |= 8
                    }
                }
                1063 if i < n && (l as usize) < n => {
                    let a = b.bands.remove(i);
                    b.bands.insert(l as usize, a);
                }
                1068 if i < n => b.bands[i].data[11] = l as u32,
                _ => return Ok(I(0)),
            }
            b.layout(rect, &mut ops);
            let label = b
                .bands
                .iter()
                .filter(|b| b.data[2] & 8 == 0 && b.data[8] == 0)
                .map(|b| b.text.as_str())
                .collect::<Vec<_>>()
                .join("   ");
            ops.push(json!({"op":"set_text","id":widget,"text":label}));
        }
        Panel::Tips(tips) => {
            let ansi = matches!(msg, 1028 | 1032 | 1033 | 1035 | 1036 | 1056);
            let mut tool = None;
            let mut key = None;
            let title = if matches!(msg, 1056 | 1057) {
                Some(text(rt, param, ansi)?)
            } else {
                None
            };
            if msg == 1037 {
                return Ok(I(tips.tools.len() as i64));
            }
            if matches!(
                msg,
                1028 | 1029
                    | 1032
                    | 1033
                    | 1035
                    | 1036
                    | 1041
                    | 1074
                    | 1075
                    | 1077
                    | 1078
                    | 1080
                    | 1081
            ) {
                let mut data = blob::fields(rt, l)?;
                if data.len() < 10 || data[0] < 40 {
                    return Ok(I(0));
                }
                let k = data[3];
                key = Some(k);
                if matches!(msg, 1032 | 1077 | 1035 | 1080) {
                    let Some(t) = tips.tools.iter().find(|t| t.key == k) else {
                        return Ok(I(0));
                    };
                    let label = t.name.clone();
                    if matches!(msg, 1032 | 1077) {
                        data[1..9].copy_from_slice(&t.data[1..9]);
                        if data.len() > 10 {
                            data[10] = t.data[10];
                        }
                        write(rt, l, &data)?;
                    }
                    blob::put_field(
                        rt,
                        l,
                        36,
                        data[9],
                        if w > 0 { w as u32 } else { 65535 },
                        ansi,
                        &label,
                    )?;
                    return Ok(I(1));
                }
                if matches!(msg, 1028 | 1033 | 1036 | 1074 | 1078 | 1081) {
                    let name = blob::string_field(rt, l, data[9], ansi)?;
                    if name.len() > 4096 {
                        return Ok(I(0));
                    }
                    let target = if data[1] & 1 != 0 { k } else { data[2] };
                    let widget = local(target).map_or(0, |c| c.widget);
                    let mut fields = [0; 11];
                    let n = data.len().min(fields.len());
                    fields[..n].copy_from_slice(&data[..n]);
                    tool = Some(Tool {
                        key: k,
                        widget,
                        name,
                        data: fields,
                    });
                }
            }
            let Some(Panel::Tips(t)) = control(rt, h, id).and_then(|c| c.panel.as_deref_mut())
            else {
                return Ok(I(0));
            };
            let idx = t.tools.iter().position(|t| Some(t.key) == key);
            let mut show = t.current;
            match msg{
                1025=>t.enabled=w!=0,
                1028|1074 if idx.is_none()&&t.tools.len()<120=>t.tools.push(tool.unwrap()),
                1029|1075 if idx.is_some()=>{t.tools.remove(idx.unwrap());if show==key{show=None}}
                1033|1078 if idx.is_some()=>t.tools[idx.unwrap()]=tool.unwrap(),
                1036|1081 if idx.is_some()=>t.tools[idx.unwrap()].name=tool.unwrap().name,
                1041 if idx.is_some()=>{t.tracking=w!=0;show=key.filter(|_|t.tracking)}
                1042=>ops.push(json!({"op":"set_rect","id":widget,"rect":[l as i16,(l>>16)as i16,rect[2],rect[3]]})),
                1048=>{result=std::mem::replace(&mut t.width,l);if l>0{ops.push(json!({"op":"set_rect","id":widget,"rect":[rect[0],rect[1],rect[2].min(l as f32),rect[3]]}));}}
                1049=>return Ok(I(t.width)),
                1052=>{show=None;t.tracking=false;}
                1056|1057=>t.title=title.unwrap(),
                1058=>{show=t.tools.first().map(|t|t.key);t.tracking=true;}
                _=>return Ok(I(0))
            }
            t.show(widget, show, &mut ops)
        }
    }
    for op in ops {
        controls::publish(rt, h, op)
    }
    Ok(I(result))
}
