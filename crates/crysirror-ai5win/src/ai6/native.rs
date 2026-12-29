//! AI6WIN native functions. Selectors and arguments pop in source order.
mod gallery;
use super::machine::Vm;
use crate::audio::Channel;
use crate::engine::{
    Engine, Key,
    Param::{Number, Text},
    R,
};
use crate::gfx::rect;
use crysirror_system35::Stop;

const SCREEN: crate::gfx::Rect = rect(0, 0, 640, 480);

impl Vm {
    pub(super) async fn system(&mut self, e: &mut Engine, n: u32) -> R {
        let op = self.num()?;
        match (n, op) {
            (1, 0) => {
                let _default = self.num()?;
                self.choices.clear();
            }
            (11, 0) => {
                let n = self.num()?;
                self.append((n as i32).to_string().as_bytes())?;
            }
            (10, 0) => {
                let [x, y] = self.args()?;
                e.text.size = y.clamp(1, 96) as i32;
                let w = e.p.words;
                e.set_sw(w.char_space, x);
                e.set_sw(w.line_space, y + 2);
            }
            (12, 0 | 1) => e.show_cursor(op == 0),
            (12, 2) => {
                let (x, y) = e.pointer();
                self.banks.vars[27] = Number(x as u32);
                self.banks.vars[28] = Number(y as u32);
            }
            (12, 3) => {
                let [x, y] = self.args()?;
                let (old_x, old_y) = e.pointer();
                e.move_pointer(
                    if x < 640 { x as i32 } else { old_x },
                    if y < 480 { y as i32 } else { old_y },
                );
            }
            (12, 4) => {
                self.push(e.buttons()[0].into());
                e.peek().await?;
            }
            (14, 0..=13) => self.flag_service(e, op)?,
            (15..=18, 0) => {
                let _channels = self.num()?;
            }
            (15..=17, 1 | 5) => {
                let name = self.string()?;
                let ch = self.num()? as usize;
                match n {
                    15 | 16 if n == 15 || op == 5 => {
                        use crate::files::Kind;
                        let (kind, channel) = if n == 15 {
                            (Kind::Music, Channel::Music)
                        } else {
                            (Kind::Effect, Channel::Effect(ch))
                        };
                        let label = e.files.decode(&name).to_ascii_uppercase();
                        if let Some(sound) = e.files.sound(kind, &name) {
                            e.play_with_repeat(channel, sound, label, true);
                        } else {
                            e.note(format!("the sound {label} is missing"));
                        }
                    }
                    16 => e.play_effect(&name, ch),
                    _ => e.play_voice(&name, ch),
                }
            }
            (15..=17, 2 | 3 | 4 | 7 | 8) => {
                let fade = if matches!(op, 3 | 4) {
                    self.num()?.min(600) * 16
                } else {
                    0
                };
                let ch = self.num()? as usize;
                let channel = match n {
                    15 => Channel::Music,
                    16 => Channel::Effect(ch),
                    _ => Channel::Voice(ch),
                };
                match op {
                    2 => e.stop_sound(channel),
                    3 => e.start_fade(channel, -5000, fade, true),
                    4 => e.start_fade(channel, 0, fade, false),
                    8 => {
                        self.push(e.fading(channel).into());
                        e.peek().await?;
                    }
                    _ => {
                        self.push(e.playing(channel).into());
                        e.peek().await?;
                    }
                }
            }
            (19, 0) => {
                let count = self.num()?;
                if count as usize + 1 > e.gfx.surfaces.len() {
                    return e.fault("AI6WIN surface count");
                }
            }
            (19, 1) => {
                let name = self.string()?;
                let slot = self.slot(e)?;
                let Some(pic) = e.read_picture(&name) else {
                    return e.fault(format!("AI6WIN image {}", e.files.decode(&name)));
                };
                e.gfx.draw(slot, &pic, pic.x, pic.y);
            }
            (19, 2) => {
                let [w, h] = self.args()?;
                let slot = self.slot(e)?;
                if (w, h) != (640, 480) {
                    return e.fault("AI6WIN surface size");
                }
                e.gfx.fill(slot, SCREEN, 0);
            }
            (19, 6) => {
                let [x, y, w, h, c, _] = self.args()?;
                let slot = self.slot(e)?;
                let r = rect(
                    x as i16 as i32,
                    y as i16 as i32,
                    w.min(8192) as i32,
                    h.min(8192) as i32,
                );
                e.gfx.fill(slot, r, c);
                e.gfx.fill_alpha(slot, r, (c >> 24) as u8);
            }
            (21, 0) => {
                let [color, step] = self.args()?;
                e.fade_out(color, duration(step), true).await?;
            }
            (21, 1) => {
                let step = self.num()?;
                e.fade_in(duration(step), true).await?;
            }
            (21, 4) => self.push(e.gfx.hidden().into()),
            (22, 0..=2) => self.page(e, op)?,
            (23, 0) => {
                let _history = self.num()?;
                self.text.clear();
            }
            (23, 1 | 2) => self.text.clear(),
            (23, 3) => {
                if !self.text.is_empty() {
                    self.message(e).await?;
                }
            }
            (24, 0) => crate::movie::open(e, &self.string()?)?,
            (24, 2) => crate::movie::stop(e),
            (24, 3) => {
                crate::movie::wait(e, true).await?;
            }
            (25, 0) => {
                let n = self.num()?;
                if n > 1_000_000 {
                    return e.fault("AI6WIN read map size");
                }
                self.read.resize(n as usize, false);
            }
            (25, 1) => self.read.fill(false),
            (25, 2) => {
                self.read.fill(false);
                if let Some(bits) = e.read_save("onemes.dat") {
                    for (i, b) in self.read.iter_mut().enumerate() {
                        *b = bits.get(i / 8).is_some_and(|v| v & (1 << (i % 8)) != 0);
                    }
                } else if let Some(bits) = e.read_save("WWREAD") {
                    for (b, v) in self.read.iter_mut().zip(bits) {
                        *b = v != 0;
                    }
                }
            }
            (25, 3) => {
                let mut bits = vec![0u8; self.read.len().div_ceil(8)];
                for (i, &b) in self.read.iter().enumerate() {
                    bits[i / 8] |= u8::from(b) << (i % 8);
                }
                if !e.store.save("onemes.dat", &bits) {
                    return e.fault("AI6WIN read map write");
                }
            }
            (25, 4) => {
                let i = self.num()? as usize;
                if let Some(b) = self.read.get_mut(i) {
                    *b = true;
                }
            }
            (25, 5) => {
                let i = self.num()? as usize;
                self.push(u32::from(self.read.get(i) == Some(&true)));
            }
            (26, 0..=3) => {
                let section = self.string()?;
                let key = self.string()?;
                let value = self.pop()?;
                if op & 1 == 0 {
                    let section = String::from_utf8_lossy(&section)
                        .trim()
                        .to_ascii_uppercase();
                    let key = String::from_utf8_lossy(&key).trim().to_ascii_uppercase();
                    let data = self
                        .settings
                        .get(&section, &key)
                        .or_else(|| e.options.ini.get(&section, &key));
                    self.stack.push(match data {
                        None => value,
                        Some(raw) if op == 2 || matches!(value, Text(_)) => Text(raw.to_vec()),
                        Some(raw) => Number(
                            String::from_utf8_lossy(raw)
                                .trim()
                                .parse::<i32>()
                                .unwrap_or(0) as u32,
                        ),
                    });
                } else {
                    let raw = match value {
                        Number(n) => (n as i32).to_string().into_bytes(),
                        Text(s) => s,
                    };
                    self.settings.set(&section, &key, &raw);
                    if !e.store.save("WWUSER.INI", &self.settings.write()) {
                        return e.fault("AI6WIN settings write");
                    }
                    e.options.ini.set(&section, &key, &raw);
                }
            }
            (27, 1) => {
                let code = self.num()?;
                let pressed = match code {
                    256 => e.held(Key::Enter),
                    257..=259 => e.any_held(&[Key::Cancel, Key::Ctrl]),
                    _ => false,
                };
                self.push(pressed.into());
                e.peek().await?;
            }
            (27, 2) => e.show_cursor(matches!(self.banks.vars.get(50),Some(Number(f)) if f&8!=0)),
            (28, 0 | 1) => self.flag_service(e, if op == 0 { 2 } else { 1 })?,
            (27, 0) | (29, 0 | 1) => {
                let ms = self.num()? as i32;
                let alt = if n == 29 { self.num()? as i32 } else { 0 };
                let ms = if ms > 0 { ms } else { alt.max(0) };
                if ms > 600000 {
                    return e.fault("AI6WIN timer duration");
                }
                if ms > 0 && !e.held(Key::Ctrl) {
                    let mut start = e.now();
                    e.pace(&mut start, ms as u64).await?;
                }
            }
            (30, 0) => {
                let step = self.num()?;
                e.fade_in(duration(step), true).await?;
            }
            (31, 0 | 1) => {
                let _line = self.num()?;
                if !self.text.is_empty() {
                    self.message(e).await?;
                };
                self.push(0);
            }
            (31, 10) => {
                let stem = self.string()?;
                let frames = self.num()?;
                sequence(e, &stem, frames).await?;
            }
            (31, 11) => {
                let selected = self.choose(e, false).await?;
                self.push(selected);
            }
            (31, 12 | 13) => {
                let _layer = self.num()?;
                self.text.clear();
            }
            (31, 14) => {
                // The call is embedded between text fragments. Keep the
                // preceding speaker bracket and use the default CP932 name.
                let form = self.num()?;
                if form > 1 {
                    return e.fault("AI6WIN name form");
                }
                self.append(b"\x83\x41\x83\x58\x83\x67\x83\x89\x83\x8b")?;
            }
            (31, 15) => match self.num()? {
                0 => {
                    let name = self.string()?;
                    let [_x, layer] = self.args()?;
                    let Some(actor) = self.actors.get_mut(layer as usize) else {
                        return e.fault("invalid AI6WIN actor layer");
                    };
                    *actor = Some(name);
                }
                1 => {
                    let [slot, motion] = self.args()?;
                    let Some(Some(name)) = self.actors.get(slot as usize) else {
                        return e.fault("missing AI6WIN actor");
                    };
                    e.halt_animation(slot as usize);
                    let file = |suffix: &[u8]| [name.as_slice(), suffix].concat();
                    let Some(pic) = e.read_picture(&file(b".akb")) else {
                        return e.fault(format!("missing actor {}", e.files.decode(name)));
                    };
                    e.gfx.copy(2, SCREEN, 0, (0, 0));
                    e.gfx.draw(0, &pic, pic.x, pic.y);
                    if let Some(data) = e.files.data(&file(b".a")) {
                        let at = slot as usize * 65536;
                        if data.len() > 65536 || data.len() < 21 || motion >= u32::from(data[0]) {
                            return e.fault(format!("bad actor program {motion}"));
                        }
                        let Some(sheet) = e.read_picture(&file(b"an.akb")) else {
                            return e.fault("missing actor sheet");
                        };
                        e.gfx.draw(7, &sheet, 0, 0);
                        e.m.put(crate::memory::DATA + at, &data);
                        e.load_animation_at(slot as usize, motion as usize, at);
                        e.start_animation(slot as usize);
                        e.turn(e.p.flags.animation, true);
                    }
                    e.gfx.cover(None);
                }
                4 => {
                    for (i, a) in self.actors.iter_mut().enumerate() {
                        e.halt_animation(i);
                        *a = None;
                    }
                    hide_text(e)
                }
                mode => return e.fault(format!("AI6WIN layers {mode}")),
            },
            (31, 16) => match self.num()? {
                0 => e.gfx.copy(2, SCREEN, 0, (0, 0)),
                3 => {
                    let _step = self.num()?;
                    self.dungeon.draw(e)?;
                }
                1 | 2 | 4 => {
                    let step = self.num()?;
                    cross(e, 2, step).await?;
                }
                5 => {
                    let step = self.num()?;
                    e.fade_out(0, duration(step), true).await?;
                }
                8 => {
                    e.gfx.copy(4, SCREEN, 0, (0, 0));
                    e.gfx.cover(None);
                }
                6 => self.push(e.gfx.hidden().into()),
                7 => hide_text(e),
                mode => return e.fault(format!("AI6WIN presentation {mode}")),
            },
            (31, 17 | 18) => match self.num()? {
                0 => {
                    let slot = self.panel(e, op == 17).await?;
                    self.push(slot);
                }
                1 => {
                    let slot = self.num()?;
                    if slot > 300 {
                        return e.fault("invalid AI6WIN slot");
                    }
                }
                mode => return e.fault(format!("AI6WIN slot panel {mode}")),
            },
            (31, 20 | 30) => {
                let _mode = self.num()?;
                hide_text(e);
            }
            (31, 26) => {
                if self
                    .modal(e, vec![(0, b"Continue".to_vec()), (1, b"Quit".to_vec())])
                    .await?
                    == 2
                {
                    return Err(Stop::Quit);
                }
            }
            (31, 35) => self.music_room(e).await?,
            (31, 36) => hide_text(e),
            (31, 37 | 38) => {
                let _previous = self.args::<2>()?;
                self.gallery(e, op == 37).await?;
            }
            (31, 39) => self.push(gallery::view(e).await?),
            (31, 40) => {
                let mut page = self.num()?;
                loop {
                    let ans = title(e, page).await?;
                    match (page, ans) {
                        (0, 4) => page = 1,
                        (1, 4) => page = 0,
                        _ => {
                            // MAIN branches on variable 21 before checking the result.
                            if page <= 1 {
                                self.banks.vars[21] = Number(page);
                            }
                            self.push(ans);
                            break;
                        }
                    }
                }
            }
            (31, 110) => self.floor(e).await?,
            (32, 1) => e.peek().await?,
            (32, 2) => {
                let step = self.num()?;
                e.fade_out(0, duration(step), true).await?;
            }
            _ => return e.fault(format!("AI6WIN system {n}/{op}")),
        }
        Ok(())
    }
    fn slot(&mut self, e: &Engine) -> R<usize> {
        let i = self.num()? as usize;
        if i >= e.gfx.surfaces.len() {
            return e.fault(format!("AI6WIN surface {i}"));
        }
        Ok(i)
    }
    async fn message(&mut self, e: &mut Engine) -> R {
        let w = e.p.words;
        e.set_sw(w.surface, 6);
        for (i, v) in [24, 356, 616, 478].into_iter().enumerate() {
            e.set_sw(w.text + i, v);
        }
        e.set_sw(w.pen, 24);
        e.set_sw(w.pen + 1, 356);
        e.set_sw(w.char_space, 18);
        e.set_sw(w.line_space, 21);
        e.text.front = 0xffffff;
        e.text.back = 0;
        let r = rect(0, 340, 640, 140);
        e.gfx.fill(6, r, 0);
        e.gfx.fill_alpha(
            6,
            r,
            e.options
                .ini
                .number("MSG", "ALPHA")
                .unwrap_or(128)
                .clamp(0, 255) as u8,
        );
        let text = std::mem::take(&mut self.text);
        for (i, line) in text.split(|&c| c == b'\n').enumerate() {
            if i > 0 {
                e.set_sw(w.pen, 24);
                e.set_sw(
                    w.pen + 1,
                    u32::from(e.sw(w.pen + 1)) + u32::from(e.sw(w.line_space)),
                );
            }
            e.draw_text(line).await?;
        }
        e.gfx.place_overlay(0, 6, r, (0, 340), None);
        if let Some(read) = self.read.get_mut(self.marker as usize) {
            *read = true;
        }
        advance(e).await?;
        hide_text(e);
        Ok(())
    }
}
fn hide_text(e: &mut Engine) {
    e.gfx.overlays[0].shown = false;
    e.gfx.dirty = true;
}
pub(super) async fn advance(e: &mut Engine) -> R {
    loop {
        e.peek().await?;
        if e.any_held(&[Key::Ctrl, Key::Space, Key::Enter]) {
            break;
        }
    }
    e.wait_up(Key::Enter).await?;
    e.wait_up(Key::Space).await
}
fn duration(step: u32) -> u32 {
    if step == 0 {
        0
    } else {
        16 * 255u32.div_ceil(step)
    }
}
async fn cross(e: &mut Engine, from: usize, step: u32) -> R {
    if step != 0 && !e.gfx.hidden() {
        let mut t = e.now();
        let old = e.gfx.surfaces[0].clone();
        for alpha in (step..255).step_by(step as usize) {
            e.gfx.surfaces[0].clone_from(&old);
            e.gfx.blend(from, SCREEN, 0, (0, 0), alpha);
            e.pace(&mut t, 16).await?;
            if e.held(Key::Ctrl) {
                break;
            }
        }
    }
    e.gfx.copy(from, SCREEN, 0, (0, 0));
    Ok(())
}

