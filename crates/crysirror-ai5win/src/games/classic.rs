//! YU-NO and the two SHANGRLIA titles.
//!
//! YU-NO writes horizontal places in columns of eight pixels.

use crate::audio::Channel;
use crate::engine::{Engine, Key, Param, Params, R};
use crate::files::Kind;
use crate::formats::picture::{Kind as Format, Pixels, decode};
use crate::gfx::rect;
use crate::memory::PALETTE;
use crate::profile::Game;
use crate::save::file;
use crate::script::Place;

/// Loudest step of the music.
const LOUD: u32 = 31;
// AI5WIN.EXE 0x41C390 increments the script timer once per 15 ms.
const TICK_MS: u64 = 15;

pub(crate) struct Classic {
    // AI5WIN.EXE 0x402872, 0x40EB00. System 22 slots and the pointer
    // sprite's pixel coordinates live outside the script's FLAG block.
    slots: [Option<(u32, bool)>; 9],
    sprite: (u32, u32, u32),
    /// Steps of the music and the effects, from 0 to 31.
    volume: [u32; 2],
    script: Vec<u8>,
    /// The picture and the animation that are put aside.
    kept: Option<(String, String)>,
    running: [bool; 10],
    clock: u64,
    // Both switches live in the player, outside the script save area.
    pub(crate) monochrome: bool,
    pub(crate) pause_above: bool,
    /// Since when the pointer rests, how long it must, and where.
    rest: (u64, u64, (i32, i32)),
    lamp: Option<Vec<[u8; LAMP_W * LAMP_H]>>,
    lamp_at: (u64, usize),
    /// Exact place behind the last text, and its column and row.
    pen: (i32, i32, i32),
    board: Board,
}

impl Default for Classic {
    fn default() -> Self {
        Self {
            slots: [None; 9],
            sprite: (16, 16, 0),
            volume: [LOUD; 2],
            script: Vec::new(),
            kept: None,
            running: [false; 10],
            clock: 0,
            monochrome: false,
            pause_above: false,
            rest: (0, 0, (0, 0)),
            lamp: None,
            lamp_at: (0, 0),
            pen: (0, 0, 0),
            board: Board::default(),
        }
    }
}

pub(crate) fn prepare(e: &mut Engine) {
    e.files.effects_in_music = false;
    let flags = if e.p.column > 1 { 0x260d } else { 0x260f };
    e.set_sw(e.p.words.flags, flags);
}

/// Places in columns as places in pixels. `left` lists the values that are a
/// column, `right` those that end an area.
fn columns(p: &Params, left: &[usize], right: usize) -> Params {
    let mut out = p.clone();
    for (i, v) in out.list.iter_mut().enumerate() {
        if let Param::Number(n) = v {
            if left.contains(&i) {
                *n = n.wrapping_mul(8);
            } else if i == right {
                *n = n.wrapping_mul(8).wrapping_add(7);
            }
        }
    }
    out
}

pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    let yuno = e.p.column > 1;
    match no {
        0 => e.use_font(),
        1 => e.show_number(p).await?,
        2 => return pointer(e, p),
        3 => return animation(e, p),
        4 => return save(e, p),
        5 => return sound(e, p).await,
        7 => match p.n(0) {
            0 => e.data_call(p, 1),
            _ => return Ok(false),
        },
        8 if yuno => {
            let i = e.target();
            e.show_picture(p.s(0), i);
        }
        8 => e.picture_call(p),
        9 => return colors(e, p).await,
        10 => return pictures(e, p, yuno).await,
        11 => e.wait_call(p).await?,
        12 => e.color_pair(p.n(0), false),
        13 => e.exec_at(p.u(0)).await?,
        14 => e.area_at(p.n(0), p.n(1), p.n(2)),
        15 => e.choice_number(p.n(0)),
        18 => e.key_call(p),
        21 => e.length_call(p),
        22 if yuno => {
            // 0x4081F0. A visible slot is refreshed by the next publication.
            let Some(slot) = e.own.classic.slots.get_mut(p.u(1)) else {
                return Ok(false);
            };
            match p.n(0) {
                0 => *slot = Some((p.n(2), false)),
                1 | 2 => {
                    if let Some((_, shown)) = slot {
                        *shown = p.n(0) == 1;
                    }
                }
                3 => {
                    if !matches!(slot, Some((_, true))) {
                        return Ok(true);
                    }
                }
                _ => return Ok(false),
            }
            e.gfx.dirty = true;
        }
        23 if yuno => {
            if p.u(0) < e.gfx.surfaces.len() {
                e.gfx.screen = p.u(0);
                e.gfx.dirty = true;
            }
        }
        17 | 20 | 22 if !yuno => {}
        23 => speaker(e, p),
        _ => return Ok(false),
    }
    Ok(true)
}

