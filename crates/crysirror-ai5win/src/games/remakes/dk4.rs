//! AI5WIN.exe, 2007 Windows release. Util 31 owns the title window.
//! MAIN.MES selects the page and branches on the one-based answer in R.
pub(super) mod notice;
pub(super) mod party;
pub(super) mod world;
use super::*;
use crysirror_system35::Stop;

#[derive(Clone, Copy)]
struct Button {
    id: usize,
    bounds: Rect,
    enabled: bool,
    sprite: usize,
}
impl Button {
    // Surface 4 is TITLE_P.MMO. Each button has normal, hover, pressed
    // and disabled rows (0x4cacd0 and 0x4cb3c0).
    fn draw(&self, e: &mut Engine, state: i32) {
        let i = self.sprite as i32;
        let x = (i % 3) * 320;
        let y = 928 + (i / 3) * 144 + 36 * if self.enabled { state } else { 3 };
        let dy = 360 + 44 * self.id as i32;
        e.gfx.copy(4, rect(x, y, 320, 36), 0, (240, dy));
        for (dx, sy) in [(140, 1504), (570, 1564)] {
            let marker = rect(dx, dy - 12, 100, 60);
            e.gfx.copy(2, marker, 0, (dx, dy - 12));
            if self.enabled && state != 0 {
                e.gfx
                    .copy_over(4, rect(540 + state * 100, sy, 100, 60), 0, (dx, dy - 12));
            }
        }
    }
}

fn buttons(e: &Engine, page: usize) -> R<Vec<Button>> {
    // Offsets at 0x4cacd0 include the 128-byte script name.
    let (first, flags): (usize, &[usize]) = match page {
        0 => (0, &[0, 2100, 4005, 1463, 0]),
        1 => (5, &[1463, 1100, 2101, 1514, 0]),
        2 => (10, &[0; 4]),
        _ => return Err(Stop::Fault(format!("DK4 title page {page}"))),
    };
    let file = if page == 2 {
        b"TITLE_01.A6"
    } else {
        b"TITLE_00.A6"
    };
    let invalid = || {
        Stop::Fault(format!(
            "invalid DK4 title areas in {}",
            String::from_utf8_lossy(file)
        ))
    };
    let d = e.files.data(file).ok_or_else(invalid)?;
    let mut buttons = Vec::new();
    for row in d.chunks(10) {
        let word = |i| crate::formats::u16_at(row, i).ok_or_else(invalid);
        let id = word(0)?;
        if id == 0xffff && buttons.len() == flags.len() {
            return Ok(buttons);
        }
        let id = id as usize;
        let &flag = flags.get(id).ok_or_else(invalid)?;
        if id != buttons.len() {
            return Err(invalid());
        }
        let bounds = Rect::corners(
            word(2)?.into(),
            word(4)?.into(),
            word(6)?.into(),
            word(8)?.into(),
        );
        buttons.push(Button {
            id,
            bounds,
            enabled: flag == 0 || e.m.flag(flag) == 1,
            sprite: first + id,
        });
    }
    Err(invalid())
}

pub(super) async fn title(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(1) {
        0 => {
            // Final logo placement at 0x4cc235. The intro also animates it.
            e.gfx.copy_over(4, rect(0, 320, 800, 320), 0, (0, 16));
            return Ok(true);
        }
        1 => {}
        _ => return Ok(false),
    }
    let buttons = buttons(e, p.u(2))?;
    e.gfx.copy(0, rect(0, 0, 800, 600), 2, (0, 0));
    for b in &buttons {
        b.draw(e, 0)
    }
    e.show_cursor(true);
    let mut hover = None;
    loop {
        e.peek().await?;
        if e.restart {
            return Ok(true);
        }
        let (x, y) = e.pointer();
        let mut next = buttons.iter().position(|b| b.bounds.has(x, y));
        let dir = if e.any_held(&[Key::Up, Key::Left]) {
            -1
        } else if e.any_held(&[Key::Down, Key::Right]) {
            1
        } else {
            0
        };
        if dir != 0 {
            let count = buttons.len() as i32;
            let i = (next
                .map(|n| n as i32)
                .unwrap_or(if dir > 0 { -1 } else { 0 })
                + dir)
                .rem_euclid(count) as usize;
            next = Some(i);
            let r = buttons[i].bounds;
            e.move_pointer(r.x + r.w / 2, r.y + r.h / 2);
            while e.any_held(&[Key::Up, Key::Down, Key::Left, Key::Right]) {
                e.peek().await?;
            }
        }
        if hover != next {
            for b in &buttons {
                b.draw(e, i32::from(Some(b.id) == next))
            }
            hover = next;
        }
        if e.held(Key::Enter)
            && let Some(i) = hover
            && buttons[i].enabled
        {
            buttons[i].draw(e, 2);
            e.play_effect(b"dk4se011.wav", 4);
            e.wait_up(Key::Enter).await?;
            e.answer_word(i as u32 + 1);
            break;
        }
    }
    Ok(true)
}

