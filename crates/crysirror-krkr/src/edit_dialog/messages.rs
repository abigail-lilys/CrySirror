// SPDX-License-Identifier: MPL-2.0
//! WIN32Dialog.sendItemMessage. Edit indices and Blob buffers are UTF-16.
//! Keep the script view synchronous while host mutations await the next tick.
use super::*;
use Variant::{Integer as I, String as Str};

pub(super) struct Edit {
    spec: serde_json::Value,
    limit: usize,
    password: i64,
    selection: [usize; 2],
    modified: bool,
    undo: Option<(String, [usize; 2])>,
}
fn boundary(data: &[u16], i: usize) -> usize {
    let i = i.min(data.len());
    if i > 0 && i < data.len() && (0xdc00..=0xdfff).contains(&data[i]) {
        i - 1
    } else {
        i
    }
}
impl Edit {
    pub(super) fn new(spec: serde_json::Value, text: &str, style: i64) -> Self {
        Self {
            spec,
            limit: 65536,
            password: if style & 32 != 0 { 42 } else { 0 },
            selection: [text.encode_utf16().count(); 2],
            modified: false,
            undo: None,
        }
    }
    pub(super) fn reset(&mut self, text: &str) {
        self.selection = [text.encode_utf16().count(); 2];
        self.modified = false;
        self.undo = None;
    }
    pub(super) fn changed(&mut self, old: String, text: &str) {
        if old != text {
            self.undo = Some((old, self.selection));
            self.modified = true;
            self.selection = [text.encode_utf16().count(); 2];
        }
    }
}
fn write_string(rt: &mut Rt, token: i64, text: &[u16], terminated: bool) -> Result<Variant> {
    let bytes: Vec<_> = text
        .iter()
        .copied()
        .chain(terminated.then_some(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    blob::write(rt, token, &bytes)?;
    Ok(I(text.len() as i64))
}
pub(super) fn edit(
    rt: &mut Rt,
    owner: ObjectHandle,
    id: i64,
    msg: i64,
    wp: i64,
    lp: &Variant,
) -> Result<Variant> {
    let key = item_key(id);
    let text = rt.object_member(owner, &key).to_tjs_string()?;
    if msg == 0xc {
        set_item_text(rt, Some(owner), vec![I(id), lp.clone()])?;
        return Ok(I(1));
    }
    let data: Vec<_> = text.encode_utf16().collect();
    if msg == 0xe {
        return Ok(I(data.len() as i64));
    }
    if msg == 0xd {
        if wp <= 0 {
            return Ok(I(0));
        }
        return write_string(
            rt,
            lp.to_integer()?,
            &data[..boundary(&data, wp as usize - 1)],
            true,
        );
    }
    let c = control(rt, owner, id).ok_or_else(TjsError::invalid_param)?;
    let Some(edit) = &mut c.edit else {
        return Ok(I(0));
    };
    let widget = c.widget;
    let [anchor, head] = edit.selection.map(|i| boundary(&data, i));
    let (first, last) = (anchor.min(head), anchor.max(head));
    let mut result = 0;
    let mut update = None;
    let mut refresh = false;
    match msg {
        0xb0 => {
            if wp != 0 {
                blob::write(rt, wp, &(first as u32).to_le_bytes())?;
            }
            let end = lp.to_integer()?;
            if end != 0 {
                blob::write(rt, end, &(last as u32).to_le_bytes())?;
            }
            return Ok(I(if last > 65535 {
                -1
            } else {
                (first | (last << 16)) as i64
            }));
        }
        0xb1 => {
            let end = lp.to_integer()?;
            edit.selection = if wp < 0 {
                [head; 2]
            } else {
                [
                    boundary(&data, wp as usize),
                    if end < 0 {
                        data.len()
                    } else {
                        boundary(&data, end as usize)
                    },
                ]
            };
        }
        0xb8 => return Ok(I(edit.modified.into())),
        0xb9 => {
            edit.modified = wp != 0;
            return Ok(I(0));
        }
        0xba | 0xbb | 0xc1 | 0xc4 | 0xc9 => {
            let mut lines = vec![0];
            for (i, &u) in data.iter().enumerate() {
                if u == 10 || u == 13 && data.get(i + 1) != Some(&10) {
                    lines.push(i + 1);
                }
            }
            let pos = if wp < 0 { first } else { wp as usize };
            let row = lines.partition_point(|&n| n <= pos) - 1;
            if msg == 0xba {
                return Ok(I(lines.len() as i64));
            }
            if msg == 0xc9 {
                return Ok(I(row as i64));
            }
            let target = if msg == 0xc1 || wp < 0 {
                row
            } else {
                wp as usize
            };
            let Some(&at) = lines.get(target) else {
                return Ok(I(if msg == 0xc4 { 0 } else { -1 }));
            };
            if msg == 0xbb {
                return Ok(I(at as i64));
            }
            let mut end = lines.get(target + 1).copied().unwrap_or(data.len());
            while end > at && matches!(data[end - 1], 10 | 13) {
                end -= 1
            }
            if msg == 0xc1 {
                return Ok(I((end - at) as i64));
            }
            let token = lp.to_integer()?;
            let cap = blob::word(rt, token)? as usize;
            return write_string(
                rt,
                token,
                &data[at..boundary(&data, (at + cap).min(end))],
                false,
            );
        }
        0xc2 | 0x303 => {
            if c.readonly {
                return Ok(I(0));
            }
            let mut replace = if msg == 0x303 {
                vec![]
            } else {
                lp.to_tjs_string()?
                    .encode_utf16()
                    .take(65537)
                    .collect::<Vec<_>>()
            };
            let cap = edit.limit.saturating_sub(data.len() - (last - first));
            replace.truncate(boundary(&replace, cap));
            let mut buf = data;
            let pos = first + replace.len();
            buf.splice(first..last, replace);
            edit.undo = (wp != 0 || msg == 0x303).then_some((text.clone(), edit.selection));
            edit.modified = true;
            edit.selection = [pos; 2];
            update = Some(String::from_utf16_lossy(&buf));
        }
        0xc5 => {
            edit.limit = if wp <= 0 {
                65536
            } else {
                (wp as usize).min(65536)
            };
            refresh = true;
        }
        0xd5 => return Ok(I(edit.limit as i64)),
        0xc6 => return Ok(I(edit.undo.is_some().into())),
        0xc7 | 0x304 => {
            if c.readonly {
                return Ok(I(0));
            }
            let Some((old, sel)) = edit.undo.replace((text.clone(), edit.selection)) else {
                edit.undo = None;
                return Ok(I(0));
            };
            edit.selection = sel;
            edit.modified = true;
            update = Some(old);
            result = 1;
        }
        0xcd => {
            edit.undo = None;
            return Ok(I(0));
        }
        0xcc => {
            edit.password = wp & 65535;
            refresh = true;
        }
        0xd2 => return Ok(I(edit.password)),
        0xcf => {
            c.readonly = wp != 0;
            if let Some(style) = c.longs.get_mut(&-16) {
                *style = (*style & !0x800) | if c.readonly { 0x800 } else { 0 };
            }
            refresh = true;
            result = 1;
        }
        _ => return Ok(I(0)),
    }
    let [start, end] = edit.selection;
    let mut ops = vec![];
    if refresh {
        let spec = &mut edit.spec["widget"];
        spec["rect"] = json!(c.rect);
        spec["text"] = json!(text);
        spec["password"] = json!(edit.password != 0);
        spec["read_only"] = json!(c.readonly);
        spec["keyboard_focusable"] = json!(!c.readonly);
        spec["enabled"] = json!(c.enabled);
        spec["max_length"] = json!(edit.limit.max(text.chars().count()));
        ops.push(edit.spec.clone());
    }
    if let Some(value) = &update {
        ops.push(json!({"op":"set_text","id":widget,"text":value}));
    }
    if c.enabled && !c.readonly {
        ops.push(json!({"op":"set_text_selection","id":widget,"start":start,"end":end}));
    }
    if let Some(value) = update {
        rt.set_object_member(owner, &key, Str(value));
    }
    for op in ops {
        controls::publish(rt, owner, op);
    }
    Ok(I(result))
}