impl Engine {
    // 0x403120, 0x40EBB0, 0x40EC00. Only the type-zero callback draws.
    pub(crate) fn classic_sprite(&self) -> Option<crate::gfx::Sprite> {
        let state = &self.own.classic;
        if !state.slots.contains(&Some((0, true))) {
            return None;
        }
        let (x, y, style) = state.sprite;
        if x >= 640 || y >= 400 {
            return None;
        }
        let (col, row) = if style == 2 {
            (0, 0)
        } else {
            // 0x40ED70 reads the area list at system long 6. Its high
            // byte selects the column, with FF reserved for the first.
            let area = self.area_id(x, y, self.sl(6));
            (
                ((area >> 8) as u8).wrapping_add(1) as i32,
                i32::try_from(style).ok()?,
            )
        };
        let sheet = self.gfx.surfaces.get(4)?;
        if row >= sheet.h / 32 || col >= sheet.w / 32 {
            return None;
        }
        Some(crate::gfx::Sprite {
            surface: 4,
            source: rect(col * 32, row * 32, 32, 32),
            at: (x as i32, y as i32),
            mask: 8,
        })
    }
}

fn pointer(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => e.use_cursor(0, &[500, 500]),
        1 => e.plain_cursor(),
        2 => e.keep_pointer(),
        3 => e.move_pointer(p.i(1), p.i(2)),
        4 => e.use_cursor(p.u(1) * 2, &[500, 500]),
        5 => e.show_cursor(true),
        6 => e.show_cursor(false),
        _ => return Ok(false),
    }
    Ok(true)
}

fn animation(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => e.load_animation(p.u(1), p.u(2)),
        1 => e.start_animation(p.u(1)),
        2 => e.stop_animation(p.u(1)),
        3 => e.halt_animation(p.u(1)),
        5 => e.anim.stop_all(),
        6 => e.anim.halt_all(),
        20 => e.place_animation(p.u(1), p.i(2) * 8, p.i(3)),
        _ => return Ok(false),
    }
    Ok(true)
}

fn save(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        11 => load_jewel(e, &file(p.n(1)))?,
        12 => save_jewel(e, &file(p.n(1))),
        13 => e.set_save_script(&file(p.n(1)), p.s(2)),
        _ => return e.common_save(p),
    }
    Ok(true)
}
/// Flags that go with a jewel: they stay what they were when it was put down.
fn jewel_flags() -> impl Iterator<Item = usize> {
    (50..90).chain(150..2000)
}
fn load_jewel(e: &mut Engine, name: &str) -> R {
    let l = e.p.layout;
    let kept = e
        .read_save(name)
        .filter(|d| d.len() >= l.flags + l.flag_count);
    let script = kept.as_ref().map(|d| {
        d[..l.name]
            .split(|&b| b == 0)
            .next()
            .unwrap_or(&[])
            .to_vec()
    });
    let (Some(kept), Some(script)) = (kept, script) else {
        e.note(format!("{name} is not there"));
        return Ok(());
    };
    if !e.files.has_script(&script) {
        e.note(format!("{name} has no script to go on with"));
        return Ok(());
    }
    for i in [18, 21, 29].into_iter().chain(jewel_flags()) {
        e.m.set_flag(i, kept[l.flags + i]);
    }
    super::restore(e);
    e.load_script(&script)?;
    e.leave();
    Ok(())
}
fn save_jewel(e: &mut Engine, name: &str) {
    let l = e.p.layout;
    let mut data = e.save_or_empty(name);
    data.resize(data.len().max(l.flags + l.flag_count), 0);
    data[..l.name].fill(0);
    let script = &e.own.classic.script;
    data[..script.len()].copy_from_slice(script);
    for i in jewel_flags() {
        data[l.flags + i] = e.m.flag(i);
    }
    e.write_save(name, &data);
}