#[derive(Default)]
pub(super) struct State {
    world: Option<world::World>,
    recruits: [Option<u8>; 2],
    battle: Option<world::battle::Stage>,
    town: Town,
    camera: world::PreviousCamera,
    road: Option<world::Road>,
    town_objects: Option<world::Snapshot>,
    clear: Option<[u8; 4]>,
    records: Vec<[u8; 270]>,
    voices: [Option<Vec<u8>>; 2],
    background: Option<u32>,
    inset: (i32, i32),
}

// 0x463210 / 0x465220. Selector 2 stages a channel until the next
// message opens. In this build 3 starts it and 4 queries playback.
pub(super) fn voice(e: &mut Engine, p: &Params) -> bool {
    let op = p.n(0);
    let slot = p.or(if matches!(op, 0 | 2) { 2 } else { 1 }, 0) as usize;
    if slot >= 2 {
        return false;
    }
    let channel = Channel::Voice(slot);
    let pending = &mut e.own.remakes.dk4.voices[slot];
    let answer = match op {
        0 => {
            *pending = None;
            e.play_voice(p.s(1), slot);
            0
        }
        1 => {
            *pending = None;
            e.stop_sound(channel);
            0
        }
        2 => {
            *pending = Some(p.s(1).to_vec());
            0
        }
        3 => {
            if let Some(name) = pending.take() {
                e.play_voice(&name, slot);
            }
            0
        }
        4 => u32::from(e.playing(channel)),
        5 => u32::from(pending.is_some()),
        _ => return false,
    };
    e.answer(answer);
    true
}

// 0x498820. Background clients take a snapshot of the named surface.
// 0x4752b0, 0x475580 and 0x4beb60 define the three destination rectangles.
pub(super) async fn scene(e: &mut Engine, p: &Params) -> R<bool> {
    let client = p.or(1, 0);
    let area = match client {
        0 | 1 => whole(e),
        2 => rect(0, 60, 800, 380),
        3 => rect(192, 26, 416, 380),
        _ => return Ok(false),
    };
    let state = &mut e.own.remakes.dk4;
    let source = match p.n(0) {
        0 | 2 => p.u(2),
        3 | 5 if client != 0 => p.u(3),
        1 => {
            if state.background == Some(client) {
                state.background = None;
                e.gfx.fill(0, whole(e), 0);
            }
            return Ok(true);
        }
        9 => {
            state.background = None;
            e.gfx.fill(0, whole(e), 0);
            return Ok(true);
        }
        _ => return Ok(false),
    };
    if source >= e.gfx.surfaces.len() {
        return Err(Stop::Fault(format!("DK4 background surface {source}")));
    }
    let changed = state.background != Some(client);
    state.background = Some(client);
    let src = rect(0, 0, area.w, area.h);
    let at = (area.x, area.y);
    if client == 2 {
        // The rest of the source can still contain the title atlas.
        e.gfx.fill(0, rect(0, 0, 800, 60), 0);
        e.gfx.fill(0, rect(0, 440, 800, 160), 0);
    } else if client == 3 && changed {
        e.gfx.copy_over(1, rect(0, 0, 472, 432), 0, (164, 0));
    }
    // 0x403f60 blends two snapshots. The other animated selectors
    // currently present their final image without the wipe.
    if p.n(0) == 3 && source != 0 && has_effects(e) && !e.gfx.hidden() {
        let step = p.n(2).clamp(1, 255);
        let old = e.gfx.surfaces[0].clone();
        let mut time = e.now();
        for alpha in (step..255).step_by(step as usize) {
            e.gfx.surfaces[0].clone_from(&old);
            e.gfx.blend(source, src, 0, at, alpha);
            e.pace(&mut time, 16).await?;
            if e.held(Key::Ctrl) || e.restart {
                break;
            }
        }
    }
    e.gfx.copy(source, src, 0, at);
    Ok(true)
}

