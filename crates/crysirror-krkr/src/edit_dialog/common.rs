// SPDX-License-Identifier: MPL-2.0
//! Common controls registered in win32dialog d2c94f61, main.cpp:2448.
//! Message numbers and 32-bit structures use the Win32 common-controls ABI.
//! The VM's Blob tokens are the only addresses these messages can dereference.
use super::*;
use Variant::{Integer as I, String as S};
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, Timelike};

#[derive(Default)]
pub(super) enum Common {
    #[default]
    None,
    Ip([(u8, u8); 4]),
    Key {
        key: i64,
        invalid: i64,
        mods: i64,
    },
    Spin {
        base: i64,
        buddy: i64,
        reverse: bool,
    },
    Status {
        edges: Vec<i32>,
        parts: std::collections::BTreeMap<u8, (String, i64)>,
        simple: bool,
    },
    Date(Calendar),
    Combo(i64),
}
pub(super) struct Calendar {
    picker: bool,
    current: Option<NaiveDateTime>,
    today: NaiveDateTime,
    bounds: [Option<NaiveDateTime>; 2],
    end: NaiveDateTime,
    days: i64,
    first_day: i64,
    format: String,
    delta: i64,
    page: Option<NaiveDate>,
    anchor: Option<NaiveDateTime>,
    notice: Option<(i32, Vec<i64>)>,
    painted: bool,
}
impl Common {
    pub(super) fn new(name: &str, text: &mut String) -> Self {
        match name {
            "sysipaddress32" => Self::Ip([(0, 255); 4]),
            "msctls_hotkey32" => Self::Key {
                key: 0,
                invalid: 0,
                mods: 0,
            },
            "msctls_updown32" => Self::Spin {
                base: 10,
                buddy: 0,
                reverse: false,
            },
            "msctls_statusbar32" => Self::Status {
                edges: vec![-1],
                parts: [(0, (text.clone(), 0))].into_iter().collect(),
                simple: false,
            },
            "comboboxex32" => Self::Combo(0),
            "sysmonthcal32" | "sysdatetimepick32" => {
                let now = Local::now().naive_local();
                let date = Calendar {
                    picker: name == "sysdatetimepick32",
                    current: Some(now),
                    end: now,
                    today: now,
                    bounds: [None, None],
                    days: 7,
                    first_day: 0,
                    format: String::new(),
                    delta: 0,
                    page: None,
                    anchor: None,
                    notice: None,
                    painted: false,
                };
                *text = date.label();
                Self::Date(date)
            }
            _ => Self::None,
        }
    }
    pub(super) fn commit_text(&mut self, value: &str) -> Option<String> {
        let Self::Key { key, invalid, mods } = self else {
            return None;
        };
        let mut shift = 0;
        let mut code = 0;
        for part in value.split('+').map(|v| v.trim().to_ascii_uppercase()) {
            match part.as_str() {
                "SHIFT" => shift |= 1,
                "CTRL" | "CONTROL" => shift |= 2,
                "ALT" => shift |= 4,
                k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => {
                    code = k.as_bytes()[0] as i64
                }
                k if k.starts_with('F') => {
                    code = 111
                        + k[1..]
                            .parse::<i64>()
                            .ok()
                            .filter(|v| (1..=24).contains(v))?
                }
                "" => (),
                _ => return None,
            }
        }
        let mask = [1, 2, 4, 16, 8, 32, 64, 128][shift];
        let flags = if *invalid & mask != 0 {
            *mods & 7
        } else {
            shift as i64
        };
        *key = if code == 0 { 0 } else { code | flags << 8 };
        Some(hotkey(*key))
    }
    pub(super) fn notice(&mut self) -> Option<(i32, Vec<i64>)> {
        if let Self::Date(cal) = self {
            cal.notice.take()
        } else {
            None
        }
    }
}
fn write(rt: &mut Rt, ptr: i64, words: &[i32]) -> Result<()> {
    blob::write(
        rt,
        ptr,
        &words
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    )
}
fn read_date(words: &[u32]) -> Option<NaiveDateTime> {
    let [a, b, c, d, ..] = *words else {
        return None;
    };
    let year = (a & 65535) as i32;
    if year < 1601 || year > 9999 {
        return None;
    }
    NaiveDate::from_ymd_opt(year, a >> 16, b >> 16)?.and_hms_milli_opt(
        c & 65535,
        c >> 16,
        d & 65535,
        d >> 16,
    )
}
fn encode(d: Option<NaiveDateTime>) -> [i32; 4] {
    let Some(t) = d else { return [0; 4] };
    [
        t.year() as u32 | (t.month() << 16),
        t.weekday().num_days_from_sunday() | (t.day() << 16),
        t.hour() | (t.minute() << 16),
        t.second() | ((t.nanosecond() / 1_000_000) << 16),
    ]
    .map(|x| x as i32)
}
impl Calendar {
    fn valid(&self, d: NaiveDateTime) -> bool {
        d.year() <= 9999
            && self.bounds[0].is_none_or(|v| d >= v)
            && self.bounds[1].is_none_or(|v| d <= v)
    }
    fn label(&self) -> String {
        let Some(cur) = self.current else {
            return String::new();
        };
        if self.picker && !self.format.is_empty() {
            let mut input = self.format.chars().peekable();
            let mut quoted = false;
            let mut out = String::new();
            while let Some(c) = input.next() {
                if c == '\'' {
                    if input.next_if_eq(&c).is_some() {
                        out.push(c)
                    } else {
                        quoted = !quoted
                    }
                    continue;
                }
                if quoted {
                    out.push(c);
                    continue;
                }
                let mut n = 1;
                while input.next_if_eq(&c).is_some() {
                    n += 1
                }
                let token = match (c, n) {
                    ('d', 1) => "%-d",
                    ('d', 2) => "%d",
                    ('d', 3) => "%a",
                    ('d', _) => "%A",
                    ('M', 1) => "%-m",
                    ('M', 2) => "%m",
                    ('M', 3) => "%b",
                    ('M', _) => "%B",
                    ('y', 1) => "%-y",
                    ('y', 2) => "%y",
                    ('y', _) => "%Y",
                    ('h', 1) => "%-I",
                    ('h', _) => "%I",
                    ('H', 1) => "%-H",
                    ('H', _) => "%H",
                    ('m', 1) => "%-M",
                    ('m', _) => "%M",
                    ('s', 1) => "%-S",
                    ('s', _) => "%S",
                    ('t', 1) => {
                        out.push(if cur.hour() < 12 { 'A' } else { 'P' });
                        continue;
                    }
                    ('t', _) => "%p",
                    _ => {
                        out.extend(std::iter::repeat_n(c, n));
                        continue;
                    }
                };
                out.push_str(&cur.format(token).to_string());
            }
            return out;
        }
        if !self.picker && cur.date() != self.end.date() {
            format!("{} – {}", cur.date(), self.end.date())
        } else {
            cur.date().to_string()
        }
    }
}
fn hotkey(n: i64) -> String {
    let mut out = String::new();
    for (mask, s) in [(512, "Ctrl+"), (256, "Shift+"), (1024, "Alt+")] {
        if n & mask != 0 {
            out.push_str(s)
        }
    }
    match n & 255 {
        0 => return String::new(),
        k @ (48..=57 | 65..=90) => out.push(k as u8 as char),
        k @ 112..=135 => out.push_str(&format!("F{}", k - 111)),
        k => out.push_str(&format!("VK {k:02X}")),
    }
    out
}
pub(super) fn message(
    rt: &mut Rt,
    h: ObjectHandle,
    id: i64,
    msg: i64,
    w: i64,
    param: &Variant,
) -> Result<Variant> {
    let text = rt.object_member(h, &item_key(id)).to_tjs_string()?;
    let lp = || param.to_integer();
    let picker = matches!(
        control(rt, h, id).map(|c| &c.common),
        Some(Common::Date(Calendar { picker: true, .. }))
    );
    let format = if picker && matches!(msg, 4101 | 4146) {
        let s = panels::text(rt, param, msg == 4101)?;
        if s.len() > 1024 {
            return Ok(I(0));
        }
        Some(s)
    } else {
        None
    };
    let needs_data = match control(rt, h, id).map(|c| &c.common) {
        Some(Common::Date(_)) if picker => (msg == 4098 && w == 0) || (msg == 4100 && w != 0),
        Some(Common::Date(_)) => matches!(msg, 4098 | 4102 | 4108 | 4114),
        Some(Common::Combo(_)) => matches!(msg, 1028 | 1035 | 1036 | 1037 | 1025 | 1029),
        _ => false,
    };
    let words = if needs_data && lp()? != 0 {
        blob::fields(rt, lp()?)?
    } else {
        Vec::new()
    };
    let c = control(rt, h, id).ok_or_else(TjsError::invalid_param)?;
    let widget = c.widget;
    let mut result = 1;
    let label = match &mut c.common {
        Common::None => return Ok(I(0)),
        Common::Ip(ranges) => match msg {
            1124 => String::new(),
            1125 => u32::to_be_bytes(lp()? as u32)
                .into_iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("."),
            1126 => {
                let mut parts = [0u8; 4];
                let mut count = 0;
                for (i, s) in text.split('.').take(4).enumerate() {
                    if let Ok(v) = s.parse::<u8>() {
                        parts[i] = v.clamp(ranges[i].0, ranges[i].1);
                        count += 1;
                    }
                }
                write(rt, lp()?, &[i32::from_be_bytes(parts)])?;
                return Ok(I(count));
            }
            1127 if (0..4).contains(&w) => {
                let [lo, hi] = (lp()? as u16).to_le_bytes();
                if hi < lo {
                    return Ok(I(0));
                }
                ranges[w as usize] = (lo, hi);
                return Ok(I(1));
            }
            1128 => {
                controls::publish(rt, h, json!({"op":"focus","id":widget}));
                return Ok(I(0));
            }
            1129 => return Ok(I(text.trim_matches('.').is_empty() as i64)),
            _ => return Ok(I(0)),
        },
        Common::Key { key, invalid, mods } => match msg {
            1025 => {
                *key = w & 65535;
                hotkey(*key)
            }
            1026 => return Ok(I(*key)),
            1027 => {
                *invalid = w;
                *mods = lp()?;
                return Ok(I(0));
            }
            _ => return Ok(I(0)),
        },
        Common::Spin {
            base,
            buddy,
            reverse,
        } => {
            let s = &mut c.scroll;
            let l = lp()?;
            let (lower, upper) = if *reverse {
                (s.max, s.min)
            } else {
                (s.min, s.max)
            };
            match msg {
                1125 | 1135 => {
                    let (a, b) = if msg == 1125 {
                        ((l >> 16) as i16 as i64, l as i16 as i64)
                    } else {
                        (w as i32 as i64, l as i32 as i64)
                    };
                    *reverse = a > b;
                    s.min = a.min(b);
                    s.max = a.max(b);
                    s.pos = s.pos.clamp(s.min, s.max);
                }
                1126 => return Ok(I((lower & 65535) << 16 | (upper & 65535))),
                1136 => {
                    if w != 0 {
                        write(rt, w, &[lower as i32])?
                    }
                    if l != 0 {
                        write(rt, l, &[upper as i32])?
                    }
                    return Ok(I(0));
                }
                1127 | 1137 => {
                    result = if msg == 1127 { s.pos & 65535 } else { s.pos };
                    s.pos = if msg == 1127 {
                        l as i16 as i64
                    } else {
                        l as i32 as i64
                    }
                    .clamp(s.min, s.max);
                }
                1128 => return Ok(I(s.pos & 65535)),
                1138 => {
                    let n = s.pos;
                    if l != 0 {
                        write(rt, l, &[0])?
                    }
                    return Ok(I(n));
                }
                1129 => return Ok(I(std::mem::replace(buddy, w))),
                1130 => return Ok(I(*buddy)),
                1133 if w == 10 || w == 16 => return Ok(I(std::mem::replace(base, w))),
                1134 => return Ok(I(*base)),
                _ => return Ok(I(0)),
            }
            let v = (s.pos - s.min) as f32 / (s.max - s.min).max(1) as f32;
            let value = if *base == 16 {
                format!("0x{:X}", s.pos as i32)
            } else {
                s.pos.to_string()
            };
            let target = *buddy;
            controls::publish(rt, h, json!({"op":"set_value","id":widget,"value":v}));
            if let Some(dest) = modeless::find(rt, h)
                .and_then(|p| p.controls.iter().find(|e| i64::from(e.widget) == target))
                .map(|e| e.id)
            {
                set_item_text(rt, Some(h), vec![I(dest), S(value)])?;
            }
            return Ok(I(result));
        }
        Common::Status {
            edges,
            parts,
            simple,
        } => {
            let i = (w & 255) as u8;
            match msg {
                1028 if (1..=32).contains(&w) => {
                    let mut next = blob::fields(rt, lp()?)?;
                    if next.len() < w as usize {
                        return Ok(I(0));
                    }
                    next.truncate(w as usize);
                    let Some(Common::Status { edges, parts, .. }) =
                        control(rt, h, id).map(|c| &mut c.common)
                    else {
                        return Ok(I(0));
                    };
                    *edges = next.into_iter().map(|v| v as i32).collect();
                    parts.retain(|&k, _| k == 255 || usize::from(k) < edges.len());
                    return Ok(I(1));
                }
                1030 => {
                    let n = edges.len();
                    let data = edges[..n.min(w.max(0) as usize)].to_vec();
                    if lp()? != 0 {
                        write(rt, lp()?, &data)?
                    }
                    return Ok(I(n as i64));
                }
                1034 if (w as usize) < edges.len() => {
                    let right = |j: usize| {
                        if edges[j] < 0 {
                            c.rect[2] as i32
                        } else {
                            edges[j]
                        }
                    };
                    let row = [
                        if w == 0 { 0 } else { right(w as usize - 1) },
                        0,
                        right(w as usize),
                        c.rect[3] as i32,
                    ];
                    write(rt, lp()?, &row)?;
                    return Ok(I(1));
                }
                1033 => *simple = w != 0,
                1038 => return Ok(I(*simple as i64)),
                1025 | 1035 if i == 255 || (i as usize) < edges.len() => {
                    let s = match param {
                        S(s) => s.clone(),
                        I(0) | Variant::Void => String::new(),
                        _ => blob::string_field(rt, lp()?, lp()? as u32, msg == 1025)?,
                    };
                    if s.len() > 65536 {
                        return Ok(I(0));
                    }
                    let Some(Common::Status {
                        edges,
                        parts,
                        simple,
                    }) = control(rt, h, id).map(|c| &mut c.common)
                    else {
                        return Ok(I(0));
                    };
                    parts.insert(i, (s, w & 0xff00));
                    let label = status_label(parts, *simple, edges.len());
                    set_item_text(rt, Some(h), vec![I(id), S(label)])?;
                    return Ok(I(1));
                }
                1026 | 1027 | 1036 | 1037 => {
                    let (s, flags) = parts.get(&i).cloned().unwrap_or_default();
                    let len = if msg < 1036 {
                        encoding_rs::SHIFT_JIS.encode(&s).0.len()
                    } else {
                        s.encode_utf16().count()
                    };
                    if matches!(msg, 1026 | 1037) {
                        blob::put_field(
                            rt,
                            lp()?,
                            0,
                            lp()? as u32,
                            (len + 1) as u32,
                            msg == 1026,
                            &s,
                        )?;
                    }
                    return Ok(I((flags << 16) | (len as i64 & 65535)));
                }
                _ => return Ok(I(0)),
            }
            status_label(parts, *simple, edges.len())
        }
        Common::Date(cal) => {
            let picker = cal.picker;
            let multi = !picker && c.longs[&-16] & 2 != 0;
            c.dirty = true;
            match msg {
                4101 | 4146 if picker => cal.format = format.unwrap(),
                4115 if !picker => return Ok(I(cal.delta)),
                4116 if !picker => {
                    return Ok(I(std::mem::replace(&mut cal.delta, lp()?.clamp(0, 120000))));
                }
                4119 if !picker => return Ok(I(1)),
                4097 if !multi => {
                    let Some(d) = cal.current else {
                        return Ok(I(1));
                    };
                    write(rt, lp()?, &encode(Some(d)))?;
                    return Ok(I((!picker) as i64));
                }
                4098 if !multi => {
                    if picker && w == 1 && c.longs[&-16] & 2 != 0 {
                        cal.current = None;
                    } else if let Some(d) = read_date(&words).filter(|&v| cal.valid(v)) {
                        cal.current = Some(d);
                        cal.end = d;
                    } else {
                        return Ok(I(0));
                    }
                }
                4099 | 4113 if (msg == 4099) == picker => {
                    let flags =
                        i64::from(cal.bounds[0].is_some()) + 2 * i64::from(cal.bounds[1].is_some());
                    let data = cal.bounds.map(encode).concat();
                    write(rt, lp()?, &data)?;
                    return Ok(I(flags));
                }
                4100 | 4114 if (msg == 4100) == picker => {
                    let mut b = [None; 2];
                    for i in 0..2 {
                        if w & (1 << i) != 0 {
                            let Some(d) = words.get(i * 4..).and_then(read_date) else {
                                return Ok(I(0));
                            };
                            b[i] = Some(d);
                        }
                    }
                    if matches!(b,[Some(a),Some(b)] if a>b) {
                        return Ok(I(0));
                    }
                    cal.bounds = b;
                    let clamp = |mut d: NaiveDateTime| {
                        if let Some(min) = b[0] {
                            d = d.max(min)
                        }
                        if let Some(max) = b[1] {
                            d = d.min(max)
                        }
                        d
                    };
                    cal.current = cal.current.map(clamp);
                    cal.end = clamp(cal.end);
                }
                4099 if multi => return Ok(I(cal.days)),
                4100 if multi && w > 0 => {
                    cal.days = w;
                    return Ok(I(1));
                }
                4101 if multi => {
                    let data = [encode(cal.current), encode(Some(cal.end))].concat();
                    write(rt, lp()?, &data)?;
                    return Ok(I(1));
                }
                4102 if multi => {
                    let (Some(a), Some(b)) =
                        (read_date(&words), words.get(4..).and_then(read_date))
                    else {
                        return Ok(I(0));
                    };
                    if !cal.valid(a)
                        || !cal.valid(b)
                        || b < a
                        || (b.date() - a.date()).num_days() >= cal.days
                    {
                        return Ok(I(0));
                    }
                    cal.current = Some(a);
                    cal.end = b;
                }
                4108 if !picker => {
                    cal.today = if lp()? == 0 {
                        Local::now().naive_local()
                    } else if let Some(v) = read_date(&words) {
                        v
                    } else {
                        return Ok(I(0));
                    };
                    return Ok(I(1));
                }
                4109 if !picker => {
                    let data = encode(Some(cal.today));
                    write(rt, lp()?, &data)?;
                    return Ok(I(1));
                }
                4111 if !picker && (0..=6).contains(&lp()?) => {
                    return Ok(I(std::mem::replace(&mut cal.first_day, lp()?)));
                }
                4112 if !picker => return Ok(I(cal.first_day)),
                _ => return Ok(I(0)),
            }
            if matches!(msg, 4098 | 4102 | 4114) {
                cal.page = None;
                cal.anchor = None;
            }
            cal.label()
        }
        Common::Combo(style) => {
            let old = *style;
            match msg {
                1030 => return Ok(I(widget.into())),
                1031 => return Ok(I(if c.field { widget.into() } else { 0 })),
                1032 => *style = lp()?,
                1033 => return Ok(I(*style)),
                1038 => {
                    *style = if w == 0 {
                        lp()?
                    } else {
                        (*style & !w) | (lp()? & w)
                    }
                }
                1025 | 1028 | 1029 | 1035..=1037 => {
                    return lists::combo_ex(rt, h, id, msg, lp()?, words);
                }
                _ => return Ok(I(0)),
            }
            return Ok(I(old));
        }
    };
    set_item_text(rt, Some(h), vec![I(id), S(label)])?;
    Ok(I(result))
}
fn status_label(
    parts: &std::collections::BTreeMap<u8, (String, i64)>,
    simple: bool,
    n: usize,
) -> String {
    let get = |i: u8| parts.get(&i).map_or("", |p| p.0.as_str());
    if simple {
        get(255).to_owned()
    } else {
        (0..n)
            .map(|i| get(i as u8))
            .collect::<Vec<_>>()
            .join("  |  ")
    }
}