/// Hundredths of a decibel of a step.
fn level(step: u32) -> i32 {
    if step >= LOUD {
        0
    } else {
        -5000 + step as i32 * 156
    }
}
async fn sound(e: &mut Engine, p: &Params) -> R<bool> {
    let music = Channel::Music;
    let old = e.own.classic.volume[0];
    // A fade is as long as its way.
    let time = |to: u32| to.abs_diff(old) * 100 + 50;
    match p.n(0) {
        0 => e.play_music(p.s(1)),
        2 => e.stop_sound(music),
        3 => e.play_effect(p.s(1), 0),
        n @ (4 | 7) => {
            let to = p.n(2) & 0xff;
            if to != old {
                e.own.classic.volume[0] = to;
                let stop = p.n(3) != 0 && to < old;
                e.fade_all(music, level(to), time(to), stop, n == 4).await?;
            }
        }
        5 => {
            e.own.classic.volume[0] = p.n(1) & 0xff;
            e.set_volume(music, level(p.n(1) & 0xff));
        }
        n @ (9 | 10) => {
            let to = p.n(if n == 9 { 1 } else { 2 }) & 0xff;
            if to == old {
                e.stop_sound(music);
            } else {
                e.own.classic.volume[0] = to;
                e.fade_all(music, level(to), time(to), true, n == 9).await?;
            }
        }
        12 => e.stop_sound(Channel::Effect(0)),
        18 if e.playing(music) => {
            if old == LOUD {
                e.stop_sound(music);
            } else {
                e.own.classic.volume[0] = LOUD;
                e.fade_all(music, 0, time(LOUD), false, false).await?;
            }
        }
        18 => {}
        _ => return Ok(false),
    }
    Ok(true)
}

impl Classic {
    // The original reads the green byte of each BGR entry, including solid fades.
    pub(crate) fn palette_color(&self, rgb: [u8; 3]) -> [u8; 3] {
        if self.monochrome { [rgb[1]; 3] } else { rgb }
    }
}

/// A colour of four bits per part: green, red, blue.
fn color(c: u32) -> [u8; 3] {
    [c >> 4, c >> 8, c].map(|v| (v & 15) as u8 * 17)
}
async fn colors(e: &mut Engine, p: &Params) -> R<bool> {
    let all = |e: &Engine, i: usize| {
        let solid = (p.len() > i).then(|| color(p.n(i)));
        (0..256)
            .map(|index| {
                let rgb = solid.unwrap_or_else(|| e.m.color(PALETTE, index));
                (index, e.own.classic.palette_color(rgb))
            })
            .collect::<Vec<_>>()
    };
    match p.n(0) {
        0 => {
            for (i, c) in all(e, 1) {
                e.gfx.palette[i] = c;
            }
            e.gfx.dirty = true;
        }
        1 => {
            let to = all(e, 1);
            e.change_colors(&to, 240).await?;
        }
        2 => {
            let to = all(e, 2);
            e.change_colors(&to, (p.n(1) & 15) * 240).await?;
        }
        3 => e.hide(0),
        4 => e.gfx.cover(None),
        _ => return Ok(false),
    }
    Ok(true)
}