async fn sequence(e: &mut Engine, stem: &[u8], frames: u32) -> R {
    if frames > 4096 || !stem.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_') {
        return e.fault("AI6WIN sequence name or length");
    }
    let mut t = e.now();
    let mut i = 0;
    while i < frames {
        let name = format!("{}_{i:02}.akb", e.files.decode(stem));
        let Some(pic) = e.read_picture(name.as_bytes()) else {
            return e.fault(format!("AI6WIN sequence {name}"));
        };
        e.gfx.draw(0, &pic, pic.x, pic.y);
        e.pace(&mut t, 33).await?;
        if e.any_held(&[Key::Enter, Key::Ctrl, Key::Space]) && i + 1 < frames {
            i = frames - 1;
        } else {
            i += 1;
        }
    }
    e.wait_up(Key::Enter).await
}

// TITLE_BT has four state columns, five main rows and four extra rows.
// Hit coordinates are inferred from the sprite bounds.
async fn title(e: &mut Engine, page: u32) -> R<u32> {
    let (first, count, y) = match page {
        0 => (0, 5, 258),
        1 => (5, 4, 258),
        2 => (9, 3, 258),
        3 => (9, 5, 258),
        _ => return e.fault(format!("AI6WIN title page {page}")),
    };
    let Some(pic) = e.read_picture(b"title_bt.akb") else {
        return e.fault("AI6WIN title sprites");
    };
    let old = std::mem::replace(e.gfx.surface(9), crate::gfx::Surface::new(1136, 600, 0));
    e.gfx.draw(9, &pic, 0, 0);
    e.gfx.copy(0, SCREEN, 8, (0, 0));
    e.show_cursor(true);
    let x = 338;
    let mut focus = 0;
    let mut prev = (-1, -1);
    let mut last = None;
    let mut held = false;
    let result = loop {
        let pointer = e.pointer();
        if pointer != prev {
            prev = pointer;
            if let Some(i) =
                (0..count).find(|i| rect(x, y + i * 36, 284, 32).has(pointer.0, pointer.1))
            {
                focus = i;
            }
        }
        let up = e.any_held(&[Key::Up, Key::Left]);
        let down = e.any_held(&[Key::Down, Key::Right]);
        if (up || down) && !held {
            focus = (focus + if up { count - 1 } else { 1 }) % count;
            e.move_pointer(x + 142, y + focus * 36 + 14);
        }
        held = up || down;
        if last != Some(focus) {
            e.gfx.copy(8, SCREEN, 0, (0, 0));
            for i in 0..count {
                let row = first + i + if page == 2 && i > 0 { 2 } else { 0 };
                let src = if row < 9 {
                    if row == 0 { 0 } else { 29 + (row - 1) * 36 }
                } else {
                    316 + (row - 9) * 36
                };
                e.gfx.copy_over(
                    9,
                    rect(
                        if i == focus { 284 } else { 0 },
                        src,
                        284,
                        if row == 0 { 28 } else { 32 },
                    ),
                    0,
                    (x, y + i * 36),
                );
            }
            last = Some(focus);
        }
        e.peek().await?;
        if e.held(Key::Cancel) && page == 1 {
            e.wait_up(Key::Cancel).await?;
            break 4;
        }
        if e.held(Key::Enter) {
            if e.buttons()[0] {
                let Some(i) = (0..count)
                    .find(|i| rect(x, y + i * 36, 284, 32).has(e.pointer().0, e.pointer().1))
                else {
                    continue;
                };
                focus = i;
            }
            e.wait_up(Key::Enter).await?;
            break focus as u32 + 1;
        }
    };
    *e.gfx.surface(9) = old;
    e.gfx.copy(8, SCREEN, 0, (0, 0));
    Ok(result)
}