// SysMonthCal32 and SysDateTimePick32 share a page. Keep the page separate
// from the selected SYSTEMTIME: browsing must never commit a new day.
impl Calendar {
    fn month(&self) -> NaiveDate {
        self.page
            .unwrap_or_else(|| self.current.unwrap_or(self.today).date())
            .with_day(1)
            .unwrap()
    }
    fn shift(&self, delta: i64) -> Option<NaiveDate> {
        let m = self.month();
        let step = chrono::Months::new(delta.unsigned_abs().try_into().ok()?);
        let next = if delta < 0 {
            m.checked_sub_months(step)?
        } else {
            m.checked_add_months(step)?
        };
        ((1601..=9999).contains(&next.year())
            && self.bounds[0].is_none_or(|v| v.date().with_day(1).unwrap() <= next)
            && self.bounds[1].is_none_or(|v| v.date() >= next))
        .then_some(next)
    }
    fn cell(&self, i: u32) -> Option<NaiveDateTime> {
        let first = self.month();
        let offset =
            (i64::from(first.weekday().num_days_from_monday()) - self.first_day).rem_euclid(7);
        let date = first.checked_add_signed(chrono::Duration::days(i64::from(i) - offset))?;
        let mut t = date.and_time(self.current.unwrap_or(self.today).time());
        if let Some(lo) = self.bounds[0]
            && t.date() == lo.date()
        {
            t = t.max(lo);
        }
        if let Some(hi) = self.bounds[1]
            && t.date() == hi.date()
        {
            t = t.min(hi);
        }
        (t.year() >= 1601 && self.valid(t)).then_some(t)
    }
}
pub(super) fn calendar_widgets(
    c: &mut Control,
    font: &str,
    dialog: [f32; 4],
) -> Vec<serde_json::Value> {
    let base = lists::base(c);
    let Common::Date(cal) = &mut c.common else {
        return vec![];
    };
    let mut ops = vec![];
    if cal.picker && cal.page.is_none() {
        if std::mem::take(&mut cal.painted) {
            ops.push(json!({"op":"remove","id":base}));
        }
        return ops;
    }
    let [x, y, w, h] = c.rect;
    let (left, top, width, height) = if cal.picker {
        let above = (y - 30.).max(0.);
        let below = (dialog[3] - y - h).max(0.);
        let height = below.max(above).min(196.);
        let width = w.max(210.).min(dialog[2]);
        (
            (dialog[2] - x - width).min(0.),
            if below >= height { h } else { -height },
            width,
            height,
        )
    } else {
        (0., 0., w, h)
    };
    if width < 7. || height < 8. {
        return ops;
    }
    cal.painted = true;
    ops.push(json!({"op":"put","widget":{"id":base,"parent":c.widget,"kind":"panel","rect":[left,top,width,height],"z":510,"keyboard_focusable":false,"color":[244,247,251,255]}}));
    let cw = width / 7.;
    let ch = height / 8.;
    let size = (ch * 0.65).min(cw * 0.56).clamp(6., 16.) as i32;
    let mut item = |slot: u32,
                    col: u32,
                    row: u32,
                    span: u32,
                    text: String,
                    button: bool,
                    enabled: bool,
                    active: bool,
                    dim: bool| {
        ops.push(json!({"op":"put","widget":{"id":base+slot,"parent":base,"kind":if button{"button"}else{"label"},
           "rect":[col as f32*cw,row as f32*ch,cw*span as f32,ch],"z":511,"text":text,"font":font,"text_size":size,"text_inset":[2,1],
           "keyboard_focusable":button,"keyboard_activation":button,"enabled":enabled && c.enabled,
           "color":if active{[42,92,168,255]}else if row==0{[213,225,242,255]}else{[244,247,251,255]},
           "text_color":if active{[255;4]}else if dim || !enabled{[130,140,155,255]}else{[24,31,41,255]}}}));
    };
    let month = cal.month();
    let step = cal.delta.max(1);
    for (slot, col, label, delta) in [
        (1, 0, "<<", -12),
        (2, 1, "<", -step),
        (3, 5, ">", step),
        (4, 6, ">>", 12),
    ] {
        item(
            slot,
            col,
            0,
            1,
            label.into(),
            true,
            cal.shift(delta).is_some(),
            false,
            false,
        );
    }
    item(
        5,
        2,
        0,
        3,
        month.format("%Y-%m").to_string(),
        false,
        true,
        false,
        false,
    );
    for i in 0..7 {
        let label =
            ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"][(cal.first_day as usize + i as usize) % 7];
        item(6 + i, i, 1, 1, label.into(), false, true, false, false);
    }
    for i in 0..42 {
        let date = cal.cell(i);
        let selected = date
            .zip(cal.current)
            .is_some_and(|(v, d)| v.date() >= d.date() && v.date() <= cal.end.date());
        item(
            i + 13,
            i % 7,
            2 + i / 7,
            1,
            date.map_or_else(String::new, |v| v.day().to_string()),
            true,
            date.is_some(),
            selected,
            date.is_some_and(|v| v.month() != month.month()),
        );
    }
    ops
}
pub(super) fn calendar_input(c: &mut Control, events: &[UiEvent]) -> Option<String> {
    let base = lists::base(c);
    let Common::Date(cal) = &mut c.common else {
        return None;
    };
    let id = events
        .iter()
        .find(|e| {
            e.kind == "activate"
                && (e.widget.id == c.widget || (base + 1..=base + 54).contains(&e.widget.id))
        })?
        .widget
        .id;
    c.dirty = true;
    if id == c.widget {
        if cal.picker {
            cal.page = if cal.page.is_some() {
                None
            } else {
                Some(cal.month())
            };
        }
        return None;
    }
    let slot = id - base;
    if slot <= 4 {
        let step = cal.delta.max(1);
        cal.page = Some(cal.shift([-12, -step, step, 12][slot as usize - 1])?);
        return None;
    }
    let next = cal.cell(slot.checked_sub(13)?)?;
    let multi = !cal.picker && c.longs[&-16] & 2 != 0;
    let (a, b) = if multi && let Some(first) = cal.anchor.take() {
        if (next.date() - first.date()).num_days().abs() >= cal.days {
            cal.anchor = Some(next);
            (next, next)
        } else {
            (first.min(next), first.max(next))
        }
    } else {
        cal.anchor = multi.then_some(next);
        (next, next)
    };
    cal.current = Some(a);
    cal.end = b;
    cal.page = None;
    // NMDATETIMECHANGE (GDT_VALID, SYSTEMTIME) or NMSELCHANGE (start/end).
    let (code, words) = if cal.picker {
        (-759, [vec![0], encode(Some(a)).to_vec()].concat())
    } else {
        (-749, [encode(Some(a)), encode(Some(b))].concat())
    };
    cal.notice = Some((code, words.into_iter().map(i64::from).collect()));
    Some(cal.label())
}