// 0x460530 controls an independent solid-colour layer over the scene.
pub(super) async fn fade(e: &mut Engine, p: &Params) -> R<bool> {
    let duration = if has_effects(e) {
        16 * 255u32.div_ceil(p.or(1, 16).clamp(1, 255))
    } else {
        0
    };
    match p.n(0) {
        0 => e
            .gfx
            .cover((p.len() > 1).then(|| (e.gfx.solid(p.n(1)), 255))),
        1 => e.fade_in(duration, true).await?,
        2 => e.fade_out(0, duration, true).await?,
        3 => e.fade_out(0xffffff, duration, true).await?,
        _ => return Ok(false),
    }
    Ok(true)
}

// 0x410940 registers the LL, L, S, character and map clients in order.
// The first three share a text plane. The window offset is independent
// of the glyph coordinates within surface 6.
#[derive(Clone, Copy)]
struct Window {
    area: Rect,
    offset: i32,
}
impl Window {
    fn get(id: u32) -> Option<Self> {
        let (area, offset) = match id {
            0 => (rect(90, 40, 600, 80), 464),
            1 => (rect(90, 0, 600, 80), 460),
            2 => (rect(90, 56, 600, 80), 424),
            3 => (rect(0, 0, 420, 110), 0),
            4 => (rect(0, 0, 400, 102), 0),
            _ => return None,
        };
        Some(Self { area, offset })
    }

    fn reset(self, e: &mut Engine) {
        let r = self.area;
        let w = e.p.words;
        e.set_sw(w.surface, 6);
        for (i, v) in [r.x, r.y, r.x + r.w, r.y + r.h].into_iter().enumerate() {
            e.set_sw(w.text + i, v as u32);
        }
        e.set_sw(w.pen, r.x as u32);
        e.set_sw(w.pen + 1, r.y as u32);
        e.gfx.fill_alpha(6, rect(0, r.y, 800, r.h), 0);
    }

    fn show(self, e: &mut Engine) {
        e.gfx.place_overlay(
            1,
            6,
            rect(0, self.area.y, 800, self.area.h),
            if self.offset == 0 {
                ((800 - self.area.w) / 2, 459)
            } else {
                (0, self.area.y + self.offset)
            },
            None,
        );
    }
}

fn hide(e: &mut Engine) {
    e.gfx.overlays[1].shown = false;
    e.gfx.dirty = true;
}

