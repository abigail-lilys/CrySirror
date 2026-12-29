// SPDX-License-Identifier: MPL-2.0
//! Modes 6 (save, row 224) and 7 (load, row 225): 20 pages of 5 slots.
//!
//! A page shows five plates (hover highlight, 80×60 thumbnail, day title
//! and the saved text in 12 px), page tabs chosen through a color-keyed hit
//! map (`0x0A0A0A × page`), go/back arrows and a sliding yes/no check. A
//! save hides the menus for one frame, captures the scene and keeps the
//! engine's 8×8 box average as the thumbnail. A load runs the engine's
//! teardown and resumes at POSITION_002 with `@01000(0) = 1`, where the
//! scripts reach POSITION_003 for the saved program state.
use super::{
    gfx::{Glyph, Layer, Picture},
    save,
    vm::Machine,
};
use anyhow::{Context, Result, bail};
use crysirror_core::{
    image_processing::{ImageJob, ImageProcessState},
    path::{Mount, VfsPath},
    service::{AudioRequest, HostServices},
};

/// `dword_8B44A0..`: plate titles by `@01005` day number.
const DAYS: [(i32, &str); 25] = [
    (29, "７月２９日（木）　晴れ"),
    (30, "７月３０日（金）　晴れ"),
    (31, "７月３１日（土）　晴れ"),
    (1, "８月１日（日）　晴れ"),
    (2, "８月２日（月）　晴れ"),
    (3, "８月３日（火）　晴れ"),
    (4, "８月４日（水）　晴れ"),
    (5, "８月５日（木）　晴れ"),
    (6, "８月６日（金）　晴れ"),
    (7, "８月７日（土）　雨"),
    (8, "８月８日（日）　晴れ"),
    (9, "８月９日（月）　晴れ"),
    (10, "８月１０日（火）　晴れ"),
    (11, "８月１１日（水）　晴れ"),
    (12, "８月１２日（木）　晴れ"),
    (13, "８月１３日（金）　晴れ"),
    (14, "８月１４日（土）　晴れ"),
    (15, "８月１５日（日）　晴れ"),
    (16, "８月１６日（月）　晴れ"),
    (17, "８月１７日（火）　雨"),
    (18, "８月１８日（水）　雨"),
    (19, "８月１９日（木）　雨"),
    (20, "８月２０日（金）　雨"),
    (21, "８月２１日（土）　晴れ"),
    (22, "エピローグ"),
];
const BASE: (i32, i32) = (152, 8);
const CHECK: [(i32, i32); 3] = [(95, 134), (216, 236), (340, 236)];

#[derive(Default)]
pub(super) struct Slots {
    /// Current page per screen (`dword_481D28` for save), 1..20.
    pages: [i32; 2],
    occupied: [bool; 5],
    /// The plate being saved or loaded and its slot number.
    target: usize,
    slot: u32,
    capture: Option<ImageJob>,
    thumbs: Vec<String>,
}

fn slot_number(page: i32, k: usize) -> u32 {
    (page * 5 - 4) as u32 + k as u32
}

impl Machine {
    fn slot_row(&self) -> (u16, usize, &'static str) {
        if self.native == 6 { (224, 0, "save") } else { (225, 1, "load") }
    }
    fn page(&self) -> i32 {
        let (_, i, _) = self.slot_row();
        self.ui.slots.pages[i].clamp(1, 20)
    }

