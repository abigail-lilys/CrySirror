// SPDX-License-Identifier: MPL-2.0
//! RLD v1 load paths: the native load screen (cmdExHIBIT call 2,
//! RetouchSystem::load 0x57810), restart (call 3, UxAdvSystem::restart
//! 0x3e890), the slot bodies loadEngine (0x3e750) reads and the restore
//! records liteExec's LoadException handler (0x72f91) runs.
//!
//! RetouchSaveDataControl keeps `N_USAVE` user, `N_ASAVE` auto and
//! `N_QSAVE` quick slots in `user/u<n>`, `user/a<n>` and `user/q<n>` with
//! the indices `udb`, `adb` and `qdb`. The screen uses the 0x2a
//! definition: background, memo, print-area, page and marker layers
//! (layers 0..4), `items` slot buttons 10.. and memo buttons 70.. per
//! row, page buttons 40.. and the exit button 99. Page 9 lists the auto
//! slots; the others list user slots `page * items + row`. Each row is
//! RetouchSaveDataControl::title (0x31aa0) printed 20 pixels apart.
//!
//! Not reproduced: memo editing (memo buttons and the
//! 0x45a edit control), the background DLT of open mode 2, the print
//! area's 0x8000 font flag and restart's file-time ordering (the newest
//! index key is used; keys have two-second resolution).
use crate::{
    native_save::{Entry, parse_index},
    question,
    registers::Limits,
    v1_save::{optional, take_string, word_at},
    view_definitions::SlotView,
};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, HostServices, InputFrame, buttons},
    state::ClientId,
};
use serde_json::{Value, json};

/// Engine ids: base + layer slot * 256 + part.
const BASE: u32 = 0x4558_4c00 << 8;
const AUTO_PAGE: i32 = 9;
const LINE_STEP: i32 = 20;

/// Slot indices of the user, auto and quick kinds.
pub(super) struct Indices(pub [Vec<Entry>; 3]);

fn index_name(kind: usize) -> &'static str {
    ["user/udb", "user/adb", "user/qdb"][kind]
}

pub(super) fn slot_path(kind: usize, slot: usize) -> Result<VfsPath> {
    Ok(VfsPath::new(Mount::Save, &format!("user/{}{slot}", ["u", "a", "q"][kind]))?)
}

pub(super) fn read_indices(storage: &dyn ClientStorage, counts: [usize; 3]) -> Result<Indices> {
    let mut out: [Vec<Entry>; 3] = Default::default();
    for (kind, list) in out.iter_mut().enumerate() {
        let save = VfsPath::new(Mount::Save, index_name(kind))?;
        let data = match optional(storage, &save)? {
            Some(data) => Some(data),
            None => optional(storage, &VfsPath::new(Mount::Asset, index_name(kind))?)?,
        };
        // createDB's fresh index has every slot unused.
        *list = match data {
            Some(data) => parse_index(&data, counts[kind]).with_context(|| format!("ExHibit {}", index_name(kind)))?,
            None => (0..counts[kind]).map(|_| Entry { key: 0, memo: Vec::new() }).collect(),
        };
    }
    Ok(Indices(out))
}

impl Indices {
    pub fn used(&self, kind: usize, slot: usize) -> bool {
        self.0[kind].get(slot).is_some_and(|e| e.key != 0)
    }
    /// restart: the newest saved slot of any kind.
    pub fn latest(&self) -> Option<(usize, usize)> {
        let mut best: Option<(u32, usize, usize)> = None;
        for kind in [0, 1, 2] {
            for (slot, entry) in self.0[kind].iter().enumerate() {
                if entry.key != 0 && best.is_none_or(|(key, ..)| entry.key > key) {
                    best = Some((entry.key, kind, slot));
                }
            }
        }
        best.map(|(_, kind, slot)| (kind, slot))
    }
    /// RetouchSystem::createSaveTitleCallback (0x547a0), which
    /// initScenario installs as the title procedure: the three-digit slot,
    /// the date and time and the memo, or dashes for an unused slot.
    pub fn title(&self, kind: usize, slot: usize) -> Vec<u8> {
        let mut text = format!("{:03} ", slot % 1000).into_bytes();
        let Some(entry) = self.0[kind].get(slot).filter(|e| e.key != 0) else {
            text.extend(b"--/--/-- --:--:--");
            return text;
        };
        let [y, mo, d, h, mi, s] = entry.time();
        text.extend(format!("{:02}/{mo:02}/{d:02} {h:02}:{mi:02}:{s:02}       ", y % 100).bytes());
        text.extend(&entry.memo);
        text
    }
}