impl Vm {
    async fn modal(&mut self, e: &mut Engine, items: Vec<(u32, Vec<u8>)>) -> R<u32> {
        e.wait_up(Key::Enter).await?;
        e.wait_up(Key::Cancel).await?;
        let saved = std::mem::replace(&mut self.choices, items);
        let result = self.choose(e, true).await;
        self.choices = saved;
        result
    }
    async fn panel(&mut self, e: &mut Engine, save: bool) -> R<u32> {
        let action = if save { "Save" } else { "Load" };
        let mut page = 0;
        let choices = std::mem::take(&mut self.choices);
        e.wait_up(Key::Enter).await?;
        let slot = loop {
            for slot in 1 + page * 10..=10 + page * 10 {
                let status = if Self::occupied(e, slot)? {
                    "Saved"
                } else {
                    "Empty"
                };
                self.choices.push((
                    slot - 1,
                    format!("{action}  {slot:03}    {status}").into_bytes(),
                ));
            }
            self.choices.extend([
                (100, b"Previous page".to_vec()),
                (101, b"Next page".to_vec()),
                (102, b"Cancel".to_vec()),
            ]);
            match self.choose(e, true).await? {
                0 | 103 => break 0,
                101 => page = (page + 9) % 10,
                102 => page = (page + 1) % 10,
                slot if !save && !Self::occupied(e, slot)? => continue,
                slot if save && Self::occupied(e, slot)? => {
                    self.choices = vec![
                        (0, b"Cancel".to_vec()),
                        (1, format!("Overwrite {slot:03}?").into_bytes()),
                    ];
                    if self.choose(e, true).await? == 2 {
                        break slot;
                    }
                }
                slot => break slot,
            }
        };
        self.choices = choices;
        Ok(slot)
    }
    async fn choose(&mut self, e: &mut Engine, cancel: bool) -> R<u32> {
        let rows = std::mem::take(&mut self.choices);
        if rows.is_empty() {
            return e.fault("AI6WIN empty selection");
        }
        let top = 240 - rows.len() as i32 * 15;
        let panel = rect(96, top, 448, rows.len() as i32 * 30);
        let w = e.p.words;
        let mut selected = 0;
        let mut pointer = (-1, -1);
        let mut drawn = None;
        e.show_cursor(true);
        loop {
            let at = e.pointer();
            let over = panel.has(at.0, at.1);
            if at != pointer && over {
                selected = ((at.1 - top) / 30) as usize;
            }
            pointer = at;
            if drawn != Some(selected) {
                e.set_sw(w.surface, 6);
                for (i, (_, label)) in rows.iter().enumerate() {
                    let y = top + i as i32 * 30;
                    let r = rect(96, y, 448, 30);
                    e.gfx
                        .fill(6, r, if i == selected { 0x78532e } else { 0x17141a });
                    e.gfx.fill_alpha(6, r, 220);
                    for (j, v) in [108, y + 4, 538, y + 30].into_iter().enumerate() {
                        e.set_sw(w.text + j, v as u32);
                    }
                    e.set_sw(w.pen, 108);
                    e.set_sw(w.pen + 1, y as u32 + 4);
                    e.text.front = 0xffffff;
                    e.draw_text(label).await?;
                }
                e.gfx.place_overlay(0, 6, panel, (96, top), None);
                drawn = Some(selected);
            }
            if cancel && e.held(Key::Cancel) {
                e.wait_up(Key::Cancel).await?;
                hide_text(e);
                return Ok(0);
            }
            if e.held(Key::Enter) && (!e.buttons()[0] || over) {
                e.wait_up(Key::Enter).await?;
                hide_text(e);
                return Ok(rows[selected].0.saturating_add(1));
            }
            if e.held(Key::Up) {
                selected = (selected + rows.len() - 1) % rows.len();
                e.wait_up(Key::Up).await?;
            }
            if e.held(Key::Down) {
                selected = (selected + 1) % rows.len();
                e.wait_up(Key::Down).await?;
            }
            e.peek().await?;
        }
    }
}