    /// Draw the day title and saved text into plate text layer `k`.
    fn plate_text(&mut self, row: u16, k: usize, day: i32, text: &[u8], kinds: &[u8]) -> Result<()> {
        let Some(l) = self.grid.layers.get_mut(&(row, 170 + k as u16)) else {
            return Ok(());
        };
        l.glyphs.clear();
        let title = DAYS.iter().find(|(d, _)| *d == day).map_or("", |(_, t)| t);
        for (i, ch) in title.chars().enumerate() {
            l.glyphs.push(Glyph { ch, x: 4 + 12 * i as i32, y: 0, size: 14, color: 0 });
        }
        // The engine's plate layout: 12 px cells, 10 px double-byte advance,
        // 5 px single-byte advance, 14 px lines from y 16.
        let (mut x, mut y) = (0, 16);
        let mut i = 0;
        while i < text.len().min(0x400) && kinds[i] != 0 {
            let kind = kinds[i];
            if kind == 9 {
                x = 0;
                y += 14;
                i += 1;
                if y + 14 >= l.h {
                    break;
                }
                continue;
            }
            let n = if kind == 2 { 2 } else { 1 };
            let (s, _, _) = encoding_rs::SHIFT_JIS.decode(&text[i..(i + n).min(text.len())]);
            let ch = s.chars().next().unwrap_or(' ');
            if x + 14 >= l.w || (x + 26 >= l.w && !(kind == 2 && super::text::HANG.contains(&ch))) {
                x = 0;
                y += 14;
                if y + 14 >= l.h {
                    break;
                }
            }
            l.glyphs.push(Glyph { ch, x, y, size: 12, color: 0 });
            x += if kind == 2 { 10 } else { 5 };
            i += n;
        }
        self.redraw = true;
        Ok(())
    }