/// A slot body as v1_save::Slot writes it: FCReg, FCStrReg, then the
/// unused scenario strings and CD-audio state.
pub(super) struct Body {
    pub normal: Vec<i32>,
    pub strings: Vec<Vec<u8>>,
}

pub(super) fn parse_body(mut bytes: &[u8], limits: Limits) -> Result<Body> {
    ensure!(take_string(&mut bytes)? == b"FCReg", "invalid ExHibit save FCReg header");
    let count = word_at(&mut bytes)? as usize;
    ensure!(count == limits.regs && bytes.len() >= count * 4, "unexpected ExHibit save register count");
    let normal = (0..count).map(|_| word_at(&mut bytes).map(|w| w as i32)).collect::<Result<_>>()?;
    ensure!(take_string(&mut bytes)? == b"FCStrReg", "invalid ExHibit save FCStrReg header");
    let count = word_at(&mut bytes)? as usize;
    ensure!(count == limits.strings, "unexpected ExHibit save string count");
    let strings = (0..count).map(|_| take_string(&mut bytes).map(<[u8]>::to_vec)).collect::<Result<_>>()?;
    Ok(Body { normal, strings })
}

pub(super) fn read_body(storage: &dyn ClientStorage, kind: usize, slot: usize, limits: Limits) -> Result<Body> {
    let path = slot_path(kind, slot)?;
    let data = optional(storage, &path)?.with_context(|| format!("missing ExHibit save {}", path.relative()))?;
    parse_body(&data, limits).with_context(|| format!("ExHibit save {}", path.relative()))
}

/// The records the LoadException handler replays from the restored
/// registers before resuming after the saved block: a black cover on
/// layer 50, restoreSound (environment, loop effect, music), restoreCg
/// (effect 9, 500 ms), messageFrame(R77), enterMessage when R4 bit 0 and
/// the local controls when R4 bit 1; the cover then fades out over 500 ms.
/// `cg_size` gives a CG's source size: the draw intersects the stored
/// rectangle with the source, as the opening's oversized crop requires.
pub(super) fn restore_records(normal: impl Fn(i32) -> i32, cg_size: impl Fn(i32) -> Option<[u32; 2]>)
    -> Vec<(u16, Vec<i32>, Vec<Vec<u8>>)> {
    let mut r: Vec<(u16, Vec<i32>, Vec<Vec<u8>>)> = Vec::new();
    let cover = "1,50,0,0,0,0,-1,-1,0,9,16,0,-2,0,0,0,0,-1,0,0,*,-1,0,0,0,0,font";
    r.push((0x5e, vec![], vec![cover.as_bytes().to_vec()]));
    // storeScene keeps the 12 sound words at R61 and the 19 draw words at R10.
    let sound: Vec<i32> = (61..73).map(&normal).collect();
    if sound[7] >= 0 {
        r.push((0x34, vec![sound[7], 1200, sound[8], sound[9]], vec![]));
    }
    if sound[4] >= 0 {
        r.push((0x36, vec![sound[4], 1200, sound[5], sound[6]], vec![]));
    }
    if sound[1] >= 0 {
        r.push((0x32, vec![sound[1], 0, sound[2], sound[3], sound[0] & 1, 0], vec![]));
    }
    let draw: Vec<i32> = (10..29).map(&normal).collect();
    let id = draw[0];
    let mut rect = if draw[4] > 0 && draw[5] > 0 { [draw[2], draw[3], draw[4], draw[5]] } else { [0; 4] };
    if rect != [0; 4] && let Some([sw, sh]) = cg_size(id) {
        let [x, y, w, h] = rect;
        let (right, bottom) = (x.saturating_add(w).min(sw as i32), y.saturating_add(h).min(sh as i32));
        rect = if right > x && bottom > y { [x, y, right - x, bottom - y] } else { [0; 4] };
    }
    if id >= 0 || (id != -1 && rect == [0; 4]) {
        r.push((0x4a, vec![id, 9, 16, 500, 0, 0, 0, rect[0], rect[1], rect[2], rect[3], -1, -1, draw[1] & 0x1_0cfc, 0], vec![]));
    }
    let frame = normal(77);
    if (0..=6).contains(&frame) {
        r.push((0x48, vec![frame], vec![]));
    }
    let views = normal(4);
    if views & 1 != 0 {
        r.push((0x12, vec![1], vec![]));
    }
    if views & 2 != 0 {
        r.push((0x13, vec![1], vec![]));
    }
    r.push((0x5f, vec![50, 500], vec![]));
    r
}

