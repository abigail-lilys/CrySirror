use super::*;
use crate::profile::CANVAS;
const FULL: [u32; 4] = [0, 0, 1280, 720];
const WHITE: [u8; 4] = [255; 4];
const NAVY: [u8; 4] = [15, 46, 76, 255];

fn inside(i: InputFrame, [x, y, w, h]: [u32; 4]) -> bool {
    (x as i32..(x + w) as i32).contains(&i.pointer_x)
        && (y as i32..(y + h) as i32).contains(&i.pointer_y)
}
fn toolbar(id: usize) -> [u32; 4] {
    match id {
        13 => [1167, 677, 41, 43],
        14 => [1229, 550, 41, 41],
        _ => [578 + 44 * id as u32, 679, 37, 41],
    }
}
fn row(i: usize) -> [u32; 4] {
    [18, 82 + 82 * i as u32, 948, 78]
}
fn draw_photo(v: &mut View, id: u32, photo: &flow::Picture) {
    if photo.path.is_empty() {
        return;
    }
    // 49e751 and 49e848 set surface translation and scale. In particular
    // FK004B translates the doubled 720-high image by -700. Clip the
    // transformed destination, never sample outside the source.
    let [x, y] = photo.offset;
    let z = photo.zoom as f32 / 100.;
    let [w, h] = CANVAS.map(|v| v as f32);
    let rect = json!([x, y, w * z, h * z]);
    let item = v.layer(id, FULL, json!({"kind":"image","asset":photo.path}), None);
    item["layer"]["rect"] = rect.clone();
    if let Some(face) = &photo.overlay {
        let layer = &mut v.layer(id + 1, FULL, json!({"kind":"image","asset":face}), None)["layer"];
        layer["rect"] = rect;
        layer["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
    }
}
#[test]
fn translated_double_size_background_clips_at_canvas_not_uv() {
    let mut v = View::default();
    let picture = flow::Picture {
        path: "a".into(),
        offset: [0, -700],
        zoom: 200,
        overlay: Some("b".into()),
    };
    draw_photo(&mut v, 4, &picture);
    for id in [4, 5] {
        assert_eq!(v.0[&id]["layer"]["rect"], json!([0, -700, 2560., 1440.]));
        assert!(v.0[&id]["layer"]["uv"].is_null());
    }
}
fn option_rect(index: usize) -> [u32; 4] {
    [151, 164 + 84 * index as u32, 978, 72]
}
impl Session {
    pub(super) fn choice_input(
        &mut self,
        h: &mut dyn HostServices,
        pool: &TaskPool,
        input: InputFrame,
        cancel: bool,
    ) -> Result<bool> {
        let n = self.flow.choices.len();
        let hit = (0..n).find(|&i| inside(input, option_rect(i)));
        let p = input.buttons_pressed;
        if p & buttons::UP != 0 {
            self.focus = Some((self.focus.unwrap_or(0) + n - 1) % n)
        }
        if p & buttons::DOWN != 0 {
            self.focus = Some(self.focus.map_or(0, |k| (k + 1) % n))
        }
        if cancel {
            self.focus = None;
        }
        let choice = crate::released(input, &mut self.pressed, hit).or_else(|| {
            if p & buttons::ENTER != 0 {
                self.focus.or(hit)
            } else {
                None
            }
        });
        if let Some(i) = choice {
            self.flow.select(self.flow.choices[i].0)?;
            self.screen = Screen::Running;
            self.notice.clear();
            self.hover = None;
            self.focus = None;
            return Ok(false);
        }
        self.hover = (0..=14).find(|&id| inside(input, toolbar(id)));
        if p & buttons::F5 != 0 {
            self.store(h, pool, Some(7))?;
        } else if p & buttons::F9 != 0 {
            self.load(h, pool, 7)?;
        } else if p & buttons::MOUSE_LEFT != 0 {
            self.focus = None;
            match self.hover {
                Some(0) => self.menu = Some(Menu::Load),
                Some(1) => self.menu = Some(Menu::Save),
                Some(2) => self.load(h, pool, 7)?,
                Some(3) => self.store(h, pool, Some(7))?,
                Some(10) => self.menu = Some(Menu::Settings),
                Some(11) => self.menu = Some(Menu::Return),
                Some(12) => self.menu = Some(Menu::Exit),
                _ => {}
            }
        }
        self.pointed = hit;
        Ok(true)
    }
    fn options(&self, v: &mut View) {
        for (i, (_, text)) in self.flow.choices.iter().enumerate() {
            let id = 80 + 4 * i as u32;
            let rect = option_rect(i);
            let row = if self.pressed == Some(i) {
                2
            } else {
                u32::from(self.focus.or(self.pointed) == Some(i))
            };
            let y = 440. + 76. * row as f32;
            // Preserve the emblem and rounded end caps while extending the center.
            for (j, x, width, u, w) in [
                (0, 0, 116, 0, 116),
                (1, 116, 746, 116, 464),
                (2, 862, 116, 580, 116),
            ] {
                v.layer(
                    210 + i as u32 * 3 + j,
                    [rect[0] + x, rect[1], width, rect[3]],
                    json!({"kind":"image","asset":"silky/layer/MESSAGE_P.AKB"}),
                    Some([
                        u as f32 / 1480.,
                        y / 920.,
                        (u + w) as f32 / 1480.,
                        (y + 76.) / 920.,
                    ]),
                )["layer"]["order"] = json!([id, j]);
            }
            let [x, y, _, _] = rect;
            v.text(id + 1, [x + 120, y + 21, 858, 42], 26, [0, 0, 0, 255], text);
            v.text(id + 2, [x + 118, y + 19, 858, 42], 26, WHITE, text);
        }
    }

    pub(super) fn menu_input(
        &mut self,
        h: &mut dyn HostServices,
        pool: &TaskPool,
        input: InputFrame,
        cancel: bool,
    ) -> Result<bool> {
        let menu = self.menu.unwrap();
        let click = input.buttons_pressed & buttons::MOUSE_LEFT != 0;
        if menu == Menu::Bonus {
            self.hover = self.buttons[profile::BUTTONS..]
                .iter()
                .position(|b| b.contains(input.pointer_x, input.pointer_y));
            if cancel || (click && self.hover == Some(3)) {
                self.menu = None;
                self.notice.clear();
            } else if click && self.hover.is_some() {
                self.notice = "Gallery playback is outside the opening preview".into();
            }
            return Ok(false);
        }
        self.hover = (0..7).find(|&i| inside(input, row(i)));
        if cancel || (click && inside(input, [1070, 585, 194, 130])) {
            if menu == Menu::Settings {
                self.store(h, pool, None)?;
            }
            self.menu = None;
            return Ok(false);
        }
        if !click {
            return Ok(false);
        }
        match menu {
            Menu::Load | Menu::Save => {
                if let Some(i) = self.hover {
                    if menu == Menu::Load {
                        self.load(h, pool, i)?
                    } else {
                        self.store(h, pool, Some(i))?
                    }
                }
            }
            Menu::Settings => {
                let s = &mut self.data.settings;
                let pct = ((input.pointer_x - 420) * 100 / 490).clamp(0, 100) as u8;
                match self.hover {
                    Some(0) => s.speed = pct,
                    Some(1) => s.auto_speed = pct,
                    Some(2) => s.volume[1] = pct,
                    Some(3) => s.volume[3] = pct,
                    Some(4) => s.volume[2] = pct,
                    Some(5) => s.movies = !s.movies,
                    Some(6) => s.progressive = !s.progressive,
                    _ => {}
                }
            }
            Menu::Exit | Menu::Return => {
                if inside(input, [400, 370, 220, 66]) {
                    if menu == Menu::Exit {
                        return Ok(true);
                    }
                    self.restart(h)?;
                } else if inside(input, [660, 370, 220, 66]) {
                    self.menu = None;
                }
            }
            Menu::Bonus => unreachable!(),
        }
        Ok(false)
    }

    pub(super) fn message_input(
        &mut self,
        h: &mut dyn HostServices,
        pool: &TaskPool,
        input: InputFrame,
        advance: bool,
        cancel: bool,
        fast: bool,
    ) -> Result<bool> {
        let pressed = input.buttons_pressed;
        let click = pressed & buttons::MOUSE_LEFT != 0;
        let now = h.now_ms();
        self.hover = (0..=14).find(|&i| inside(input, toolbar(i)));
        if self.hidden || cancel || pressed & buttons::SPACE != 0 {
            if advance || cancel || pressed & buttons::SPACE != 0 {
                self.hidden = !self.hidden;
            }
            self.auto = false;
            self.skip = false;
            return Ok(true);
        }
        if pressed != 0 {
            self.notice.clear();
        }
        if pressed & buttons::F5 != 0 {
            self.store(h, pool, Some(7))?;
            return Ok(true);
        }
        if pressed & buttons::F9 != 0 {
            self.load(h, pool, 7)?;
            return Ok(true);
        }
        if click && let Some(id) = self.hover {
            let was_auto = self.auto;
            let was_skip = self.skip;
            self.skip = false;
            self.auto = false;
            self.read_only = id == 7;
            match id {
                0 => self.menu = Some(Menu::Load),
                1 => self.menu = Some(Menu::Save),
                2 => self.load(h, pool, 7)?,
                3 => self.store(h, pool, Some(7))?,
                4 => self.sound.voice(
                    h,
                    self.client,
                    self.flow.voice.as_deref(),
                    &self.data.settings,
                )?,
                6 => self.auto = !was_auto,
                7 if self.data.has_read(&self.flow) => self.skip = !was_skip,
                8 => self.skip = !was_skip,
                10 => self.menu = Some(Menu::Settings),
                11 => self.menu = Some(Menu::Return),
                12 => self.menu = Some(Menu::Exit),
                13 | 14 => self.hidden = true,
                _ => self.notice = "Unavailable in this preview".into(),
            }
            return Ok(true);
        }
        if advance && (self.auto || self.skip) {
            self.auto = false;
            self.skip = false;
            return Ok(true);
        }
        let total = self.flow.text.chars().count();
        self.shown = self
            .clock
            .reveal(&self.data.settings, &self.flow.text, self.shown, now)
            .min(total);
        if advance && self.shown < total && !fast {
            self.shown = total;
            return Ok(true);
        }
        let auto = self.auto
            && self.data.settings.auto_message_ready(
                &self.flow.text,
                now.saturating_sub(self.start),
                self.shown == total,
                if self.flow.voice.is_some() {
                    Some(self.sound.channel_busy(h, self.client, 1)?)
                } else {
                    None
                },
            );
        if !advance && !auto && !fast {
            return Ok(true);
        }
        self.data.mark_read(&self.flow);
        self.flow.turn(&self.scripts)?;
        self.screen = Screen::Running;
        self.notice.clear();
        Ok(false)
    }

    fn dialog(&self, v: &mut View) {
        let size = [1480, 920];
        let panel = v.atlas(30, "MESSAGE_P", size, [0, 500, 1280, 220], [0, 0]);
        panel["layer"]["opacity"] = json!(153);
        panel["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
        let pattern = v.atlas(31, "MESSAGE_P", size, [0, 500, 1280, 220], [0, 220]);
        pattern["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
        if let Some(pair) = &self.flow.portrait {
            for (n, path) in pair.iter().enumerate() {
                let layer = v.layer(
                    32 + n as u32,
                    [0, 0, 819, 819],
                    json!({"kind":"image","asset":path}),
                    None,
                );
                // The message sprite uses a 0.4 scale on both axes (47e3b7).
                layer["layer"]["rect"] = json!([-284, 320, 819.2, 819.2]);
                layer["layer"]["blend"] = json!({"stored_byte":{"mode":"alpha_over255"}});
            }
        }
        for id in 0..=14 {
            let focus = usize::from(
                self.hover == Some(id) || (id == 6 && self.auto) || (id == 8 && self.skip),
            ) as u32;
            let src = match id {
                13 => [696, 569 + 43 * focus],
                14 => [737, 440 + 42 * focus],
                _ => [778 + 37 * id as u32, 440 + 42 * focus],
            };
            v.atlas(40 + id as u32, "MESSAGE_P", size, toolbar(id), src);
        }
        if let Some(row) = spec::nameplate(&self.flow.speaker) {
            v.atlas(
                60,
                "NAMEPLATE",
                [376, 1850],
                [265, 507, 376, 56],
                [0, row * 56],
            );
        } else if !self.flow.speaker.is_empty() {
            v.text(
                60,
                [282, 534, 780, 35],
                24,
                [0, 0, 0, 255],
                &self.flow.speaker,
            );
            v.text(61, [280, 532, 780, 35], 24, WHITE, &self.flow.speaker);
        }
        let text = self.flow.text.chars().take(self.shown).collect::<String>();
        // START initializes 28 px glyphs with an independent 36 px line pitch.
        for (i, line) in text.split('\n').enumerate() {
            let id = 65 + 2 * i as u32;
            let top = 567 + 36 * i as u32;
            v.text(id, [282, top + 2, 920, 38], 28, [0, 0, 0, 255], line);
            v.text(id + 1, [280, top, 920, 38], 28, WHITE, line);
        }
        if self.screen == Screen::Message && self.shown >= self.flow.text.chars().count() {
            v.atlas(64, "MESSAGE_P", size, [1174, 597, 65, 65], [1350, 0]);
        }
    }
    fn menu_view(&self, v: &mut View, m: Menu) {
        match m {
            Menu::Save | Menu::Load | Menu::Settings => {
                if m == Menu::Settings {
                    v.panel(100, FULL, [225, 244, 255, 255]);
                    v.text(101, [28, 22, 900, 52], 32, NAVY, "Settings");
                } else {
                    v.pic(
                        100,
                        FULL,
                        if m == Menu::Save {
                            "silky/layer/SAVE_BG.AKB"
                        } else {
                            "silky/layer/LOAD_BG.AKB"
                        },
                    );
                }
                for i in 0..7 {
                    let id = 110 + i as u32 * 4;
                    let rect = row(i);
                    v.panel(
                        id,
                        rect,
                        if self.hover == Some(i) {
                            [166, 222, 250, 255]
                        } else {
                            [255, 255, 255, 192]
                        },
                    );
                    let s = &self.data.settings;
                    let title = if m == Menu::Settings {
                        let key = [
                            "Text speed",
                            "Auto speed",
                            "Music",
                            "Voice",
                            "Effects",
                            "Movies",
                            "Progressive text",
                        ][i];
                        if i < 5 {
                            let value =
                                [s.speed, s.auto_speed, s.volume[1], s.volume[3], s.volume[2]][i];
                            v.panel(id + 2, [420, rect[1] + 32, 490, 12], [130, 160, 195, 255]);
                            if value > 0 {
                                v.panel(
                                    id + 3,
                                    [420, rect[1] + 32, 490 * value as u32 / 100, 12],
                                    [7, 105, 183, 255],
                                );
                            }
                            format!("{key}   {value}%")
                        } else {
                            let enabled = if i == 5 { s.movies } else { s.progressive };
                            format!("{key}   {}", if enabled { "ON" } else { "OFF" })
                        }
                    } else {
                        format!(
                            "{:02}    {}",
                            i + 1,
                            self.data.slots[i].as_ref().map_or_else(
                                || "---".into(),
                                |s| s.route.as_ref().map_or_else(
                                    || format!("FK001.MES    {:03}", s.page),
                                    |r| format!(
                                        "{}   L{}   {}  {}",
                                        r.module,
                                        r.label,
                                        s.page,
                                        if r.selecting { "Choice" } else { "" }
                                    )
                                )
                            )
                        )
                    };
                    v.text(id + 1, [42, rect[1] + 23, 750, 44], 25, NAVY, &title);
                }
                v.panel(140, [1080, 606, 172, 78], [33, 96, 165, 255]);
                v.text(141, [1130, 628, 120, 44], 26, WHITE, "Back");
            }
            Menu::Bonus => {}
            Menu::Return | Menu::Exit => {
                v.panel(100, [305, 246, 670, 230], [8, 22, 50, 241]);
                let prompt = if m == Menu::Return {
                    "Return to title?"
                } else {
                    "Exit game?"
                };
                v.text(101, [360, 287, 596, 62], 28, WHITE, prompt);
                {
                    for (id, x, label) in [(102, 400, "Yes"), (104, 660, "No")] {
                        v.panel(id, [x, 370, 220, 66], [43, 110, 180, 255]);
                        v.text(id + 1, [x + 80, 389, 125, 40], 26, WHITE, label);
                    }
                }
            }
        }
    }
    pub(super) fn draw(&mut self, h: &mut dyn HostServices) -> Result<()> {
        let mut v = View::default();
        v.panel(1, FULL, [0, 0, 0, 255]);
        if let Some(Wait::Blend(t) | Wait::Surface(t)) = self.wait.as_ref()
            && let Some(old) = &self.flow.previous
        {
            draw_photo(&mut v, 2, old);
            draw_photo(&mut v, 4, &self.flow.bg);
            for id in [4, 5] {
                if let Some(op) = v.0.get_mut(&id) {
                    if let Some(rule) = t.rule {
                        op["layer"]["filter"] = json!({"mask":{"asset":self.rules[&rule],"channel":"red","scale":-1.0,"offset":t.offset()}})
                    } else {
                        op["layer"]["opacity"] = json!(t.opacity())
                    }
                }
            }
        } else {
            draw_photo(&mut v, 4, &self.flow.bg);
        }
        if (self.screen == Screen::Movie || self.flow.looping.is_some())
            && let Some(surface) = &self.surface
        {
            let info = h.media_info(self.client, 0)?;
            ensure!(info.phase != MediaPhase::Failed, "movie decoder failed");
            if info.published_frames > 0 {
                v.pic(6, FULL, surface)
            }
        }
        self.stage(&mut v)?;
        if let Some(Wait::Cover { tween, reveal }) = &self.wait {
            if let Some(rule) = tween.rule {
                let op = v.layer(
                    10,
                    FULL,
                    json!({"kind":"image","asset":"silky/layer/BLACK.AKB"}),
                    None,
                );
                op["layer"]["filter"] = json!({"mask":{"asset":self.rules[&rule],"channel":"red","scale":-1.0,"offset":if *reveal{512-tween.offset()}else{tween.offset()}}});
            } else {
                v.panel(
                    10,
                    FULL,
                    [
                        0,
                        0,
                        0,
                        if *reveal {
                            255 - tween.opacity()
                        } else {
                            tween.opacity()
                        },
                    ],
                );
            }
        } else if self.flow.covered {
            v.panel(10, FULL, [0, 0, 0, 255]);
        }
        if let Some(op) = v.0.get_mut(&10) {
            op["layer"]["order"] = json!([29, 0])
        }
        match self.screen {
            Screen::Title => {
                if let Some(path) = &self.flow.title_alt {
                    v.pic(11, FULL, path)
                }
                let bonus = self.menu == Some(Menu::Bonus);
                let group = if bonus {
                    &self.buttons[profile::BUTTONS..]
                } else {
                    &self.buttons[..profile::BUTTONS]
                };
                for (id, b) in group.iter().enumerate() {
                    let row = if Some(id) == self.hover {
                        if self.pressed == Some(id) { 2 } else { 1 }
                    } else {
                        0
                    };
                    let mut dest = b.rect;
                    if !bonus {
                        dest[1] = crate::motion::button_y(
                            self.data
                                .settings
                                .effect_time(h.now_ms().saturating_sub(self.start)),
                            id,
                        );
                    }
                    v.layer(
                        20 + id as u32,
                        dest,
                        json!({"kind":"image","asset":spec::ATLAS}),
                        Some(b.uv(row, spec::ATLAS_SIZE)),
                    );
                }
            }
            Screen::Message if !self.hidden => self.dialog(&mut v),
            Screen::Choice => {
                self.dialog(&mut v);
                self.options(&mut v);
            }
            Screen::Boundary => {
                v.panel(90, [100, 290, 1080, 140], [15, 30, 60, 245]);
                v.text(
                    91,
                    [130, 316, 1030, 100],
                    26,
                    WHITE,
                    "FK005.MES reached. End of the first-choice preview.\nClick to return to title.",
                );
            }
            _ => {}
        }
        if let Some(m) = self.menu {
            self.menu_view(&mut v, m)
        }
        if !self.notice.is_empty()
            && (!matches!(self.notice.as_str(), "Saved" | "Loaded")
                || h.now_ms().saturating_sub(self.notice_time) < 1200)
        {
            v.panel(200, [4, 4, 640, 42], NAVY);
            v.text(201, [16, 12, 610, 32], 20, WHITE, &self.notice);
        }
        let mut changes = Vec::new();
        for id in self.last.keys().filter(|id| !v.0.contains_key(id)) {
            changes.push(json!({"op":"remove","id":id}));
        }
        for (id, op) in &v.0 {
            if self.last.get(id) != Some(op) {
                changes.push(op.clone())
            }
        }
        if !changes.is_empty() {
            h.submit_engine(
                self.client,
                1,
                &serde_json::to_vec(&json!({"layers":changes}))?,
            )?;
            self.last = v.0;
        }
        Ok(())
    }
}
