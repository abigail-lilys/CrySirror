// SPDX-License-Identifier: MPL-2.0
//! TCM_* messages. The script ABI uses a 28-byte TCITEM even on 64-bit hosts.
use super::*;
#[derive(Default)]
pub(in crate::edit_dialog) struct Tab {
    pub(super) state: u32,
    pub(super) param: u32,
    image: u32,
}
#[derive(Default)]
pub(in crate::edit_dialog) struct Tabs {
    pub(in crate::edit_dialog) items: Vec<Tab>,
    size: Option<[u16; 2]>,
    pub(super) inset: Option<[u16; 2]>,
    min_width: Option<u16>,
    ext: u32,
    ansi: bool,
}
impl Tabs {
    pub(super) fn width(&self) -> f32 {
        self.size.unwrap_or([64, 26])[0]
            .max(self.min_width.unwrap_or(0))
            .max(1) as f32
    }
    pub(super) fn height(&self, c: &Control) -> f32 {
        c.rect[3].min(self.size.unwrap_or([64, 26])[1].max(1) as f32)
    }
    pub(super) fn actual_width(&self, c: &Control) -> f32 {
        let slots = tab_capacity(c);
        let count = c.items.len().saturating_sub(c.list.top).min(slots);
        let arrow = if c.items.len() > slots {
            (c.rect[2] / 4.).min(20.)
        } else {
            0.
        };
        let fit = (c.rect[2] - 2. * arrow) / count.max(1) as f32;
        if self.size.is_some() {
            fit.min(self.width())
        } else {
            fit
        }
    }
}
pub(in crate::edit_dialog) fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    l: i64,
) -> Result<Variant> {
    let item = matches!(msg,0x1305..=0x1307|0x133c..=0x133e);
    let insert = matches!(msg, 0x1307 | 0x133e);
    let get = matches!(msg, 0x1305 | 0x133c);
    let ansi = msg <= 0x1307;
    let mut a = if item || matches!(msg, 0x1328 | 0x130d) {
        blob::fields(rt, l)?
    } else {
        vec![]
    };
    let mut label = None;
    if item {
        if a.len() < 7 {
            return Err(TjsError::runtime("short TCITEM"));
        }
        if !get && a[0] & 1 != 0 {
            label = Some(blob::string_field(rt, l, a[3], ansi)?);
        }
    }
    let c = control(rt, h, id).ok_or_else(TjsError::invalid_param)?;
    let n = c.items.len();
    let mut i = w as usize;
    let mut result = 1;
    let t = &c.list.tabs;
    let pair = [l as u16, (l >> 16) as u16];
    match msg {
        0x1304 => return Ok(I(n as i64)),
        0x130b | 0x132f => return Ok(I(c.selected)),
        0x1308 | 0x1309 | 0x130c | 0x1330 => {
            if msg == 0x1308 && i >= n {
                return Ok(I(0));
            }
            let op = match msg {
                0x1308 => "deleteTab",
                0x1309 => "deleteAllTab",
                _ => "setCurSel",
            };
            let old = controls::call(rt, Some(h), vec![I(id), I(w)], op)?;
            return Ok(if msg <= 0x1309 { I(1) } else { old });
        }
        0x130a | 0x130d => {
            let width = t.actual_width(c);
            let height = t.height(c);
            let arrow = if n > tab_capacity(c) {
                (c.rect[2] / 4.).min(20.)
            } else {
                0.
            };
            if msg == 0x130a {
                if i >= n {
                    return Ok(I(0));
                }
                let x = arrow + (i as f32 - c.list.top as f32) * width;
                view::put(
                    rt,
                    l,
                    &[
                        x.round() as i32 as u32,
                        0,
                        (x + width).round() as i32 as u32,
                        height.round() as u32,
                    ],
                )?;
            } else {
                if a.len() < 3 {
                    return Err(TjsError::runtime("short TCHITTESTINFO"));
                }
                let x = a[0] as i32 as f32 - arrow;
                let slot = (x / width) as usize;
                let valid = x >= 0.
                    && (a[1] as f32) < height
                    && slot < tab_capacity(c)
                    && slot < n.saturating_sub(c.list.top);
                result = if valid {
                    (slot + c.list.top) as i64
                } else {
                    -1
                };
                a[2] = if valid { 4 } else { 1 };
                view::put(rt, l, &a)?;
            }
            return Ok(I(result));
        }
        0x1328 => {
            if a.len() < 4 {
                return Err(TjsError::runtime("short RECT"));
            }
            let sign = if w != 0 { -1i32 } else { 1 };
            for (v, delta) in a.iter_mut().zip([2, t.height(c) as i32 + 2, -2, -2]) {
                *v = v.wrapping_add_signed(delta * sign)
            }
            view::put(rt, l, &a)?;
            return Ok(I(0));
        }
        0x1329 => {
            let [x, y] = t.size.unwrap_or([64, 26]);
            result = x as i64 + ((y as i64) << 16);
            c.list.tabs.size = Some(pair)
        }
        0x132b => c.list.tabs.inset = Some(pair),
        0x132c => return Ok(I((n != 0).into())),
        0x1331 => {
            result = t.min_width.map_or(-1, i64::from);
            c.list.tabs.min_width = (l as i32 >= 0).then_some(l as u16)
        }
        0x1332 => {
            for (j, e) in c.list.tabs.items.iter_mut().enumerate() {
                if w == 0 || j as i64 != c.selected {
                    e.state &= !1
                }
            }
        }
        0x1333 if i < n => {
            let state = &mut c.list.tabs.items[i].state;
            *state = (*state & !2) | if l as u16 != 0 { 2 } else { 0 }
        }
        0x1334 => {
            result = t.ext.into();
            let mask = if w == 0 { !0 } else { w as u32 };
            c.list.tabs.ext = (t.ext & !mask) | (l as u32 & mask)
        }
        0x1335 => return Ok(I(t.ext.into())),
        0x2005 => {
            result = (!t.ansi).into();
            c.list.tabs.ansi = w == 0
        }
        0x2006 => return Ok(I((!t.ansi).into())),
        _ if item => {
            if insert {
                if n >= 1024 || (w as i32) < 0 {
                    return Ok(I(-1));
                }
                i = i.min(n);
                c.items.insert(i, String::new());
                c.list.tabs.items.insert(
                    i,
                    Tab {
                        image: u32::MAX,
                        ..Default::default()
                    },
                );
                if c.selected >= i as i64 {
                    c.selected += 1
                } else if c.selected < 0 {
                    c.selected = 0
                }
                result = i as i64;
            }
            let Some(entry) = c.list.tabs.items.get_mut(i) else {
                return Ok(I(0));
            };
            if get {
                if a[0] & 16 != 0 {
                    a[1] = entry.state & a[2]
                }
                if a[0] & 2 != 0 {
                    a[5] = entry.image
                }
                if a[0] & 8 != 0 {
                    a[6] = entry.param
                }
                let label = c.items[i].clone();
                view::put(rt, l, &a)?;
                if a[0] & 1 != 0 {
                    blob::put_field(rt, l, 12, a[3], a[4], ansi, &label)?;
                }
                return Ok(I(1));
            }
            if a[0] & 16 != 0 {
                entry.state = (entry.state & !a[2]) | (a[1] & a[2])
            }
            if a[0] & 2 != 0 {
                entry.image = a[5]
            }
            if a[0] & 8 != 0 {
                entry.param = a[6]
            }
            if let Some(text) = label {
                c.items[i] = text
            }
        }
        _ => return Ok(I(0)),
    }
    reveal_tab(c);
    c.dirty = true;
    let text = c
        .items
        .get(c.selected as usize)
        .cloned()
        .unwrap_or_default();
    rt.set_object_member(h, item_key(id), Variant::String(text));
    Ok(I(result))
}