struct Button {
    id: u8,
    layer: usize,
    rect: [i32; 4],
    atlas: String,
    /// The pressed cell (the current page's button).
    selected: bool,
    shown: bool,
}

enum Phase {
    FadeIn(u64),
    Wait,
    FadeOut(u64, u64),
}

pub(super) struct Screen {
    /// Native layer slots of the background, memo, print, page and mark layers.
    slots: [u8; 5],
    buttons: Vec<Button>,
    items: usize,
    pages: i32,
    page: i32,
    /// sreg 5: the last slot the screens selected.
    target: i32,
    mark: Option<(String, [u32; 2])>,
    mark_base: [i32; 2],
    mark_step: [i32; 2],
    print: [i32; 4],
    font: (String, i32, [u8; 4], Option<[u8; 4]>),
    lines: usize,
    hover: Option<usize>,
    pressed: Option<usize>,
    phase: Phase,
    /// Engine layers currently put; only these are removed.
    live: std::collections::BTreeSet<u32>,
    fade_in: u64,
    fade_out: u64,
    level: u8,
    /// (kind, slot) once a used slot was chosen.
    pub chosen: Option<(usize, usize)>,
}

/// The print area's GDI text in a fixed-pitch face (the definitions name
/// ＭＳ ゴシック): half-width characters advance half the height.
fn fixed_pitch(fonts: &dyn crysirror_core::service::FontLibrary, family: &str, px: i32, text: &str) -> Result<(String, Vec<Value>)> {
    let alias = match fonts.resolve_alias(family)? {
        Some(alias) => alias,
        None => fonts.resolve_alias("default")?.context("no scoped ExHibit load-screen font")?,
    };
    let ascent = fonts.metrics(&alias, px as f32, '0')?.ascent;
    ensure!(ascent.is_finite(), "invalid ExHibit load-screen font metric");
    let mut x = 0;
    let mut out = Vec::new();
    for c in text.chars() {
        out.push(json!({"character": c, "baseline": [x, ascent.round() as i32]}));
        let half = c.is_ascii() || ('\u{ff61}'..='\u{ff9f}').contains(&c);
        x += if half { px / 2 } else { px };
    }
    Ok((alias, out))
}

fn asset(raw: &[u8]) -> Result<String> {
    crate::script_view::asset(raw)
}

fn id(slot: u8, part: u32) -> u32 {
    BASE + u32::from(slot) * 256 + part
}

