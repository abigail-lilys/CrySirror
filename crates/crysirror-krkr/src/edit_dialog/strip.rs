// SPDX-License-Identifier: MPL-2.0
//! WC_HEADERW, WC_LINK and TOOLBARCLASSNAMEW in win32dialog/main.cpp.
//! Use local control IDs and copied HDITEM, LITEM and TBBUTTON fields.
use super::*;
use Variant::Integer as I;
const LIMIT: usize = 120;
#[derive(Default, Clone)]
struct Part {
    text: String,
    link: String,
    url: String,
    width: i32,
    fmt: u32,
    data: u32,
    image: u32,
    command: u32,
    style: u8,
    state: u8,
    string_id: u32,
}
#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Header,
    Link,
    Toolbar,
}
pub(super) struct Strip {
    kind: Kind,
    items: Vec<Part>,
    strings: Vec<String>,
    rendered: usize,
    size: [i32; 2],
    unicode: bool,
    pub(super) notice: Option<(i32, Vec<i64>)>,
}
impl Strip {
    pub(super) fn new(class: &str, text: &str) -> Result<Option<Self>> {
        let kind = match class {
            "sysheader32" => Kind::Header,
            "syslink" => Kind::Link,
            "toolbarwindow32" => Kind::Toolbar,
            _ => return Ok(None),
        };
        let mut s = Self {
            kind,
            items: vec![],
            strings: vec![],
            rendered: 0,
            size: [80, 26],
            unicode: true,
            notice: None,
        };
        s.reset(text)?;
        Ok(Some(s))
    }
    pub(super) fn reset(&mut self, text: &str) -> Result<()> {
        if self.kind != Kind::Link {
            return Ok(());
        }
        let xml = format!("<root>{text}</root>");
        let doc = roxmltree::Document::parse(&xml)
            .map_err(|_| TjsError::runtime("invalid SysLink text"))?;
        let mut items = vec![];
        for node in doc.root_element().children() {
            let label = node.text().unwrap_or_default();
            if label.is_empty() {
                continue;
            }
            if items.len() >= LIMIT {
                return Err(TjsError::runtime("SysLink item limit"));
            }
            let mut p = Part {
                text: label.to_owned(),
                width: ((label.chars().count().min(512) * 9 + 12) as i32).max(22),
                ..Default::default()
            };
            if node.tag_name().name().eq_ignore_ascii_case("a") {
                p.style = 1;
                p.state = 2;
                for attr in node.attributes() {
                    if attr.name().eq_ignore_ascii_case("id") {
                        p.link = attr.value().to_owned()
                    }
                    if attr.name().eq_ignore_ascii_case("href") {
                        p.url = attr.value().to_owned()
                    }
                }
            }
            items.push(p)
        }
        self.items = items;
        Ok(())
    }
    fn rect(&self, i: usize, height: i32) -> [i32; 4] {
        let left = self.items[..i].iter().map(|p| self.width(p)).sum::<i32>();
        [left, 0, left + self.width(&self.items[i]), height]
    }
    fn width(&self, item: &Part) -> i32 {
        if self.kind == Kind::Toolbar {
            if item.state & 8 != 0 {
                0
            } else if item.style & 1 != 0 {
                8
            } else {
                self.size[0]
            }
        } else {
            item.width
        }
    }
}
fn litem(item: &Part, index: usize, mask: u32, state_mask: u32) -> Vec<u8> {
    let mut out = [
        mask,
        index as u32,
        item.state as u32 & state_mask,
        state_mask,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect::<Vec<_>>();
    for (bit, s, n) in [(4, &item.link, 48), (8, &item.url, 2084)] {
        let len = out.len() + 2 * n;
        if mask & bit != 0 {
            out.extend(s.encode_utf16().take(n - 1).flat_map(u16::to_le_bytes))
        }
        out.resize(len, 0);
    }
    out
}
pub(super) fn paint(c: &mut Control, font: &str) -> Vec<serde_json::Value> {
    let base = lists::base(c);
    let mut ops = vec![];
    let Some(s) = &mut c.strip else { return ops };
    for slot in s.items.len()..s.rendered {
        ops.push(json!({"op":"remove","id":base+slot as u32}))
    }
    for (i, p) in s.items.iter().enumerate() {
        let id = base + i as u32;
        let [x, y, right, bottom] = s.rect(i, c.rect[3] as i32);
        if right <= x {
            ops.push(json!({"op":"remove","id":id}));
            continue;
        }
        let (click, enabled, active) = match s.kind {
            Kind::Link => (p.style != 0, p.state & 2 != 0, p.state & 4 != 0),
            Kind::Header => (true, true, false),
            Kind::Toolbar => (p.style & 1 == 0, p.state & 4 != 0, p.state & 3 != 0),
        };
        let color = if active {
            [155, 191, 238, 255]
        } else {
            [236, 240, 247, 255]
        };
        let ink = if s.kind == Kind::Link && click {
            [25, 72, 180, 255]
        } else {
            [24, 31, 41, 255]
        };
        ops.push(json!({"op":"put","widget":{"id":id,"parent":c.widget,"kind":if click{"button"}else{"label"},
        "rect":[x,y,right-x,bottom],"text":p.text,"font":font,"text_size":14,"text_inset":[4,2],"color":color,
        "text_color":ink,"enabled":enabled&&c.enabled,"keyboard_focusable":click,"keyboard_activation":click}}));
    }
    s.rendered = s.items.len();
    ops
}
pub(super) fn input(c: &mut Control, events: &[UiEvent]) -> Option<i64> {
    let b = lists::base(c);
    let s = c.strip.as_mut()?;
    let i = events
        .iter()
        .filter(|e| e.kind == "activate")
        .find_map(|e| {
            e.widget
                .id
                .checked_sub(b)
                .filter(|&n| (n as usize) < s.items.len())
        })? as usize;
    c.dirty = true;
    match s.kind {
        Kind::Header => {
            s.notice = Some((if s.unicode { -322 } else { -302 }, vec![i as i64, 0, 0]))
        }
        Kind::Toolbar => {
            let p = &mut s.items[i];
            if p.style & 1 != 0 || p.state & 12 != 4 {
                return None;
            }
            if p.style & 2 != 0 {
                p.state ^= 1;
            }
            return Some((p.command & 65535) as i64);
        }
        Kind::Link => {
            let n = s.items[..i].iter().filter(|p| p.style != 0).count();
            let p = &s.items[i];
            if p.style == 0 || p.state & 2 == 0 {
                return None;
            }
            let words = litem(p, n, 15, u32::MAX)
                .chunks_exact(4)
                .map(|v| i64::from(u32::from_le_bytes(v.try_into().unwrap())))
                .collect();
            s.notice = Some((-2, words));
        }
    }
    Some(c.id)
}
fn put(rt: &mut Rt, ptr: i64, data: &[u32]) -> Result<Variant> {
    blob::write(
        rt,
        ptr,
        &data
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    )?;
    Ok(I(1))
}
fn str_input(rt: &Rt, ptr: i64, ansi: bool) -> Result<String> {
    if ptr == 0 {
        return Ok(String::new());
    }
    let s = blob::string_field(rt, ptr, ptr as u32, ansi)?;
    if s.len() > 65536 {
        return Err(TjsError::runtime("control text limit"));
    }
    Ok(s)
}
pub(super) fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    l: i64,
) -> Result<Variant> {
    let kind = control(rt, h, id)
        .and_then(|c| c.strip.as_ref())
        .ok_or_else(TjsError::invalid_param)?
        .kind;
    let ansi = matches!(msg, 1044 | 1045 | 1052 | 1069 | 4609 | 4611 | 4612);
    let mut fields = if matches!(msg, 4609 | 4611 | 4612 | 4618..=4620 | 4614 | 1794 | 1795) {
        blob::fields(rt, l)?
    } else {
        vec![]
    };
    // LITEM carries the strings inline. Validate both fields before mutating
    // the control so a truncated packet cannot apply a partial update.
    let mut link_fields = [None, None];
    if kind == Kind::Link && msg == 1794 && fields.len() >= 4 {
        let bytes = blob::bytes(rt, l)?;
        for (slot, bit, range) in [(0, 4, 16..112), (1, 8, 112..4280)] {
            if fields[0] & bit != 0 {
                let Some(field) = bytes.get(range) else {
                    return Ok(I(0));
                };
                let units = field
                    .chunks_exact(2)
                    .map(|v| u16::from_le_bytes([v[0], v[1]]))
                    .take(field.len() / 2 - 1)
                    .take_while(|&u| u != 0)
                    .collect::<Vec<_>>();
                link_fields[slot] = Some(String::from_utf16_lossy(&units));
            }
        }
    }
    let mut new_parts = vec![];
    if kind == Kind::Header && matches!(msg, 4609 | 4611 | 4612 | 4618..=4620) {
        if fields.len() < 7 {
            return Ok(I(0));
        }
        if fields[0] & 2 != 0 && !matches!(msg, 4611 | 4619) {
            let text = blob::string_field(rt, l, fields[2], ansi)?;
            if text.len() > 65536 {
                return Ok(I(0));
            }
            new_parts.push(Part {
                text,
                ..Default::default()
            })
        }
    }
    if kind == Kind::Toolbar && matches!(msg, 1044 | 1045 | 1091 | 1092) {
        let count = if matches!(msg, 1044 | 1092) {
            w as usize
        } else {
            1
        };
        if count > LIMIT {
            return Ok(I(0));
        }
        let bytes = blob::bytes(rt, l)?;
        if bytes.len() < count * 20 {
            return Ok(I(0));
        }
        for part in bytes.chunks_exact(20).take(count) {
            let read = |at: usize| u32::from_le_bytes(part[at..at + 4].try_into().unwrap());
            let string_id = read(16);
            let text = if string_id >= 0x80000000 && string_id != u32::MAX {
                blob::string_field(rt, l, string_id, ansi)?
            } else {
                String::new()
            };
            new_parts.push(Part {
                command: read(4),
                image: read(0),
                state: part[8],
                style: part[9],
                data: read(12),
                string_id,
                text,
                ..Default::default()
            })
        }
    }
    let string = if matches!(msg, 1052 | 1101) {
        Some(str_input(rt, l, ansi)?)
    } else {
        None
    };
    let c = control(rt, h, id).ok_or_else(TjsError::invalid_param)?;
    let s = c.strip.as_mut().ok_or_else(TjsError::invalid_param)?;
    let i = w as usize;
    let n = s.items.len();
    let height = c.rect[3] as i32;
    if msg == 8197 {
        return Ok(I(std::mem::replace(&mut s.unicode, w != 0) as i64));
    }
    if msg == 8198 {
        return Ok(I(s.unicode as i64));
    }
    let mut result = 1;
    match (kind, msg) {
        (Kind::Link, 1793) => {
            let width = s.items.iter().map(|p| p.width).sum::<i32>();
            if l != 0 {
                put(rt, l, &[width as u32, height as u32])?;
            }
            return Ok(I(height.into()));
        }
        (Kind::Link, 1794 | 1795) if fields.len() >= 4 => {
            let Some(item) = s
                .items
                .iter_mut()
                .filter(|p| p.style != 0)
                .nth(fields[1] as usize)
            else {
                return Ok(I(0));
            };
            if msg == 1795 {
                let data = litem(item, fields[1] as usize, fields[0], fields[3]);
                blob::write(rt, l, &data)?;
                return Ok(I(1));
            }
            let [link, url] = link_fields;
            if let Some(link) = link {
                item.link = link;
            }
            if let Some(url) = url {
                item.url = url;
            }
            if fields[0] & 2 != 0 {
                let mask = fields[3] as u8;
                item.state = (item.state & !mask) | (fields[2] as u8 & mask);
            }
        }
        (Kind::Header, 4608) | (Kind::Toolbar, 1048) => return Ok(I(n as i64)),
        (Kind::Header, 4610) | (Kind::Toolbar, 1046) => {
            if i >= n {
                return Ok(I(0));
            }
            s.items.remove(i);
        }
        (Kind::Header, 4615) | (Kind::Toolbar, 1053) => {
            if i >= n {
                return Ok(I(0));
            }
            let r = s.rect(i, height);
            return put(rt, l, &r.map(|v| v as u32));
        }
        (Kind::Header, 4614) if fields.len() >= 4 => {
            let (x, y) = (fields[0] as i32, fields[1] as i32);
            let hit = (0..n).find(|&i| {
                let [a, _, b, _] = s.rect(i, height);
                (a..b).contains(&x) && (0..height).contains(&y)
            });
            fields[2] = if hit.is_some() { 2 } else { 1 };
            fields[3] = hit.map_or(u32::MAX, |i| i as u32);
            put(rt, l, &fields)?;
            return Ok(I(hit.map_or(-1, |i| i as i64)));
        }
        (Kind::Header, 4609 | 4611 | 4612 | 4618..=4620) => {
            let insert = matches!(msg, 4609 | 4618);
            let get = matches!(msg, 4611 | 4619);
            let idx = if insert { i.min(n) } else { i };
            if insert {
                if n >= LIMIT {
                    return Ok(I(-1));
                }
                result = idx as i64;
                s.items.insert(
                    idx,
                    Part {
                        width: 80,
                        ..Default::default()
                    },
                );
            }
            let Some(p) = s.items.get_mut(idx) else {
                return Ok(I(0));
            };
            let mask = fields[0];
            if mask & 1 != 0 {
                if get {
                    fields[1] = p.width as u32
                } else {
                    p.width = (fields[1] as i32).clamp(0, 65535)
                }
            }
            for (flag, slot, target) in [
                (4, 5, &mut p.fmt),
                (8, 6, &mut p.data),
                (32, 7, &mut p.image),
            ] {
                if mask & flag != 0 && fields.len() > slot {
                    if get {
                        fields[slot] = *target
                    } else {
                        *target = fields[slot]
                    }
                }
            }
            if get {
                let text = p.text.clone();
                put(rt, l, &fields)?;
                if mask & 2 != 0 {
                    blob::put_field(rt, l, 8, fields[2], fields[4], ansi, &text)?;
                }
                return Ok(I(1));
            }
            if let Some(t) = new_parts.pop() {
                p.text = t.text
            }
        }
        (Kind::Toolbar, 1054) => return Ok(I((w == 20) as i64)),
        (Kind::Toolbar, 1055) => {
            s.size = [(l & 65535).max(1) as i32, ((l >> 16) & 65535).max(1) as i32]
        }
        (Kind::Toolbar, 1082) => return Ok(I(i64::from(s.size[0]) | (i64::from(s.size[1]) << 16))),
        (Kind::Toolbar, 1052 | 1101) if w == 0 && s.strings.len() < 4096 => {
            result = s.strings.len() as i64;
            s.strings.push(string.unwrap());
        }
        (Kind::Toolbar, 1044 | 1045 | 1091 | 1092) => {
            if n + new_parts.len() > LIMIT {
                return Ok(I(0));
            }
            let idx = if matches!(msg, 1044 | 1092) {
                n
            } else {
                i.min(n)
            };
            for p in &mut new_parts {
                if let Some(text) = s.strings.get(p.string_id as usize) {
                    p.text = text.clone();
                }
            }
            s.items.splice(idx..idx, new_parts);
        }
        (Kind::Toolbar, 1047) if i < n => {
            let p = &s.items[i];
            let data = [
                p.image,
                p.command,
                p.state as u32 | (p.style as u32) << 8,
                p.data,
                p.string_id,
            ];
            return put(rt, l, &data);
        }
        (Kind::Toolbar, 1066) if i < n => s.items[i].command = l as u32,
        (Kind::Toolbar, 1106) if i < n && (l as usize) < n => {
            let p = s.items.remove(i);
            s.items.insert(l as usize, p);
        }
        (Kind::Toolbar, 1107) => {
            let width = s.items.iter().map(|p| s.width(p)).sum::<i32>();
            let size = [width as u32, s.size[1] as u32];
            return put(rt, l, &size);
        }
        (Kind::Toolbar, 1025..=1029 | 1033..=1037 | 1041 | 1042 | 1049 | 1069 | 1075 | 1099) => {
            let idx = s.items.iter().position(|p| p.command == w as u32);
            let Some(idx) = idx else {
                return Ok(I(if matches!(msg, 1042 | 1049 | 1069 | 1099) {
                    -1
                } else {
                    0
                }));
            };
            if msg == 1075 {
                let r = s.rect(idx, height);
                return put(rt, l, &r.map(|v| v as u32));
            }
            let p = &mut s.items[idx];
            match msg {
                1041 => p.state = l as u8,
                1042 => return Ok(I(p.state.into())),
                1049 => return Ok(I(idx as i64)),
                1069 | 1099 => {
                    let text = p.text.clone();
                    return Ok(I(blob::put_field(
                        rt,
                        l,
                        0,
                        l as u32,
                        u32::MAX,
                        ansi,
                        &text,
                    )?));
                }
                _ => {
                    let mask = [4, 1, 2, 8, 16][((msg - 1025) % 8) as usize];
                    if msg >= 1033 {
                        return Ok(I((p.state & mask != 0) as i64));
                    }
                    if l & 65535 == 0 {
                        p.state &= !mask
                    } else {
                        p.state |= mask
                    }
                }
            }
        }
        _ => return Ok(I(0)),
    }
    c.dirty = true;
    Ok(I(result))
}
