// SPDX-License-Identifier: MPL-2.0
//! win32dialog d2c94f61. TBM_* and PBM_* share WM_USER numbers.
//! SBM_* uses the same logical range as getScrollInfo, never widget units.
use super::*;
use Variant::Integer as I;

#[derive(Default)]
pub(in crate::edit_dialog) struct Range {
    track: bool,
    pub(in crate::edit_dialog) progress: bool,
    vertical: bool,
    step: i64,
    line: i64,
    page: Option<i64>,
    selection: [i64; 2],
    ticks: Vec<i64>,
    frequency: i64,
    state: i64,
    bar: i64,
    bg: i64,
    marquee: Option<(u64, u64)>,
    phase: u64,
}
fn color(value: i64, def: [u8; 4]) -> [u8; 4] {
    if value as u32 == 0xff000000 {
        return def;
    }
    let [r, g, b, _] = (value as u32).to_le_bytes();
    [r, g, b, 255]
}
fn unpack(v: i64) -> [i64; 2] {
    [v as i16 as i64, (v >> 16) as i16 as i64]
}
fn pack(a: i64, b: i64) -> i64 {
    (a & 65535) | ((b & 65535) << 16)
}
impl Range {
    pub(in crate::edit_dialog) fn new(class: &str, style: i64) -> Self {
        Self {
            track: class == "msctls_trackbar32",
            progress: class == "msctls_progress32",
            vertical: style & 4 != 0,
            step: 10,
            line: 1,
            state: 1,
            bar: 0xff000000,
            bg: 0xff000000,
            frequency: if style & 1 != 0 { 1 } else { 0 },
            ..Default::default()
        }
    }
    fn page(&self, s: &Scroll) -> i64 {
        self.page.unwrap_or(((s.max - s.min) / 5).max(1))
    }
}
pub(in crate::edit_dialog) fn paint(c: &mut Control, now: u64) -> Vec<serde_json::Value> {
    let r = &mut c.range;
    if !r.progress {
        return vec![];
    }
    let mut phase = 0;
    if let Some((start, interval)) = r.marquee {
        phase = now.saturating_sub(start) / interval % 41;
    }
    if !c.dirty && r.phase == phase {
        return vec![];
    }
    r.phase = phase;
    c.dirty = false;
    let [_, _, w, h] = c.rect;
    let s = &c.scroll;
    let value = (s.pos - s.min) as f32 / (s.max - s.min).max(1) as f32;
    let (offset, span) = if r.marquee.is_some() {
        (phase as f32 / 50., 0.2)
    } else {
        (0., value)
    };
    let rect = if r.vertical {
        [0., (1. - offset - span).max(0.) * h, w, h * span]
    } else {
        [w * offset, 0., w * span, h]
    };
    let base = 0x78000000 + 2 * (c.widget - 0x6e000000);
    let default = match r.state {
        2 => [190, 45, 45, 255],
        3 => [220, 166, 33, 255],
        _ => [30, 166, 87, 255],
    };
    let mut ops = vec![];
    for (i, (rect, fill)) in [
        ([0., 0., w, h], color(r.bg, [222, 225, 230, 255])),
        (rect, color(r.bar, default)),
    ]
    .into_iter()
    .enumerate()
    {
        let [x, y, width, height] = rect;
        ops.push(json!({"op":"put","widget":{"id":base+i as u32,"parent":c.widget,"rect":[x,y,width.max(1.),height.max(1.)],"visible":width>0.&&height>0.,"color":fill,"keyboard_focusable":false,"z":i}}));
    }
    ops
}
pub(in crate::edit_dialog) fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    wp: i64,
    lp: i64,
) -> Result<Variant> {
    let now = rt.host().now;
    let Some(c) = control(rt, h, id) else {
        return Ok(I(0));
    };
    let s = &mut c.scroll;
    let r = &mut c.range;
    let w = wp as i32 as i64;
    let l = lp as i32 as i64;
    let mut result = 0;
    if r.progress {
        match msg {
            0x401 | 0x406 => {
                result = pack(s.min, s.max);
                let [a, b] = if msg == 0x401 {
                    [lp & 65535, (lp >> 16) & 65535]
                } else {
                    [w, l]
                };
                s.min = a;
                s.max = b.max(a);
            }
            0x402 | 0x403 | 0x405 => {
                result = s.pos;
                s.pos = if msg == 0x402 {
                    w
                } else if msg == 0x403 {
                    s.pos + w
                } else {
                    s.pos + r.step
                };
                if msg == 0x405 && s.pos > s.max {
                    s.pos = s.min + (s.pos - s.max - 1) % (s.max - s.min + 1)
                }
            }
            0x404 => return Ok(I(std::mem::replace(&mut r.step, w))),
            0x407 => {
                let (a, b) = (s.min, s.max);
                if lp != 0 {
                    blob::write(
                        rt,
                        lp,
                        &[a, b]
                            .into_iter()
                            .flat_map(|x| (x as i32).to_le_bytes())
                            .collect::<Vec<_>>(),
                    )?
                }
                return Ok(I(if wp != 0 { a } else { b }));
            }
            0x408 => return Ok(I(s.pos)),
            0x409 => result = std::mem::replace(&mut r.bar, lp),
            0x2001 => result = std::mem::replace(&mut r.bg, lp),
            0x40a => {
                r.marquee = (wp != 0).then_some((now, if l <= 0 { 30 } else { l as u64 }));
                result = 1;
            }
            0x40d => return Ok(I(r.step)),
            0x40e => return Ok(I(r.bg)),
            0x40f => return Ok(I(r.bar)),
            0x410 if (1..=3).contains(&wp) => result = std::mem::replace(&mut r.state, wp),
            0x411 => return Ok(I(r.state)),
            _ => return Ok(I(0)),
        }
    } else if r.track {
        match msg {
            0x400 => return Ok(I(s.pos)),
            0x401 => return Ok(I(s.min)),
            0x402 => return Ok(I(s.max)),
            0x403 | 0x40f => {
                let automatic = if r.frequency > 0 {
                    (s.max - s.min - 1).max(0) / r.frequency
                } else {
                    0
                };
                let tick = if (0..automatic).contains(&wp) {
                    s.min + (wp + 1) * r.frequency
                } else if let Some(&v) = r.ticks.get(wp.saturating_sub(automatic) as usize) {
                    v
                } else {
                    return Ok(I(-1));
                };
                let length = c.rect[if c.vertical { 3 } else { 2 }];
                return Ok(I(if msg == 0x403 {
                    tick
                } else {
                    ((tick - s.min) as f32 * length / (s.max - s.min).max(1) as f32).round() as i64
                }));
            }
            0x404 => {
                if l <= s.min || l >= s.max || r.ticks.len() >= 65536 {
                    return Ok(I(0));
                }
                r.ticks.push(l);
                return Ok(I(1));
            }
            0x405 => s.pos = l,
            0x406 => {
                let [a, b] = unpack(l);
                s.min = a;
                s.max = b.max(a);
            }
            0x407 => {
                s.min = l;
                s.max = s.max.max(l);
            }
            0x408 => {
                s.max = l;
                s.min = s.min.min(l);
            }
            0x409 => {
                r.ticks.clear();
                r.frequency = 0;
            }
            0x40a => r.selection = unpack(l),
            0x40b => r.selection[0] = l,
            0x40c => r.selection[1] = l,
            0x410 => {
                return Ok(I(2
                    + r.ticks.len() as i64
                    + if r.frequency > 0 {
                        (s.max - s.min - 1).max(0) / r.frequency
                    } else {
                        0
                    }));
            }
            0x411 => return Ok(I(r.selection[0])),
            0x412 => return Ok(I(r.selection[1])),
            0x413 => r.selection = [0; 2],
            0x414 => r.frequency = w.max(0),
            0x415 => {
                result = r.page(s);
                r.page = (l >= 0).then_some(l);
            }
            0x416 => return Ok(I(r.page(s))),
            0x417 => return Ok(I(std::mem::replace(&mut r.line, l.max(0)))),
            0x418 => return Ok(I(r.line)),
            _ => return Ok(I(0)),
        }
    } else if c.slider {
        match msg {
            0xe0 => {
                result = s.pos;
                s.pos = w;
            }
            0xe1 => return Ok(I(s.pos)),
            0xe2 | 0xe6 => {
                s.min = w;
                s.max = l.max(w);
                s.page = s.page.min(s.max - s.min + 1);
            }
            0xe3 => {
                let (a, b) = (s.min, s.max);
                if wp != 0 {
                    blob::write(rt, wp, &(a as i32).to_le_bytes())?;
                }
                if lp != 0 {
                    blob::write(rt, lp, &(b as i32).to_le_bytes())?;
                }
                return Ok(I(0));
            }
            _ => return Ok(I(0)),
        }
    } else {
        return Ok(I(0));
    }
    s.pos = s.pos.clamp(s.min, s.last());
    let t = (s.pos - s.min) as f32 / (s.last() - s.min).max(1) as f32;
    c.checked = (t * 100.).round() as i64;
    c.dirty = true;
    let ops = if r.progress {
        paint(c, now)
    } else {
        vec![json!({"op":"set_value","id":c.widget,"value":t})]
    };
    for op in ops {
        publish(rt, h, op);
    }
    Ok(I(result))
}