impl Screen {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        h: &mut dyn HostServices,
        c: ClientId,
        view: &SlotView,
        at: [i32; 2],
        target: i32,
        mode: i32,
        fades: [u64; 2],
        indices: &Indices,
    ) -> Result<Self> {
        ensure!(view.pages > 0 && view.items_per_page > 0 && view.items_per_page <= 25 && view.pages <= 10,
            "unsupported ExHibit v1 load layout {}x{}", view.pages, view.items_per_page);
        let mut slots = [0u8; 5];
        for (slot, layer) in slots.iter_mut().zip(view.layers) {
            *slot = u8::try_from(layer).ok().filter(|s| *s < 0xe9).context("unsupported ExHibit v1 load layer")?;
        }
        // getItemArea/createLayers: -12345 selects the background position.
        let [bx, by] = view.background.placement;
        let [x, y] = [if at[0] == -12345 { bx } else { at[0] }, if at[1] == -12345 { by } else { at[1] }];
        let [l, t, r, b] = view.item_bounds;
        let print = [x + l, y + t, r - l, b - t];
        let memo_origin = [x + view.memo.placement[0], y + view.memo.placement[1]];
        let items = view.items_per_page as usize;
        let page = if (0..view.pages).contains(&(target / view.items_per_page)) { target / view.items_per_page } else { 0 };
        let px = view.font.words[3];
        ensure!(px > 0, "unsupported ExHibit v1 load font height");
        let family = crysirror_resource::text_stream::decode_shift_jis(&view.font.family, 128)?;
        let outline = (view.font.words[5] != 0).then(|| question::Definition::color(view.font.words[7]));
        let mut screen = Self {
            slots,
            buttons: Vec::new(),
            items,
            pages: view.pages,
            page,
            target,
            mark: None,
            mark_base: view.mark.placement,
            mark_step: [view.item_button.placement[2], view.item_button.placement[3]],
            print,
            font: (family, px, question::Definition::color(view.font.words[6]), outline),
            lines: 0,
            hover: None,
            pressed: None,
            phase: Phase::FadeIn(h.now_ms()),
            live: Default::default(),
            fade_in: if mode == 0 { 0 } else { fades[0] },
            fade_out: fades[1],
            level: 0,
            chosen: None,
        };
        let mut ops = Vec::new();
        let mut layer_ids = Vec::new();
        let mut image = |ops: &mut Vec<Value>, layer: usize, name: &[u8], at: [i32; 2]| -> Result<()> {
            if name.is_empty() || name == b"*" {
                return Ok(());
            }
            let path = asset(name)?;
            let size = h.image_size(c, &path)?;
            let lid = id(slots[layer], 0);
            ops.push(json!({"op":"put","layer":{"id":lid,"order":[2,slots[layer]],"opacity":0,
                "rect":[at[0],at[1],size[0],size[1]],"paint":{"kind":"image","asset":path}}}));
            layer_ids.push(lid);
            Ok(())
        };
        image(&mut ops, 0, &view.background.name, [x, y])?;
        image(&mut ops, 1, &view.memo.name, memo_origin)?;
        image(&mut ops, 3, &view.page.name, [x + view.page.placement[0], y + view.page.placement[1]])?;
        screen.live.extend(layer_ids);
        if !view.mark.name.is_empty() && view.mark.name != b"*" {
            let path = asset(&view.mark.name)?;
            let size = h.image_size(c, &path)?;
            screen.mark = Some((path, size));
        }
        let mut button = |id: u8, layer: usize, origin: [i32; 2], at: [i32; 2], name: &[u8], shown: bool| -> Result<Button> {
            let atlas = asset(name)?;
            let size = h.image_size(c, &atlas)?;
            let cell = [(size[0] / 3) as i32, size[1] as i32];
            ensure!(cell[0] > 0 && cell[1] > 0, "empty ExHibit v1 load button image");
            Ok(Button { id, layer, rect: [origin[0] + at[0], origin[1] + at[1], cell[0], cell[1]], atlas, selected: false, shown })
        };
        let [ix, iy, idx, idy] = view.item_button.placement;
        let [mx, my, mdx, mdy] = view.memo_button.placement;
        for row in 0..items as i32 {
            screen.buttons.push(button(10 + row as u8, 0, [x, y], [ix + row * idx, iy + row * idy], &view.item_button.name, true)?);
        }
        for row in 0..items as i32 {
            screen.buttons.push(button(70 + row as u8, 1, memo_origin, [mx + row * mdx, my + row * mdy], &view.memo_button.name, false)?);
        }
        for p in 0..view.pages {
            let at = view.page_position(p).context("ExHibit v1 load page position")?;
            screen.buttons.push(button(40 + p as u8, 0, [x, y], at, &view.page_button.name, true)?);
        }
        screen.buttons.push(button(99, 0, [x, y], view.exit_button.placement, &view.exit_button.name, true)?);
        h.submit_engine(c, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
        screen.set_page(h, c, indices, page)?;
        Ok(screen)
    }

    /// Submit `ops`, dropping removals of layers that are not put.
    fn submit(&mut self, h: &mut dyn HostServices, c: ClientId, ops: Vec<Value>) -> Result<()> {
        let mut out = Vec::with_capacity(ops.len());
        for op in ops {
            let id = op["id"].as_u64().or_else(|| op["layer"]["id"].as_u64()).unwrap_or_default() as u32;
            match op["op"].as_str() {
                Some("remove") if !self.live.remove(&id) => continue,
                Some("put") => {
                    self.live.insert(id);
                }
                _ => {}
            }
            out.push(op);
        }
        if !out.is_empty() {
            h.submit_engine(c, 1, &serde_json::to_vec(&json!({"layers":out}))?)?;
        }
        Ok(())
    }

    fn opacity(&self) -> u8 {
        self.level.saturating_mul(16).min(255)
    }

    fn button_op(&self, i: usize, focused: bool) -> Value {
        let b = &self.buttons[i];
        let slot = self.slots[b.layer];
        let part = 1 + u32::from(b.id);
        if !b.shown {
            return json!({"op":"remove","id":id(slot, part)});
        }
        let cell = if b.selected { 2. } else if focused { 1. } else { 0. };
        json!({"op":"put","layer":{"id":id(slot, part),"order":[2,slot],"opacity":self.opacity(),
            "rect":b.rect,"uv":[cell / 3.,0.,(cell + 1.) / 3.,1.],"paint":{"kind":"image","asset":b.atlas}}})
    }

    /// createSaveList, setSaveMemoButton, setSavePage and updateSaveTargetMark.
    fn set_page(&mut self, h: &mut dyn HostServices, c: ClientId, indices: &Indices, page: i32) -> Result<()> {
        self.page = page;
        let (kind, first) = if page == AUTO_PAGE { (1, 0) } else { (0, page as usize * self.items) };
        let fonts = h.font_library(c)?;
        let print = self.slots[2];
        let mut ops = Vec::new();
        for line in 0..self.lines {
            ops.push(json!({"op":"remove","id":id(print, 128 + line as u32)}));
        }
        let (family, px, color, outline) = &self.font;
        let mut lines = 0;
        for row in 0..self.items {
            let slot = first + row;
            if slot >= indices.0[kind].len() {
                break;
            }
            let text = crysirror_resource::text_stream::decode_shift_jis(&indices.title(kind, slot), 1024)?;
            let (alias, glyphs) = fixed_pitch(fonts.as_ref(), family, *px, &text)?;
            let mut paint = json!({"kind":"glyph_run","font":alias,"size":px,"glyphs":glyphs,"color":color});
            if let Some(outline) = outline {
                paint["outline"] = json!({"radius":1,"kernel":"disk","color":outline});
            }
            let [x, y, w, height] = self.print;
            let top = row as i32 * LINE_STEP;
            let row_rect = [x, y + top, w.max(1), LINE_STEP.min(height - top).max(1)];
            ops.push(json!({"op":"put","layer":{"id":id(print, 128 + row as u32),"order":[2,print],
                "opacity":self.opacity(),"rect":row_rect,"paint":paint}}));
            lines += 1;
            let used = indices.used(kind, slot);
            if let Some(b) = self.buttons.iter_mut().find(|b| b.id == 70 + row as u8) {
                b.shown = used;
            }
        }
        self.lines = lines;
        for b in &mut self.buttons {
            if (40..50).contains(&b.id) {
                b.selected = i32::from(b.id - 40) == page;
            }
        }
        for i in 0..self.buttons.len() {
            ops.push(self.button_op(i, self.hover == Some(i)));
        }
        let mark = self.slots[4];
        let on_page = (page * self.items as i32..(page + 1) * self.items as i32).contains(&self.target);
        match (&self.mark, on_page) {
            (Some((path, size)), true) => {
                // getMarkerPosition: the marker base plus the item step per row.
                let row = self.target % self.items as i32;
                let [base, step] = [self.mark_base, self.mark_step];
                ops.push(json!({"op":"put","layer":{"id":id(mark, 0),"order":[2,mark],"opacity":self.opacity(),
                    "rect":[base[0] + row * step[0], base[1] + row * step[1], size[0], size[1]],
                    "paint":{"kind":"image","asset":path}}}));
            }
            _ => ops.push(json!({"op":"remove","id":id(mark, 0)})),
        }
        self.submit(h, c, ops)
    }
}

