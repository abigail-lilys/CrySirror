// SPDX-License-Identifier: MPL-2.0
//! win32dialog d2c94f61, WC_LISTVIEWW. LVITEM and LVCOLUMN fields
//! are 32-bit little-endian words. Text uses the dialog's scoped Blob ids.
use super::*;
#[derive(Default, Clone)]
struct Entry {
    cells: Vec<String>,
    state: u32,
    image: i32,
    serial: i64,
}
#[derive(Default)]
struct Column {
    label: String,
    width: i64,
    fmt: u32,
    sub: u32,
}
#[derive(Default)]
pub(in crate::edit_dialog) struct View {
    bytes: usize,
    rows: Vec<Entry>,
    cols: Vec<Column>,
    ext: u32,
    mark: i64,
    mode: i64,
    order: Vec<usize>,
    next_id: i64,
    hover: i64,
    hot: i64,
    selected_column: i64,
    unicode: bool,
    colors: [u32; 3],
    pub(in crate::edit_dialog) change: Option<[i64; 7]>,
}
fn rgb(v: u32) -> [u8; 4] {
    let [r, g, b, _] = v.to_le_bytes();
    [r, g, b, 255]
}
impl View {
    pub(in crate::edit_dialog) fn new(style: i64) -> Self {
        Self {
            mode: style & 3,
            mark: -1,
            hot: -1,
            hover: -1,
            selected_column: -1,
            unicode: true,
            colors: [0xffffff, 0x291f18, 0xffffff],
            ..Default::default()
        }
    }
    pub(super) fn state(&self, i: usize) -> u32 {
        self.rows.get(i).map_or(0, |r| r.state)
    }
    fn select(&mut self, i: usize, value: u32, mask: u32, single: bool) {
        let old = self.rows[i].state;
        let next = (old & !mask) | (value & mask);
        let exclusive = next & mask & if single { 3 } else { 1 };
        if exclusive != 0 {
            for row in &mut self.rows {
                row.state &= !exclusive;
            }
        }
        self.rows[i].state = next;
    }
    pub(super) fn click(&mut self, i: usize, data: i64, single: bool) {
        let old = self.state(i);
        self.select(i, if single { 3 } else { (old ^ 2) | 1 }, 3, single);
        self.mark = i as i64;
        self.change = Some([i as i64, 0, self.state(i) as i64, old as i64, 8, 0, data]);
    }
    pub(super) fn color(&self) -> ([u8; 4], [u8; 4]) {
        (
            rgb(self.colors[1]),
            rgb(if self.colors[2] == 0xffffffff {
                self.colors[0]
            } else {
                self.colors[2]
            }),
        )
    }
    pub(super) fn label(&self, i: Option<usize>) -> String {
        let mut text = String::new();
        for (index, &slot) in self.order.iter().enumerate() {
            let col = &self.cols[slot];
            let cell = match i {
                Some(n) => self.rows[n]
                    .cells
                    .get(col.sub as usize)
                    .map(String::as_str)
                    .unwrap_or(""),
                None => &col.label,
            };
            if text.len() >= 1024 {
                break;
            }
            let count = (col.width / 8).clamp(0, 256) as usize;
            if count == 0 {
                continue;
            }
            let value: String = cell.chars().take(count).collect();
            match col.fmt & 3 {
                1 => text.push_str(&format!("{value:>count$}")),
                2 => text.push_str(&format!("{value:^count$}")),
                _ => text.push_str(&format!("{value:<count$}")),
            }
            if index + 1 < self.cols.len() {
                text.push(' ');
            }
        }
        if text.is_empty()
            && let Some(i) = i
        {
            return self.rows[i].cells.first().cloned().unwrap_or_default();
        }
        text
    }
    fn column_bounds(&self, index: usize) -> Option<(i64, i64)> {
        let mut left = 0;
        for &i in &self.order {
            if i == index {
                return Some((left, self.cols[i].width));
            }
            left += self.cols[i].width;
        }
        None
    }
    pub(super) fn header(&self, style: i64) -> bool {
        self.mode == 1 && !self.cols.is_empty() && style & 0x4000 == 0
    }
}
pub(super) fn put(rt: &mut Rt, token: i64, words: &[u32]) -> Result<()> {
    blob::write(
        rt,
        token,
        &words
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>(),
    )
}
fn check(words: &[u32], n: usize) -> Result<()> {
    if words.len() < n {
        Err(TjsError::runtime("short list view structure"))
    } else {
        Ok(())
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
    let ansi = matches!(msg,0x1005..=0x1007|0x1019..=0x101b|0x102d|0x102e);
    let mut f = if matches!(msg,0x1005..=0x1007|0x104b..=0x104d|0x1019..=0x101b|0x105f..=0x1061|0x102b|0x102d|0x102e|0x1073|0x1074)
    {
        blob::fields(rt, l)?
    } else {
        vec![]
    };
    let is_col = matches!(msg,0x1019..=0x101b|0x105f..=0x1061);
    let get = matches!(msg, 0x1005 | 0x104b | 0x1019 | 0x105f | 0x102d | 0x1073);
    let only_text = matches!(msg, 0x102d | 0x102e | 0x1073 | 0x1074);
    let ptr = if is_col { 3 } else { 5 };
    let mask = if only_text {
        1
    } else if msg == 0x102b {
        8
    } else {
        f.first().copied().unwrap_or(0)
    };
    let has_text = mask & if is_col { 4 } else { 1 } != 0;
    let mut text = String::new();
    if has_text {
        check(&f, ptr + 2)?;
        if !get {
            text = blob::string_field(rt, l, f[ptr], ansi)?;
            if text.len() > 65536 {
                return Err(TjsError::runtime("list view label limit"));
            }
        }
    }
    let mut fields = if matches!(msg, 0x100d | 0x1053 | 0x1038 | 0x1012 | 0x1039 | 0x103a) {
        blob::fields(rt, l)?
    } else {
        vec![]
    };
    let needle = if matches!(msg, 0x100d | 0x1053) {
        check(&fields, 3)?;
        if fields[0] & 14 != 0 {
            blob::string_field(rt, l, fields[1], msg == 0x100d)?.to_lowercase()
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    if matches!(msg, 0x1011 | 0x1057) {
        let s = blob::string_field(rt, l, l as u32, msg == 0x1011)?;
        return Ok(I(s
            .chars()
            .map(|ch| if ch.is_ascii() { 8 } else { 16 })
            .sum()));
    }
    let c = control(rt, h, id).ok_or_else(TjsError::invalid_param)?;
    let offset = if header(c) { 22 } else { 0 };
    let line = c.list.height as i64;
    let width = width(c) as i64;
    let n = c.items.len();
    let page = capacity(c);
    let single = c.longs[&-16] & 4 != 0;
    let view = c.list.view.as_mut().ok_or_else(TjsError::invalid_param)?;
    let idx = w as usize;
    let mut result = 1;
    let mut redraw = true;
    match msg {
        0x1000 | 0x1023 | 0x1025 => {
            return Ok(I(view.colors[match msg {
                0x1000 => 0,
                0x1023 => 1,
                _ => 2,
            }] as i64));
        }
        0x1001 | 0x1024 | 0x1026 => {
            view.colors[match msg {
                0x1001 => 0,
                0x1024 => 1,
                _ => 2,
            }] = l as u32
        }
        0x1004 => return Ok(I(n as i64)),
        0x100d | 0x1053 => {
            let flags = fields[0];
            let first = usize::try_from(w.saturating_add(1))
                .unwrap_or_default()
                .min(n);
            let end = if flags & 32 != 0 { first } else { 0 };
            for i in (first..n).chain(0..end) {
                if flags & 1 != 0 && c.list.data[i].data as u32 != fields[2] {
                    continue;
                }
                if flags & 14 != 0 {
                    let text = view.rows[i]
                        .cells
                        .first()
                        .map(|s| s.to_lowercase())
                        .unwrap_or_default();
                    if !(if flags & 8 != 0 {
                        text.starts_with(&needle)
                    } else if flags & 4 != 0 {
                        text.contains(&needle)
                    } else {
                        text == needle
                    }) {
                        continue;
                    }
                }
                if flags & 15 != 0 {
                    return Ok(I(i as i64));
                }
            }
            return Ok(I(-1));
        }
        0x100e | 0x1010 | 0x1038 => {
            if idx >= n {
                return Ok(I(0));
            }
            let y = offset + (idx as i64 - c.list.top as i64) * line;
            let (mut x, mut right) = (0, width);
            if msg == 0x1038 {
                check(&fields, 4)?;
                let Some((left, size)) = view.column_bounds(fields[1] as usize) else {
                    return Ok(I(0));
                };
                x = left;
                right = x + size;
            }
            let coords = [x as u32, y as u32, right as u32, (y + line) as u32];
            put(rt, l, if msg == 0x1010 { &coords[..2] } else { &coords })?;
            return Ok(I(1));
        }
        0x1012 | 0x1039 => {
            check(&fields, if msg == 0x1039 { 5 } else { 4 })?;
            let x = fields[0] as i32 as i64;
            let y = fields[1] as i32 as i64;
            let row = if x >= 0 && x < width && y >= offset && y < c.rect[3] as i64 {
                c.list.top as i64 + (y - offset) / line
            } else {
                -1
            };
            let index = if row >= n as i64 { -1 } else { row };
            fields[2] = if index >= 0 {
                4
            } else if x < 0 {
                64
            } else if y < 0 {
                8
            } else if x >= width {
                32
            } else if y >= c.rect[3] as i64 {
                16
            } else {
                1
            };
            fields[3] = index as u32;
            if fields.len() > 4 {
                fields[4] = (0..view.cols.len())
                    .find(|&i| {
                        view.column_bounds(i)
                            .is_some_and(|(a, w)| (a..a + w).contains(&x))
                    })
                    .unwrap_or(0) as u32;
            }
            put(rt, l, &fields)?;
            return Ok(I(index));
        }
        0x1015 | 0x102a => {
            if idx >= n {
                return Ok(I(0));
            }
            c.dirty = true;
            return Ok(I(1));
        }
        0x1022 | 0x1029 => {
            let y = offset - c.list.top as i64 * line;
            let coords = [0, y as u32, width as u32, (y + n as i64 * line) as u32];
            put(rt, l, if msg == 0x1029 { &coords[..2] } else { &coords })?;
            return Ok(I(1));
        }
        0x102f if idx <= 4096 => {
            if c.longs[&-16] & 0x1000 != 0 {
                view.rows.truncate(idx);
                view.bytes = view
                    .rows
                    .iter()
                    .flat_map(|r| &r.cells)
                    .map(String::len)
                    .sum();
                while view.rows.len() < idx {
                    view.rows.push(Entry {
                        serial: view.next_id,
                        ..Entry::default()
                    });
                    view.next_id += 1;
                }
                c.items.resize(idx, String::new());
                c.list.data.resize(idx, Item::default());
                for slot in [&mut c.selected, &mut view.hot, &mut view.mark] {
                    if *slot >= w {
                        *slot = -1;
                    }
                }
                c.list.top = c.list.top.min(idx.saturating_sub(page));
            } else {
                view.rows.reserve(idx.saturating_sub(n));
            }
        }
        0x1033 => return Ok(I((line << 16) | (width & 65535))),
        0x103a | 0x103b => {
            if idx != view.cols.len() {
                return Ok(I(0));
            }
            if msg == 0x103b {
                let order = view.order.iter().map(|&i| i as u32).collect::<Vec<_>>();
                put(rt, l, &order)?;
                return Ok(I(1));
            }
            check(&fields, idx)?;
            let mut order = fields[..idx]
                .iter()
                .map(|&i| i as usize)
                .collect::<Vec<_>>();
            order.sort_unstable();
            if !order.iter().copied().eq(0..idx) {
                return Ok(I(0));
            }
            view.order = fields[..idx].iter().map(|&i| i as usize).collect();
        }
        0x103c => return Ok(I(std::mem::replace(&mut view.hot, w as i32 as i64))),
        0x103d => return Ok(I(view.hot)),
        0x1040 => {
            return Ok(I((width & 65535)
                | (((if w < 0 { n as i64 } else { w.min(65535) }) * line
                    + offset)
                    .min(65535)
                    << 16)));
        }
        0x1047 => return Ok(I(std::mem::replace(&mut view.hover, l as i32 as i64))),
        0x1048 => return Ok(I(view.hover)),
        0x108c => view.selected_column = w as i32 as i64,
        0x10ae => return Ok(I(view.selected_column)),
        0x10b4 => return Ok(I(view.rows.get(idx).map_or(-1, |r| r.serial))),
        0x10b5 => {
            return Ok(I(view
                .rows
                .iter()
                .position(|r| r.serial == w)
                .map_or(-1, |i| i as i64)));
        }
        0x10b6 => {
            return Ok(I(
                (idx < n && (c.list.top..c.list.top + page).contains(&idx)) as i64,
            ));
        }
        0x2005 => return Ok(I(std::mem::replace(&mut view.unicode, w != 0) as i64)),
        0x2006 => return Ok(I(view.unicode as i64)),
        0x1008 => {
            if idx >= n {
                return Ok(I(0));
            }
            view.bytes -= view
                .rows
                .remove(idx)
                .cells
                .iter()
                .map(String::len)
                .sum::<usize>();
            c.items.remove(idx);
            c.list.data.remove(idx);
            for mark in [&mut c.selected, &mut view.mark, &mut view.hot] {
                if *mark == w {
                    *mark = -1
                } else if *mark > w {
                    *mark -= 1
                }
            }
        }
        0x1009 => {
            view.bytes = 0;
            view.rows.clear();
            c.items.clear();
            c.list.data.clear();
            c.selected = -1;
            view.mark = -1;
            view.hot = -1;
        }
        0x100c => {
            let bits = l as u32 & 15;
            return Ok(I((w.saturating_add(1).max(0) as usize..n)
                .find(|&i| view.state(i) & bits == bits)
                .map_or(-1, |i| i as i64)));
        }
        0x1013 => {
            if idx >= n {
                return Ok(I(0));
            }
            c.list.top = c.list.top.min(idx).max((idx + 1).saturating_sub(page));
        }
        0x1014 => {
            c.list.top = (c.list.top as i64 + (l as i32 as i64) / c.list.height as i64)
                .clamp(0, n.saturating_sub(page) as i64) as usize;
        }
        0x1027 => return Ok(I(c.list.top as i64)),
        0x1028 => return Ok(I(page as i64)),
        0x102c => return Ok(I((view.state(idx) & l as u32) as i64)),
        0x1032 => {
            return Ok(I(
                view.rows.iter().filter(|r| r.state & 2 != 0).count() as i64
            ));
        }
        0x1036 => {
            result = view.ext.into();
            let m = if w == 0 { !0 } else { w as u32 };
            view.ext = (view.ext & !m) | (l as u32 & m);
        }
        0x1037 => return Ok(I(view.ext.into())),
        0x1042 => return Ok(I(view.mark)),
        0x1043 => return Ok(I(std::mem::replace(&mut view.mark, l as i32 as i64))),
        0x108e if (0..=4).contains(&w) => view.mode = w,
        0x108f => return Ok(I(view.mode)),
        0x101c => {
            if idx >= view.cols.len() {
                return Ok(I(0));
            }
            view.cols.remove(idx);
            view.order.retain(|&i| i != idx);
            for i in &mut view.order {
                if *i > idx {
                    *i -= 1;
                }
            }
        }
        0x101d => return Ok(I(view.cols.get(idx).map_or(0, |c| c.width))),
        0x101e => {
            let Some(col) = view.cols.get_mut(idx) else {
                return Ok(I(0));
            };
            let width = l as i16;
            col.width = if width < 0 {
                let longest = view
                    .rows
                    .iter()
                    .filter_map(|r| r.cells.get(col.sub as usize))
                    .map(|s| s.chars().count())
                    .max()
                    .unwrap_or(0);
                (longest.max(if width == -2 {
                    col.label.chars().count()
                } else {
                    0
                }) as i64
                    * 8
                    + 12)
                    .min(8192)
            } else {
                i64::from(width)
            };
        }
        _ if is_col => {
            check(&f, 6)?;
            let insert = matches!(msg, 0x101b | 0x1061);
            let i = if insert {
                idx.min(view.cols.len())
            } else {
                idx
            };
            if insert {
                if view.cols.len() >= 64 {
                    return Ok(I(-1));
                }
                for col in &mut view.order {
                    if *col >= i {
                        *col += 1;
                    }
                }
                view.order.insert(i, i);
                view.cols.insert(
                    i,
                    Column {
                        width: 80,
                        sub: i as u32,
                        ..Default::default()
                    },
                );
                result = i as i64;
            }
            let Some(col) = view.cols.get_mut(i) else {
                return Ok(I(0));
            };
            for (bit, index, slot) in [(1, 1, &mut col.fmt), (8, 5, &mut col.sub)] {
                if mask & bit != 0 {
                    if get {
                        f[index] = *slot
                    } else {
                        *slot = f[index]
                    }
                }
            }
            if mask & 2 != 0 {
                if get {
                    f[2] = col.width as u32
                } else {
                    col.width = f[2].min(8192).into()
                }
            }
            if has_text {
                if get {
                    text = col.label.clone()
                } else {
                    col.label = std::mem::take(&mut text)
                }
            }
        }
        0x1005..=0x1007 | 0x104b..=0x104d | 0x102b | 0x102d | 0x102e | 0x1073 | 0x1074 => {
            check(
                &f,
                if mask & 4 != 0 {
                    9
                } else if mask & 2 != 0 {
                    8
                } else {
                    5
                },
            )?;
            let insert = matches!(msg, 0x1007 | 0x104d);
            let mut i = if only_text || msg == 0x102b {
                idx
            } else {
                f[1] as usize
            };
            let sub = if msg == 0x102b { 0 } else { f[2] as usize };
            if sub >= 64 {
                return Ok(I(if insert { -1 } else { 0 }));
            }
            if insert {
                if n >= 4096 || sub != 0 || view.bytes + text.len() > 8 * 1024 * 1024 {
                    return Ok(I(-1));
                }
                i = i.min(n);
                result = i as i64;
                view.rows.insert(
                    i,
                    Entry {
                        serial: view.next_id,
                        ..Entry::default()
                    },
                );
                view.next_id += 1;
                c.items.insert(i, String::new());
                c.list.data.insert(i, Item::default());
                if c.selected >= result {
                    c.selected += 1
                }
                if view.mark >= result {
                    view.mark += 1
                }
            }
            if msg == 0x102b && w as i32 == -1 {
                for j in 0..n {
                    view.select(j, f[3], f[4], single);
                }
                c.dirty = true;
                return Ok(I(1));
            }
            if i >= view.rows.len() {
                return Ok(I(0));
            }
            if mask & 8 != 0 {
                if get {
                    f[3] = view.state(i) & f[4]
                } else {
                    view.select(i, f[3], f[4], single)
                }
            }
            if mask & 4 != 0 {
                if get {
                    f[8] = c.list.data[i].data as u32
                } else {
                    c.list.data[i].data = f[8] as i32 as i64
                }
            }
            let row = &mut view.rows[i];
            if mask & 2 != 0 {
                if get {
                    f[7] = row.image as u32
                } else {
                    row.image = f[7] as i32
                }
            }
            if has_text {
                if get {
                    text = row.cells.get(sub).cloned().unwrap_or_default()
                } else {
                    if row.cells.len() <= sub {
                        row.cells.resize(sub + 1, String::new())
                    }
                    let bytes = view.bytes - row.cells[sub].len() + text.len();
                    if bytes > 8 * 1024 * 1024 {
                        return Ok(I(0));
                    }
                    view.bytes = bytes;
                    row.cells[sub] = std::mem::take(&mut text);
                    c.items[i] = view.label(Some(i));
                }
            }
            redraw = false;
        }
        _ => return Ok(I(0)),
    }
    if get {
        if !only_text {
            put(rt, l, &f)?;
        }
        if has_text {
            let written = blob::put_field(rt, l, ptr * 4, f[ptr], f[ptr + 1], ansi, &text)?;
            if only_text {
                result = written
            }
        }
    } else {
        if redraw && is_col || matches!(msg, 0x101c | 0x101e | 0x103a) {
            for (i, s) in c.items.iter_mut().enumerate() {
                *s = view.label(Some(i));
            }
        }
        c.dirty = true;
    }
    Ok(I(result))
}