pub(super) async fn message(e: &mut Engine, p: &Params) -> R<bool> {
    let phase = p.n(1);
    let id = p.n(2);
    // Before the script selects a window it passes flag 4000 minus one.
    if id == u32::MAX && phase == 0 {
        hide(e);
        return Ok(true);
    }
    let Some(window) = Window::get(id) else {
        return Ok(false);
    };
    match phase {
        0 => window.reset(e),
        2 | 5 => hide(e),
        1 | 3 | 4 => {
            window.show(e);
            if phase == 3 {
                for slot in 0..2 {
                    if let Some(name) = e.own.remakes.dk4.voices[slot].take() {
                        e.play_voice(&name, slot);
                    }
                }
                let log = e.is(LOG);
                e.turn(LOG, false);
                while !e.restart && !e.any_held(&[Key::Ctrl, Key::Enter, Key::Space]) {
                    e.peek().await?;
                }
                e.wait_up(Key::Enter).await?;
                e.wait_up(Key::Space).await?;
                e.turn(LOG, log);
                window.reset(e);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// 0x42e830 recognises the '$' prefix and clears the speaker.
pub(super) fn command(e: &mut Engine, p: &Params) {
    let clear = p.text(1).is_some_and(|s| s.starts_with(b"$"));
    e.answer_word(clear.into());
}

// 0x401c20 builds a floating 416 x 380 picture from surface 4. A move
// and a fade can share a single time step. The position survives hiding.
pub(super) async fn inset(e: &mut Engine, p: &Params) -> R<bool> {
    let op = p.n(1);
    let pos = e.own.remakes.dk4.inset;
    let (from, to, start, end, step) = match op {
        0 => {
            e.gfx.overlays[0].shown = false;
            e.gfx.dirty = true;
            return Ok(true);
        }
        1..=3 => (
            p.at(2),
            p.at(4),
            if op == 1 { 0 } else { 255 },
            if op == 2 { 0 } else { 255 },
            p.n(6),
        ),
        4 => {
            e.own.remakes.dk4.inset = p.at(2);
            if !e.gfx.overlays[0].shown {
                return Ok(true);
            }
            (pos, p.at(2), 255, 255, 255)
        }
        5 if p.n(2) == 1 => (pos, pos, 0, 255, p.n(3)),
        5 if p.n(2) == 0 => (pos, pos, 255, 0, p.n(3)),
        _ => return Ok(false),
    };
    let mut at = e.now();
    let step = step.clamp(1, 255) as i32;
    let mut t = 0;
    loop {
        t = if !has_effects(e) || e.held(Key::Ctrl) || e.restart {
            255
        } else {
            (t + step).min(255)
        };
        let lerp = |a: i32, b: i32| a + (b - a) * t / 255;
        let point = (lerp(from.0, to.0), lerp(from.1, to.1));
        e.gfx.place_overlay(
            0,
            4,
            rect(0, 0, 416, 380),
            point,
            Some(lerp(start, end) as u8),
        );
        if t == 255 {
            break;
        }
        e.pace(&mut at, 16).await?;
    }
    e.own.remakes.dk4.inset = to;
    if end == 0 {
        e.gfx.overlays[0].shown = false;
    }
    Ok(true)
}

// 0x466620. Word 18 distinguishes an interrupted movie from natural EOF.
pub(super) async fn movie(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => {
            crate::movie::open(e, p.s(1))?;
            e.answer_word(0);
            e.io.borrow_mut().movie_repeat = p.or(2, 0) != 0;
        }
        1 => crate::movie::stop(e),
        2 => {
            let skip = e.is(0x4000);
            if crate::movie::wait(e, skip).await? {
                e.answer_word(1);
            }
            crate::movie::stop(e);
        }
        3 => e.io.borrow_mut().movie_repeat = p.n(1) != 0,
        4 | 5 => {
            let mut io = e.io.borrow_mut();
            let range = if p.n(0) == 4 {
                [p.n(1), p.n(2)]
            } else {
                [io.movie_range.map_or(0, |r| r[0]), p.n(1)]
            };
            if range[1] < range[0] {
                return Err(Stop::Fault("invalid movie range".into()));
            }
            io.movie_range = Some(range);
            io.movie_seek = p.n(0) == 4;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

// 0x464210. The fixed-size table is separate from the flag file.
pub(super) fn records(e: &mut Engine, p: &Params) -> R<bool> {
    let id = p.or(1, 0);
    let key = (id as u16).to_le_bytes();
    let name = || format!("SaveData{id:02}.dat");
    let rows = &mut e.own.remakes.dk4.records;
    match p.n(0) {
        0 => rows.clear(),
        1 => rows.retain(|r| r[..2] != key),
        2 => {
            let Some(data) = e.read_save(&name()) else {
                return e.fault("missing DK4 record table");
            };
            let Some(count) = crate::formats::u32_at(&data, 0)
                .filter(|&n| n <= 60 && data.len() >= 4 + n as usize * 270)
            else {
                return e.fault("invalid DK4 record table");
            };
            e.own.remakes.dk4.records = data[4..]
                .chunks_exact(270)
                .take(count as usize)
                .map(|r| r.try_into().unwrap())
                .collect();
        }
        3 => {
            let mut data = vec![0; 16204];
            data[..4].copy_from_slice(&(rows.len() as u32).to_le_bytes());
            for (dst, row) in data[4..].chunks_exact_mut(270).zip(rows) {
                dst.copy_from_slice(row);
            }
            e.write_save(&name(), &data);
        }
        4 => {
            let text = p.s(2);
            if rows.len() >= 60 || text.len() > 255 {
                return e.fault("DK4 record overflow");
            }
            let mut row = [0; 270];
            row[..2].copy_from_slice(&key);
            row[2..2 + text.len()].copy_from_slice(text);
            for (i, w) in row[258..].chunks_exact_mut(2).enumerate() {
                w.copy_from_slice(&(p.or(3 + i, 0) as u16).to_le_bytes());
            }
            rows.push(row);
        }
        5 => {
            let v = rows
                .get(id as usize)
                .map_or(0xffff, |r| u16::from_le_bytes([r[0], r[1]]));
            e.answer_word(v.into());
        }
        6 => {
            if let Some(r) = rows.get(id as usize) {
                let len = r[2..258].iter().position(|&c| c == 0).unwrap_or(255);
                e.m.put(p.u(3), &r[2..=2 + len]);
            }
        }
        7 if p.u(3) < 6 => {
            if let Some(r) = rows.get(id as usize) {
                let i = 258 + 2 * p.u(3);
                let v = u16::from_le_bytes([r[i], r[i + 1]]);
                e.answer_word(v.into());
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) async fn loading(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(1) {
        0 => {
            let Some(pic) = e.read_picture(b"NOWLOADING02.MMO") else {
                return e.fault("missing DK4 loading picture");
            };
            e.gfx.draw(11, &pic, 0, 0);
            e.gfx
                .place_overlay(7, 11, rect(0, 0, 800, 600), (0, 0), Some(255));
        }
        1 => e.gfx.overlays[7].shown = false,
        _ => return Ok(false),
    }
    e.gfx.dirty = true;
    e.peek().await?;
    Ok(true)
}

// TOWN01 contains the town name, compass frame and the small alternate button.
// 0x42cf70 selects independent layers so dialogue can collapse or hide the name.
#[derive(Default)]
struct Town {
    atlas: Option<crate::gfx::Surface>,
    index: Option<i32>,
    compact: bool,
    alternate: bool,
    shown: bool,
}
pub(super) fn town(e: &mut Engine, p: &Params) -> R<bool> {
    let op = p.n(1);
    if op == 0 && e.own.remakes.dk4.town.atlas.is_none() {
        let Some(pic) = e.read_picture(b"town01.mmo") else {
            return e.fault("missing town01.mmo");
        };
        let mut atlas = crate::gfx::Surface::new(pic.w as i32, pic.h as i32, 0);
        std::mem::swap(&mut atlas, e.gfx.surface(15));
        e.gfx.draw(15, &pic, 0, 0);
        std::mem::swap(&mut atlas, e.gfx.surface(15));
        e.own.remakes.dk4.town.atlas = Some(atlas);
    }
    let t = &mut e.own.remakes.dk4.town;
    match op {
        0 if p.u(2) <= 20 => {
            t.index = Some(p.i(2));
            t.alternate = false;
            t.compact = false;
            t.shown = false;
        }
        1 | 4 | 9 => t.shown = false,
        2 | 3 => {
            t.shown = true;
            t.compact = false;
        }
        5 => {
            t.index = None;
            t.shown = false;
        }
        6 | 7 => {
            if t.shown && !t.alternate {
                t.compact = op == 6;
            }
        }
        8 => t.shown = true,
        10 if p.n(2) <= 1 => t.alternate = p.n(2) == 1,
        11 => {
            e.gfx.overlays[6].shown = false;
            e.gfx.dirty = true;
            return Ok(true);
        }
        _ => return Ok(false),
    }
    e.gfx.dirty = true;
    for layer in &mut e.gfx.overlays[2..=6] {
        layer.shown = false;
    }
    let Some(atlas) = t.atlas.as_mut() else {
        return Ok(true);
    };
    std::mem::swap(atlas, e.gfx.surface(15));
    if t.alternate {
        e.gfx
            .place_overlay(6, 15, rect(0, 1520, 44, 20), (752, 576), None);
    } else if let Some(i) = t.index.filter(|_| t.shown) {
        e.gfx.place_overlay(
            2,
            15,
            rect(0, 0, 416, 36),
            (if t.compact { 514 } else { 384 }, 48),
            None,
        );
        e.gfx
            .place_overlay(3, 15, rect(416, 0, 32, 140), (724, 4), None);
        if !t.compact {
            e.gfx
                .place_overlay(4, 15, rect(508, 72 * i, 148, 72), (592, 0), None);
        }
        e.gfx
            .place_overlay(5, 15, rect(0, 1456, 64, 64), (736, 0), None);
    }
    std::mem::swap(atlas, e.gfx.surface(15));
    Ok(true)
}