    /// Fill the five plates of the current page from the save files.
    fn read_page(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let (row, _, _) = self.slot_row();
        let page = self.page();
        for k in 0..5 {
            self.ui.slots.occupied[k] = false;
            let bytes = self.read_save(host, slot_number(page, k))?;
            let plate = match bytes.as_deref().map(save::plate).transpose()? {
                Some(Some(p)) => p,
                _ => {
                    if let Some(l) = self.grid.layers.get_mut(&(row, 160 + k as u16)) {
                        l.alpha = 0;
                    }
                    if let Some(l) = self.grid.layers.get_mut(&(row, 170 + k as u16)) {
                        l.glyphs.clear();
                    }
                    continue;
                }
            };
            self.ui.slots.occupied[k] = true;
            let (thumb, day, text, kinds) = plate;
            let path = self.upload_thumb(host, k, &thumb)?;
            if let Some(l) = self.grid.layers.get_mut(&(row, 160 + k as u16)) {
                l.picture = Picture::Generated(path);
                (l.w, l.h) = (80, 60);
                l.alpha = 256;
            }
            self.plate_text(row, k, day, &text, &kinds)?;
        }
        self.redraw = true;
        Ok(())
    }
    /// Publish a bottom-up BGR thumbnail as an image.
    fn upload_thumb(&mut self, host: &mut dyn HostServices, k: usize, bgr: &[u8]) -> Result<String> {
        let [w, h] = save::THUMB;
        let mut rgba = vec![255u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let s = ((h - 1 - y) * w + x) * 3;
                let d = (y * w + x) * 4;
                rgba[d..d + 3].copy_from_slice(&[bgr[s + 2], bgr[s + 1], bgr[s]]);
            }
        }
        let path = host.upload_rgba(self.id, 0x0790_1000 + k as u32, w as u32, h as u32, &rgba)?;
        let path = path.relative().to_owned();
        if !self.ui.slots.thumbs.contains(&path) {
            self.ui.slots.thumbs.push(path.clone());
        }
        Ok(path)
    }

    fn slots_setup(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let (row, _, dir) = self.slot_row();
        let f = |n: &str| format!("cg\\tip\\{dir}\\{n}.bmp");
        self.consume_clicks();
        self.ui.hover = [false; 16];
        self.ui_load(host, &f(&format!("dialog_{dir}")), row, 10)?;
        self.ui_load(host, &f("dialog_m"), row, 11)?;
        self.ui_button(row, 10, 11, BASE);
        self.ui_alpha(row, 11, 0);
        let go = (BASE.0 + 344, BASE.1 + 38);
        let back = (BASE.0 - 60, BASE.1 + 38);
        for (c, name, at, mask) in [
            (20u16, "arrow_go", (go.0 + 8, go.1), true),
            (21, "arrow_go_m", go, false),
            (22, "arrow_go2", go, true),
            (24, "arrow_go4", (go.0 + 8, go.1), true),
            (30, "arrow_back", (back.0 - 8, back.1), true),
            (31, "arrow_back_m", back, false),
            (32, "arrow_back2", back, true),
            (34, "arrow_back4", (back.0 - 8, back.1), true),
        ] {
            self.ui_load(host, &f(name), row, c)?;
            if let Some(l) = self.grid.layers.get_mut(&(row, c)) {
                (l.x, l.y) = at;
                l.alpha = 0;
                if mask {
                    l.mask = (i32::from(row), if c < 30 { 21 } else { 31 });
                }
            }
        }
        let plates = (BASE.0 + 18, BASE.1 + 62);
        for k in 0..5u16 {
            let y = plates.1 + 71 * i32::from(k);
            self.ui_load(host, &f("plate"), row, 40 + k)?;
            self.ui_load(host, &f("plate_m"), row, 45 + k)?;
            for c in [40 + k, 45 + k] {
                if let Some(l) = self.grid.layers.get_mut(&(row, c)) {
                    (l.x, l.y, l.alpha) = (plates.0, y, 0);
                }
            }
        }
        for p in 1..=20u16 {
            self.ui_load(host, &format!("cg\\tip\\save\\L{p:02}.bmp"), row, 100 + p)?;
            self.ui_load(host, &format!("cg\\tip\\save\\M{p:02}.bmp"), row, 130 + p)?;
            if let Some(l) = self.grid.layers.get_mut(&(row, 100 + p)) {
                (l.x, l.y, l.alpha) = (BASE.0 + 140, BASE.1 + 426, 0);
            }
            if let Some(l) = self.grid.layers.get_mut(&(row, 130 + p)) {
                (l.x, l.y, l.alpha) = (BASE.0 + 12 + 15 * (i32::from(p) - 1), BASE.1 + 40, 0);
            }
        }
        self.ui_load(host, &f("L_m"), row, 130)?;
        if let Some(l) = self.grid.layers.get_mut(&(row, 130)) {
            (l.x, l.y, l.alpha) = (BASE.0 + 16, BASE.1 + 45, 0);
        }
        let thumbs = (BASE.0 + 22, BASE.1 + 66);
        for k in 0..5u16 {
            self.ui_load(host, &f("thumb"), row, 160 + k)?;
            if let Some(l) = self.grid.layers.get_mut(&(row, 160 + k)) {
                (l.x, l.y, l.alpha) = (thumbs.0, thumbs.1 + 71 * i32::from(k), 0);
            }
            let mut t = Layer::new(Picture::Black, [210, 80]);
            t.kind = 2;
            t.color = 0;
            t.shadow = 0;
            t.cell = (12, 12);
            (t.x, t.y) = (256, 80 + 71 * i32::from(k));
            self.grid.insert((row, 170 + k), t)?;
        }
        self.read_page(host)?;
        self.ui.frames = 0;
        self.native_state = 1;
        Ok(())
    }

    /// The arrow images for the current page: the end-of-range arrow 4.
    fn arrows(&mut self, row: u16, hover_go: bool, hover_back: bool) {
        let page = self.page();
        let (a, b, c) = if page == 20 { (0, 0, 256) } else if hover_go { (0, 256, 0) } else { (256, 0, 0) };
        self.ui_alpha(row, 20, a);
        self.ui_alpha(row, 22, b);
        self.ui_alpha(row, 24, c);
        let (a, b, c) = if page == 1 { (0, 0, 256) } else if hover_back { (0, 256, 0) } else { (256, 0, 0) };
        self.ui_alpha(row, 30, a);
        self.ui_alpha(row, 32, b);
        self.ui_alpha(row, 34, c);
    }

    fn set_page(&mut self, host: &mut dyn HostServices, page: i32) -> Result<()> {
        let (row, i, _) = self.slot_row();
        let old = self.page() as u16;
        self.ui_alpha(row, 100 + old, 0);
        self.ui_alpha(row, 130 + old, 0);
        self.ui.slots.pages[i] = page.clamp(1, 20);
        let new = self.page() as u16;
        self.ui_alpha(row, 100 + new, 256);
        self.ui_alpha(row, 130 + new, 256);
        self.arrows(row, false, false);
        self.read_page(host)
    }

    /// Modes 6 and 7.
    pub fn slots(&mut self, host: &mut dyn HostServices) -> Result<()> {
        self.pulse(3);
        let glow = self.ui.pulses[3].0;
        let (row, _, _) = self.slot_row();
        let saving = self.native == 6;
        match self.native_state {
            0 => {
                if self.ui.slots.pages == [0, 0] {
                    self.ui.slots.pages = [1, 1];
                }
                self.slots_setup(host)?;
            }
            1 => self.native_state = 2,
            2 => {
                let (m, _) = self.pace(8);
                for (c, dx) in [(20u16, -1), (30, 1), (24, -1), (34, 1)] {
                    if let Some(l) = self.grid.layers.get_mut(&(row, c)) {
                        l.x += dx * m;
                    }
                }
                let page = self.page();
                let mut list = vec![(row, 10, 32), (row, 20, 32), (row, 30, 32)];
                if page == 20 {
                    list.push((row, 24, 32));
                }
                if page == 1 {
                    list.push((row, 34, 32));
                }
                if self.fades(&list, 8) {
                    self.native_state = 3;
                }
            }
            3 => {
                let page = self.page() as u16;
                self.ui_alpha(row, 100 + page, 256);
                self.ui_alpha(row, 130 + page, 256);
                self.ui.frames = 0;
                self.native_state = 4;
                self.slots_pick(host, row, saving)?;
            }
            4 => self.slots_pick(host, row, saving)?,
            5 | 6 => {
                let (m, _) = self.pace(8);
                if self.native_state == 5 {
                    for (c, dx) in [(20u16, 1), (24, 1), (30, -1), (34, -1)] {
                        if let Some(l) = self.grid.layers.get_mut(&(row, c)) {
                            l.x += dx * m;
                        }
                    }
                    for c in (160..165).chain(170..175).chain(40..45) {
                        self.ui_alpha(row, c, 0);
                    }
                    let page = self.page() as u16;
                    self.ui_alpha(row, 100 + page, 0);
                    self.ui_alpha(row, 130 + page, 0);
                    let list = [(row, 10, -32), (row, 20, -32), (row, 24, -32), (row, 30, -32), (row, 34, -32)];
                    if self.fades(&list, 8) {
                        self.slots_close(host)?;
                        if self.ui.from == 1 {
                            self.native_state = 6;
                        } else {
                            (self.native, self.native_state, self.ui.from) = (2, 3, 4);
                        }
                    }
                } else if self.fades(&[(200, 1, -16)], 8) {
                    (self.native, self.native_state, self.ui.from) = (1, 3, 4);
                }
            }
            10 => {
                let dir = if saving { "savecheck" } else { "loadcheck" };
                self.ui_load(host, &format!("cg\\tip\\save\\{dir}_dialog.bmp"), row, 200)?;
                self.ui_load(host, &format!("cg\\tip\\save\\{dir}_dialog_m.bmp"), row, 201)?;
                self.ui_button(row, 200, 201, CHECK[0]);
                self.ui_alpha(row, 201, 0);
                for (base, name, at) in [(210u16, "yes", CHECK[1]), (220, "no", CHECK[2])] {
                    for (k, part) in ["off", "on", "light", "m", "c"].iter().enumerate() {
                        self.ui_load(host, &format!("cg\\tip\\save\\savecheck_{name}_{part}.bmp"), row, base + k as u16)?;
                    }
                    for c in [base, base + 1, base + 2] {
                        self.ui_button(row, c, base + 3, at);
                    }
                    self.ui_alpha(row, base + 3, 0);
                    if let Some(l) = self.grid.layers.get_mut(&(row, base + 4)) {
                        (l.x, l.y, l.alpha) = (at.0, at.1, 0);
                    }
                }
                self.ui.hover = [false; 16];
                self.ui.frames = 0;
                self.native_state = 20;
            }
            20 => {
                let (m, _) = self.pace(8);
                for (c, dy) in [(200u16, 2), (210, -2), (220, -2), (211, -2), (212, -2), (214, -2), (221, -2), (222, -2), (224, -2)] {
                    if let Some(l) = self.grid.layers.get_mut(&(row, c)) {
                        l.y += dy * m;
                    }
                }
                if self.fades(&[(row, 200, 32), (row, 210, 32), (row, 220, 32)], 8) {
                    self.native_state = 21;
                }
            }
            21 => {
                let left = self.clicked().0;
                let saved = self.ui.glow;
                self.ui.glow = glow;
                let yes = self.hover(host, 0, row, [210, 211, 212], 214)? && left;
                let no = self.hover(host, 1, row, [220, 221, 222], 224)? && left;
                self.ui.glow = saved;
                let cancel = self.clicked().1 || self.pad_edge(5);
                if yes {
                    self.ui_se(host, "dat\\select.wav")?;
                    self.ui_load(host, "cg\\black.bmp", 255, 1)?;
                    self.ui_alpha(255, 1, 0);
                    self.ui.frames = 0;
                    self.native_state = 23;
                } else if no || cancel {
                    self.ui_se(host, "dat\\cancel.wav")?;
                    self.ui_alpha(row, 221, 0);
                    self.ui_alpha(row, 222, 0);
                    self.ui.frames = 0;
                    self.native_state = 22;
                }
            }
            22 | 30 => {
                if self.fades(&[(row, 200, -64), (row, 210, -64), (row, 220, -64)], 4) {
                    self.grid.layers.retain(|&(n, c), _| !(n == row && (200..=225).contains(&c)));
                    self.grid.layers.remove(&(255, 1));
                    for c in 40..45 {
                        self.ui_alpha(row, c, 0);
                    }
                    self.ui.hover = [false; 16];
                    self.native_state = 3;
                }
            }
            23 if saving => self.save_slot(host)?,
            23 => {
                self.ui_fade(255, 1, 16);
                self.ui.frames += 1;
                if self.ui.frames == 16 {
                    self.load_slot(host)?;
                }
            }
            s => bail!("YSTB 119 save/load state {s}"),
        }
        self.consume_clicks();
        Ok(())
    }

    fn slots_close(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let (row, _, _) = self.slot_row();
        self.ui_del_row(row);
        for p in std::mem::take(&mut self.ui.slots.thumbs) {
            host.release_image_resource(self.id, &p)?;
        }
        Ok(())
    }

    /// State 4: arrows, plates and page tabs.
    fn slots_pick(&mut self, host: &mut dyn HostServices, row: u16, saving: bool) -> Result<()> {
        let left = self.clicked().0;
        let page = self.page();
        // The tab map's gray level names the page.
        let tab = self.ui_hit(host, row, 130)?.unwrap_or(-1);
        if tab > 0 && left {
            if let Some(p) = (1..=20).find(|p| tab == 0x0A_0A0A * p) {
                self.ui_se(host, "dat\\select.wav")?;
                self.set_page(host, p)?;
                return Ok(());
            }
        }
        let go = self.ui_hit(host, row, 21)? == Some(0);
        let back = self.ui_hit(host, row, 31)? == Some(0);
        self.arrows(row, go, back);
        let mut plate = None;
        for k in 0..5u16 {
            let on = self.ui_hit(host, row, 45 + k)? == Some(0);
            self.ui_alpha(row, 40 + k, if on { 256 } else { 0 });
            if on {
                plate = Some(k as usize);
            }
        }
        let cancel = self.clicked().1 || self.pad_edge(5);
        if left && go && page < 20 {
            self.ui_se(host, "dat\\select.wav")?;
            self.set_page(host, page + 1)?;
        } else if left && back && page > 1 {
            self.ui_se(host, "dat\\select.wav")?;
            self.set_page(host, page - 1)?;
        } else if let (true, Some(k)) = (left, plate) {
            if saving || self.ui.slots.occupied[k] {
                self.ui_se(host, "dat\\select.wav")?;
                self.ui.slots.target = k;
                self.ui.slots.slot = slot_number(page, k);
                self.ui.frames = 0;
                self.native_state = 10;
            }
        } else if cancel {
            self.ui_se(host, "dat\\cancel.wav")?;
            self.ui.frames = 0;
            self.native_state = 5;
        }
        Ok(())
    }

    /// Save state 23: capture the scene without the menus, then write.
    fn save_slot(&mut self, host: &mut dyn HostServices) -> Result<()> {
        const MENUS: [u16; 3] = [224, 220, 255];
        if self.ui.slots.capture.is_none() {
            self.set_visible(&MENUS, false);
            if let Some(l) = self.grid.layers.get_mut(&(200, 1)) {
                l.visible = false;
            }
            self.publish(host)?;
            self.ui.slots.capture = Some(host.begin_frame_capture(self.id)?);
            return Ok(());
        }
        let job = self.ui.slots.capture.as_mut().unwrap();
        let image = match job.poll()? {
            ImageProcessState::Pending => return Ok(()),
            ImageProcessState::Failed(e) => bail!("YSTB 119 save thumbnail: {e}"),
            ImageProcessState::Ready(image) => image,
        };
        self.ui.slots.capture = None;
        self.set_visible(&MENUS, true);
        if let Some(l) = self.grid.layers.get_mut(&(200, 1)) {
            l.visible = true;
        }
        // The engine's 8×8 box average over the 640×480 screen.
        let [w, h] = image.size();
        let rgba = image.rgba();
        let [tw, th] = save::THUMB;
        let mut bgr = vec![0u8; tw * th * 3];
        for ty in 0..th {
            for tx in 0..tw {
                let mut sum = [0u32; 3];
                for y in ty * 8..ty * 8 + 8 {
                    for x in tx * 8..tx * 8 + 8 {
                        let (sx, sy) = (x * w as usize / 640, y * h as usize / 480);
                        let p = (sy * w as usize + sx) * 4;
                        for c in 0..3 {
                            sum[c] += u32::from(*rgba.get(p + c).unwrap_or(&0));
                        }
                    }
                }
                let d = ((th - 1 - ty) * tw + tx) * 3;
                bgr[d..d + 3].copy_from_slice(&[(sum[2] / 64) as u8, (sum[1] / 64) as u8, (sum[0] / 64) as u8]);
            }
        }
        let queue = save::queue_arrays(&self.text.queue)?;
        let day = self.var(1005, 0);
        let state = self.save_state();
        let globals: Vec<Vec<u8>> = save::GLOBALS.iter().map(|&(id, n)| self.global_bytes(id, n)).collect();
        let bytes = save::encode(&bgr, day, (&queue[0], &queue[1]), &state, &queue, &globals)?;
        let slot = self.ui.slots.slot;
        let storage = host.storage(self.id)?;
        storage.write_atomic(&VfsPath::new(Mount::Save, &format!("save/{slot:03}.dat"))?, &bytes)?;
        let k = self.ui.slots.target;
        let (row, _, _) = self.slot_row();
        let path = self.upload_thumb(host, k, &bgr)?;
        if let Some(l) = self.grid.layers.get_mut(&(row, 160 + k as u16)) {
            l.picture = Picture::Generated(path);
            (l.w, l.h, l.alpha) = (80, 60, 256);
        }
        self.plate_text(row, k, day, &queue[0], &queue[1])?;
        self.ui.slots.occupied[k] = true;
        self.save_system(host)?;
        self.ui.frames = 0;
        self.native_state = 30;
        Ok(())
    }

    /// Load state 23: drop the scene, restore the globals and restart at
    /// POSITION_002 so the scripts load the slot (`sub_43F018`).
    fn load_slot(&mut self, host: &mut dyn HostServices) -> Result<()> {
        let slot = self.ui.slots.slot;
        let bytes = self.read_save(host, slot)?.context("YSTB 119 load slot vanished")?;
        anyhow::ensure!(save::plate(&bytes)?.is_some(), "YSTB 119 save slot {slot} is not version 120");
        self.set_var(1040, 0, 0)?;
        self.set_var(1048, 0, 0)?;
        for ch in 1..=4 {
            host.submit_audio(self.id, AudioRequest::Stop { channel: super::vm::WAV_CHANNEL + ch, fade_ms: 0.0 })?;
        }
        self.slots_close(host)?;
        for row in [220, 11, 10, 140, 160, 195, 196, 145] {
            self.ui_del_row(row);
        }
        self.ui_load(host, "cg\\black.bmp", 10, 1)?;
        if let Some(l) = self.grid.layers.get_mut(&(170, 1)) {
            l.visible = true;
        }
        self.ui_alpha(200, 1, 0);
        self.reset_text();
        self.backlog.clear(true);
        for (&(id, _), part) in save::GLOBALS.iter().zip(save::globals(&bytes)?) {
            self.set_global_bytes(id, part)?;
        }
        self.load_slot = slot;
        // The black curtain on 255,1 stays; the load script fades it out.
        self.save_system(host)?;
        let p = self.positions[1];
        self.resume(host, p)?;
        self.set_var(1000, 0, 1)?;
        (self.native, self.native_state, self.ui.from) = (0, 0, 7);
        self.ui.frames = 0;
        self.text_stop = false;
        Ok(())
    }
}