async fn pictures(e: &mut Engine, p: &Params, yuno: bool) -> R<bool> {
    let scaled;
    let p = if yuno {
        let left: &[usize] = match p.n(0) {
            2 | 4 | 6 => &[1],
            5 => &[1, 6, 9],
            _ => &[1, 6],
        };
        scaled = columns(p, left, 3);
        &scaled
    } else {
        p
    };
    match p.n(0) {
        0 => e.copy_call(p),
        1 => e.masked_call(p, e.mask()),
        2 => e.fill_text(p.corners(1)),
        3 => e.swap_call(p),
        4 => e.swap_text(p.corners(1)),
        5 => e.compose_call(p, e.mask()),
        6 => e.invert_call(p),
        20 => {
            let r = p.corners(1);
            let (x, y) = p.at(6);
            e.rows(Some((p.u(5), r.x, r.y)), (p.u(8), x, y), r.w, r.h)
                .await?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// The colour of the text, and the portrait, tell who speaks.
fn speaker(e: &mut Engine, p: &Params) {
    let no = p.n(0);
    let c = match no {
        0 => [0x88; 3],
        1 => [0x03, 0xaa, 0xff],
        2 => [0xff, 0, 0xaa],
        3 => [0xdd, 0, 0xff],
        4 => [0x03, 0xff, 0],
        5 => [0, 0xff, 0xff],
        6 => [0xff, 0xdd, 0],
        7 => [0xff; 3],
        0xfff => [0; 3],
        _ => return e.note(format!("there is no speaker {no}")),
    };
    e.gfx.palette[15] = c;
    e.gfx.dirty = true;
    if no < 8 {
        e.start_animation(no as usize);
    }
}
fn text_colors(e: &mut Engine) {
    let t = (e.text.back & 15) << 4 | e.text.front & 15;
    e.answer(t);
}

// YU-NO.

/// The part of the screen that shows the scene.
const SCENE: crate::gfx::Rect = rect(64, 0, 512, 288);

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    let bool_word = |e: &mut Engine, v: bool| e.answer_word(v.into());
    match no {
        1 => text_colors(e),
        3 => {}
        5 => e.blink(SCENE, 0).await?,
        6 => {
            e.gfx.stretch = (p.n(1) as u16 as i16).into();
            e.gfx.dirty = true;
        }
        8 => e.gfx.invert(0, p.corners(1)),
        10 => {
            let r = columns(p, &[1], 3).corners(1);
            let from = (p.n(7) != 0).then_some(2);
            e.wipe(r, p.u(5), from, p.n(6) == 1).await?;
        }
        11 => e.own.classic.script = e.m.script(),
        12 => {
            let r = columns(p, &[1], 3).corners(1);
            e.coarse(r, p.u(5), p.n(6));
        }
        14 if p.n(1) == 0 => e.own.classic.clock = e.now(),
        14 => {
            let t = ((e.now() - e.own.classic.clock) / 1000) as u32;
            for (i, v) in [(7, t / 3600), (12, t % 3600 / 60), (18, t % 60)] {
                e.m.set_word(i, v);
            }
        }
        15 if p.n(1) == 0 => e.own.classic.rest = (e.now(), p.n(2).into(), e.pointer()),
        15 => {
            let (since, time, place) = e.own.classic.rest;
            let over = e.now() - since >= time;
            let still = e.pointer() == place;
            if over && !still {
                e.own.classic.rest = (e.now(), time, e.pointer());
            }
            bool_word(e, over && still);
        }
        16 => {
            let end = e.now() + u64::from(p.n(1)) * TICK_MS;
            while e.now() < end {
                e.peek().await?;
            }
        }
        17 => e.own.classic.kept = Some((e.files.last(Kind::Picture), e.files.last(Kind::Data))),
        18 => match e.own.classic.kept.clone() {
            Some((picture, data)) => {
                e.show_picture(picture.as_bytes(), 1);
                let at = e.sl(e.p.longs.data);
                e.load_data(data.as_bytes(), at);
                for i in (0..10)
                    .filter(|&i| e.own.classic.running[i])
                    .collect::<Vec<_>>()
                {
                    e.load_animation(i, i);
                    e.start_animation(i);
                }
            }
            None => e.note("no animation was put aside"),
        },
        19 => {
            let on = std::array::from_fn(|i| e.anim.slots[i].state != crate::anim::State::Halted);
            e.own.classic.running = on;
            bool_word(e, on.contains(&true));
        }
        20 => {
            e.rows(
                Some((2, SCENE.x, 0)),
                (p.u(1), SCENE.x, 0),
                SCENE.w,
                SCENE.h,
            )
            .await?
        }
        21 => e.rows(None, (p.u(1), SCENE.x, 0), SCENE.w, SCENE.h).await?,
        22 => bool_word(e, e.anim.any()),
        26 => dream(e).await?,
        100 => e.own.classic.monochrome = p.n(1) != 0,
        101 if e.p.column > 1 => {
            // 0x40A79C invalidates both the old and new pointer rectangles.
            // Full-frame presentation erases the old sprite on the same tick.
            let (x, y) = (p.n(1), p.n(2));
            let (old_x, old_y, _) = e.own.classic.sprite;
            e.own.classic.sprite = (x, y, p.n(3));
            if let Some((_, shown)) = &mut e.own.classic.slots[0] {
                *shown = true;
            }
            e.gfx.dirty = true;
            if (x, y) == (old_x, old_y) {
                e.delay(32 * TICK_MS).await?;
            }
        }
        200 => e.copy_call(p),
        201 => {
            // The music room is entered while the music is turned down.
            if e.m.script() == b"MUSICMODE.MES" {
                e.set_volume(Channel::Music, 0);
            }
            e.play(Channel::Music, Kind::Music, p.s(1), false);
        }
        202 => bool_word(e, e.playing(Channel::Music)),
        203 => bool_word(e, e.playing(Channel::Effect(0))),
        210 => e.m.set_long(16, e.now() as u32),
        211 => {
            let [enter, cancel]: [Place; 2] = [e.sc.procedures[110], e.sc.procedures[111]];
            if enter.is_none() || cancel.is_none() {
                e.note("procedures 110 and 111 are not defined");
                return Ok(true);
            }
            loop {
                e.peek().await?;
                if e.held(Key::Enter) {
                    return e.call(110).await.map(|()| true);
                }
                if e.held(Key::Cancel) {
                    return e.call(111).await.map(|()| true);
                }
                if left(e, p.n(1)) == 0 {
                    break;
                }
            }
        }
        212 => {
            while left(e, p.n(1)) > 0 {
                e.peek().await?;
            }
        }
        213 => e.own.classic.pause_above = p.n(1) != 0,
        214 => e.m.set_long(13, e.fading(Channel::Music).into()),
        _ => return Ok(false),
    }
    Ok(true)
}
/// Milliseconds until a time of this session. A save may bring one of
/// another session, which is over.
fn left(e: &Engine, until: u32) -> u32 {
    let rest = until.wrapping_sub(e.now() as u32) as i32;
    if (0..=60_000).contains(&rest) {
        rest as u32
    } else {
        0
    }
}

/// Places of the lines of the dream in the two known programs.
const DREAM: [usize; 15] = [
    0x60fdc, 0x60fc8, 0x60fa8, 0x60f90, 0x60f68, 0x60f48, 0x60f10, 0x60efc, 0x60ec0, 0x60e94,
    0x60e5c, 0x60e30, 0x60e04, 0x60de8, 0x60dcc,
];
async fn dream(e: &mut Engine) -> R {
    let program = e.options.program.clone().and_then(|n| e.files.loose(&n));
    let places: Vec<usize> = match e.game() {
        Game::YunoEnglish => (0..17).map(|i| 0x60a00 + i * 0x40).collect(),
        _ => DREAM.to_vec(),
    };
    let lines: Option<Vec<Vec<u8>>> = program.and_then(|d| {
        let line = |&at: &usize| Some(d.get(at..at + 63)?.split(|&b| b == 0).next()?.to_vec());
        places.iter().map(line).collect()
    });
    let Some(lines) = lines else {
        e.note("the lines of the dream are in the program, which is missing");
        return Ok(());
    };
    let w = e.p.words;
    let kept = std::mem::replace(&mut e.gfx.palette[7], [255; 3]);
    e.hide(0);
    for line in lines {
        e.gfx.fill(0, rect(0, 0, 640, 400), 0);
        for i in 0..2 {
            e.set_sw(w.pen + i, e.sw(w.text + i).into());
        }
        Box::pin(super::draw(e, &line, true)).await?;
        e.fade_in(1000, false).await?;
        e.wait_call(&Params::default()).await?;
        e.fade_out(0, 1000, false).await?;
    }
    e.gfx.fill(0, rect(0, 0, 640, 400), 0);
    e.gfx.palette[7] = kept;
    e.gfx.cover(None);
    Ok(())
}

/// The small lamp of the device in the corner glows in six steps.
const LAMP_W: usize = 21;
const LAMP_H: usize = 17;

/// It is round: the first and last rows are nine pixels wide.
fn in_lamp(x: usize, y: usize) -> bool {
    let from_edge = y.min(LAMP_H - 1 - y);
    let cut = 6usize.saturating_sub(from_edge);
    (cut..LAMP_W - cut).contains(&x)
}
fn lamp(e: &Engine) -> Option<Vec<[u8; LAMP_W * LAMP_H]>> {
    let (_, data) = e.files.picture(b"maporb.gp8")?;
    let pic = decode(Format::Gp8, &data, false).ok()?;
    let Pixels::Indexed(px, _) = &pic.pixels else {
        return None;
    };
    if pic.w < 21 + LAMP_W || pic.h < 69 + LAMP_H {
        return None;
    }
    let first: [u8; LAMP_W * LAMP_H] = std::array::from_fn(|i| {
        let (x, y) = (i % LAMP_W, i / LAMP_W);
        if in_lamp(x, y) {
            px[(69 + y) * pic.w + 21 + x]
        } else {
            1
        }
    });
    let brighter = |f: &[u8; LAMP_W * LAMP_H]| {
        f.map(|c| match c {
            0 => 11,
            11 => 12,
            12 => 7,
            c => c,
        })
    };
    let second = brighter(&first);
    let third = brighter(&second);
    Some(vec![first, second, third, brighter(&third), third, second])
}
pub(crate) fn update(e: &mut Engine) {
    if !e.is(e.p.flags.reflector) || e.gfx.screen == 1 && e.m.flag(21) == 1 {
        return;
    }
    if e.own.classic.lamp.is_none() {
        let frames = lamp(e);
        if frames.is_none() && !e.p.generic {
            e.note("maporb.gp8 is missing");
        }
        e.own.classic.lamp = Some(frames.unwrap_or_default());
    }
    let now = e.now();
    let (since, i) = e.own.classic.lamp_at;
    let Some(frame) = e.own.classic.lamp.as_ref().and_then(|l| l.get(i)).copied() else {
        return;
    };
    if now < since + 250 {
        return;
    }
    e.own.classic.lamp_at = (now, (i + 1) % 6);
    let screen = e.gfx.screen;
    let s = e.gfx.surface(screen);
    for (i, c) in frame.into_iter().enumerate().filter(|(_, c)| *c != 1) {
        s.set(
            581 + (i % LAMP_W) as i32,
            373 + (i / LAMP_W) as i32,
            c.into(),
        );
    }
}

/// Widths of the letters that the English edition counts with.
fn width(c: char) -> i32 {
    match c {
        '\'' | ',' | '.' | ':' | ';' | 'i' | 'l' => 4,
        '!' | 'I' | 'j' | '{' | '|' | '}' => 5,
        ' ' | '(' | ')' | '[' | ']' | '_' | 'f' => 6,
        'r' | 't' => 7,
        '?' | '^' | '`' | 'g' | 'k' | 's' | 'x' | 'z' | '~' => 8,
        'E' | 'F' | 'J' | 'L' | 'T' | 'Y' | 'Z' => 10,
        '&' | 'A' | 'B' | 'D' | 'H' | 'K' | 'N' | 'P' | 'R' | 'S' | 'U' | 'V' | 'X' | 'w' => 11,
        '@' | 'C' | 'G' | 'O' | 'Q' | '\u{3000}' => 12,
        'M' | 'W' | 'm' => 13,
        ' '..='~' | '：' => 9,
        _ => 16,
    }
}
/// The variables only keep a column, so the exact place is kept beside them.
pub(crate) async fn draw_english(e: &mut Engine, text: &[u8]) -> R {
    let letters = e.letters(text);
    let all: String = letters.iter().map(|l| l.0).collect();
    e.shapes(&all, e.text.size).await?;
    let w = e.p.words;
    let (column, y) = (i32::from(e.sw(w.pen)), i32::from(e.sw(w.pen + 1)));
    let last = e.own.classic.pen;
    let mut x = if (last.1, last.2) == (column, y) {
        last.0
    } else {
        column * 8
    };
    let surface = e.target();
    for (c, _) in letters {
        e.draw_letter(c, x, y, surface);
        x += width(c) * e.text.size / 16;
    }
    let column = (x + 7) / 8;
    e.own.classic.pen = (x, column, y);
    e.set_sw(w.pen, column as u32);
    Ok(())
}

// SHANGRLIA.

/// Its text breaks at any letter.
pub(crate) async fn draw_simple(e: &mut Engine, text: &[u8]) -> R {
    let letters = e.letters(text);
    let all: String = letters.iter().map(|l| l.0).collect();
    e.shapes(&all, e.text.size).await?;
    let w = e.p.words;
    let surface = e.target();
    let word = |i: usize| i32::from(e.sw(i));
    let (left, right) = (word(w.text), word(w.text + 2));
    let (space, line) = (word(w.char_space), word(w.line_space));
    let (mut x, mut y) = (word(w.pen), word(w.pen + 1));
    for (c, wide) in letters {
        let step = if wide { space } else { space / 2 };
        if x + step > right + 1 {
            (x, y) = (left, y + line);
        }
        e.draw_letter(c, x, y, surface);
        x += step;
    }
    e.set_sw(w.pen, x as u32);
    e.set_sw(w.pen + 1, y as u32);
    Ok(())
}

const BOARD: (i32, i32) = (19, 11);
const TILE: i32 = 32;
/// Where the board begins on the screen.
const CORNER: (i32, i32) = (16, 40);
/// The colour that units leave out.
const CLEAR: u32 = 15;

/// The board of the battles. Its data stays in memory, where the script
/// changes it.
#[derive(Default)]
pub(crate) struct Board {
    tiles: usize,
    units: usize,
    shown: Vec<(u8, Option<usize>)>,
    kinds: Vec<u8>,
    cursor: (i32, i32),
}

pub(crate) async fn util_shangrlia(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => match p.n(1) {
            0 => {
                (e.own.classic.board.tiles, e.own.classic.board.units) = (p.u(2), p.u(3));
                read_board(e);
            }
            4 | 7 => {
                read_board(e);
                draw_board(e);
            }
            5 => choose_tile(e).await?,
            6 => draw_board(e),
            _ => return Ok(false),
        },
        1 => text_colors(e),
        _ => return Ok(false),
    }
    Ok(true)
}
fn read_board(e: &mut Engine) {
    let b = &e.own.classic.board;
    let (tiles, units) = (b.tiles, b.units);
    let size = (e.m.u16(tiles + 1).into(), e.m.u16(tiles + 3).into());
    if size != BOARD {
        return e.note("a board has an unknown size");
    }
    let count = (BOARD.0 * BOARD.1) as usize;
    let mut shown: Vec<_> = (0..count)
        .map(|i| (e.m.u8(tiles + 5 + i * 4), None))
        .collect();
    let mut kinds = vec![0; 64];
    for (i, kind) in kinds.iter_mut().enumerate() {
        let v = |by: usize| e.m.u8(units + i * 8 + by);
        *kind = v(1);
        let (x, y) = (i32::from(v(3)), i32::from(v(4)));
        if v(0) & 15 != 0 && x < BOARD.0 && y < BOARD.1 {
            shown[(y * BOARD.0 + x) as usize].1 = Some(i);
        }
    }
    (e.own.classic.board.shown, e.own.classic.board.kinds) = (shown, kinds);
}
fn draw_tile(e: &mut Engine, x: i32, y: i32) {
    let b = &e.own.classic.board;
    let Some(&(tile, unit)) = b.shown.get((y * BOARD.0 + x) as usize) else {
        return;
    };
    let cell = |i: i32| rect(i % 20 * TILE, i / 20 * TILE, TILE, TILE);
    let to = (CORNER.0 + x * TILE, CORNER.1 + y * TILE);
    let unit = unit.map(|i| {
        let kind = i32::from(b.kinds[i]);
        match i {
            0..32 => kind + 64,
            // The pictures of the other side have a gap.
            _ => kind + 42 + if kind >= 32 { 8 } else { 0 },
        }
    });
    let ground = i32::from(tile & 15) * 4 + i32::from(tile >> 4);
    e.gfx.copy(1, cell(ground), 0, to);
    if let Some(i) = unit {
        e.gfx.copy_masked(1, cell(i), 0, to, CLEAR);
    }
}
fn draw_board(e: &mut Engine) {
    for y in 0..BOARD.1 {
        (0..BOARD.0).for_each(|x| draw_tile(e, x, y));
    }
}
async fn choose_tile(e: &mut Engine) -> R {
    let key = loop {
        let (x, y) = e.pointer();
        let old = e.own.classic.board.cursor;
        let inside = (CORNER.0..640 - CORNER.0).contains(&x) && (CORNER.1..392).contains(&y);
        let new = if inside {
            ((x - CORNER.0) / TILE, (y - CORNER.1) / TILE)
        } else {
            old
        };
        if new != old {
            draw_tile(e, old.0, old.1);
            let to = (CORNER.0 + new.0 * TILE, CORNER.1 + new.1 * TILE);
            e.gfx.copy_masked(1, rect(0, 160, TILE, TILE), 0, to, CLEAR);
            e.own.classic.board.cursor = new;
        }
        e.peek().await?;
        if let Some(k) = [Key::Cancel, Key::Enter].into_iter().find(|&k| e.held(k)) {
            break k;
        }
    };
    e.wait_up(key).await?;
    let (x, y) = e.own.classic.board.cursor;
    if key == Key::Enter {
        e.answer_word((x << 8 | y) as u32);
        e.m.set_word(19, x as u32);
    } else {
        e.answer_word(0xffff);
    }
    Ok(())
}