impl Screen {
    fn ids(&self) -> Vec<u32> {
        self.live.iter().copied().collect()
    }

    fn set_level(&mut self, h: &mut dyn HostServices, c: ClientId, level: u8) -> Result<()> {
        if level != self.level {
            self.level = level;
            let opacity = self.opacity();
            let ops: Vec<Value> = self.ids().into_iter().map(|id| json!({"op":"set_opacity","id":id,"opacity":opacity})).collect();
            h.submit_engine(c, 1, &serde_json::to_vec(&json!({"layers":ops}))?)?;
        }
        Ok(())
    }

    /// The slot sreg 5 records: `page * items + row` (also for the auto page).
    pub fn target(&self) -> i32 {
        self.target
    }

    /// One pass of the screen's message loop; true once it has closed.
    pub fn poll(&mut self, h: &mut dyn HostServices, c: ClientId, indices: &Indices, input: InputFrame,
        pointer: Option<[i32; 2]>) -> Result<bool> {
        let now = h.now_ms();
        match self.phase {
            Phase::FadeIn(start) => {
                let age = now.saturating_sub(start).min(self.fade_in);
                let level = if self.fade_in == 0 { 16 } else { (16 * age / self.fade_in) as u8 };
                self.set_level(h, c, level)?;
                if level >= 16 {
                    self.phase = Phase::Wait;
                }
                Ok(false)
            }
            Phase::Wait => {
                let hit = pointer.and_then(|[x, y]| self.buttons.iter().position(|b| {
                    let [bx, by, w, height] = b.rect;
                    b.shown && !b.selected && x >= bx && x < bx + w && y >= by && y < by + height
                }));
                if hit != self.hover {
                    let mut ops = Vec::new();
                    if let Some(i) = self.hover {
                        ops.push(self.button_op(i, false));
                    }
                    if let Some(i) = hit {
                        ops.push(self.button_op(i, true));
                    }
                    self.submit(h, c, ops)?;
                    self.hover = hit;
                }
                let pressed = input.buttons_pressed;
                let mut close = pressed & (buttons::MOUSE_RIGHT | buttons::ESCAPE) != 0;
                if pressed & buttons::MOUSE_LEFT != 0 {
                    self.pressed = hit;
                } else if input.buttons_down & buttons::MOUSE_LEFT == 0
                    && let Some(i) = self.pressed.take().filter(|i| Some(*i) == hit)
                {
                    let id = i32::from(self.buttons[i].id);
                    let items = self.items as i32;
                    match id {
                        10..=34 if id - 10 < items => {
                            let row = (id - 10) as usize;
                            let (kind, slot) = if self.page == AUTO_PAGE { (1, row) } else { (0, self.page as usize * self.items + row) };
                            // An unused row only logs "NoSave".
                            if indices.used(kind, slot) {
                                self.target = self.page * items + row as i32;
                                self.chosen = Some((kind, slot));
                                close = true;
                            }
                        }
                        40..=49 if id - 40 < self.pages => {
                            self.hover = None;
                            self.set_page(h, c, indices, id - 40)?;
                        }
                        99 => close = true,
                        _ => {}
                    }
                }
                if close {
                    self.phase = Phase::FadeOut(now, self.fade_out);
                }
                Ok(false)
            }
            Phase::FadeOut(start, ms) => {
                let age = now.saturating_sub(start).min(ms);
                let level = if ms == 0 { 0 } else { 16 - (16 * age / ms) as u8 };
                self.set_level(h, c, level)?;
                if age < ms {
                    return Ok(false);
                }
                let ops: Vec<Value> = self.ids().into_iter().map(|id| json!({"op":"remove","id":id})).collect();
                self.submit(h, c, ops)?;
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: u32, memo: &[u8]) -> Entry {
        Entry { key, memo: memo.to_vec() }
    }

    #[test]
    fn titles_follow_the_native_formats_and_restart_picks_the_newest_key() {
        let key = (46 << 25) | (11 << 21) | (27 << 16) | (16 << 11) | (30 << 5) | 27;
        let indices = Indices([vec![entry(0, b""), entry(key - 1, b"u")], vec![entry(key, b"scene")], vec![entry(key, b"q")]]);
        assert_eq!(indices.title(1, 0), b"000 26/11/27 16:30:54       scene");
        assert_eq!(indices.title(0, 0), b"000 --/--/-- --:--:--");
        assert!(indices.used(0, 1) && !indices.used(0, 0) && !indices.used(0, 7));
        // Equal keys keep the first kind scanned.
        assert_eq!(indices.latest(), Some((1, 0)));
    }

    #[test]
    fn restore_replays_sound_cg_frame_and_views_under_a_cover() {
        let regs = |i: i32| match i {
            4 => 3,
            10 => 812,
            11 => 0x10000,
            12..=15 => [0, 100, 800, 600][(i - 12) as usize],
            61 => 1,
            62 => 7,
            63 | 64 => 256,
            65 => -1,
            68 => -1,
            77 => 2,
            _ => 0,
        };
        let ops: Vec<u16> = restore_records(regs, |_| None).iter().map(|r| r.0).collect();
        assert_eq!(ops, [0x5e, 0x32, 0x4a, 0x48, 0x12, 0x13, 0x5f]);
        let records = restore_records(regs, |_| None);
        let clamped = restore_records(regs, |_| Some([800, 650]));
        assert_eq!(clamped[2].1[7..11], [0, 100, 800, 550]);
        assert_eq!(records[1].1, [7, 0, 256, 256, 1, 0]);
        assert_eq!(records[2].1, [812, 9, 16, 500, 0, 0, 0, 0, 100, 800, 600, -1, -1, 0x10000, 0]);
    }

    #[test]
    fn slot_bodies_round_trip_the_autosave_layout() -> Result<()> {
        let limits = Limits { regs: 4, sys: 4, strings: 2, cg: 1, scene: 1, sound: 1, characters: 0, messages: 32, locals: 20 };
        let mut body = crate::v1_save::write_integer_bank(4, |i| Ok(i * 3))?;
        crate::v1_save::append_string(&mut body, b"FCStrReg")?;
        body.extend(2u32.to_le_bytes());
        crate::v1_save::append_string(&mut body, b"")?;
        crate::v1_save::append_string(&mut body, b"title")?;
        let parsed = parse_body(&body, limits)?;
        assert_eq!(parsed.normal, [0, 3, 6, 9]);
        assert_eq!(parsed.strings, [b"".to_vec(), b"title".to_vec()]);
        assert!(parse_body(&body, Limits { regs: 5, ..limits }).is_err());
        Ok(())
    }
}
