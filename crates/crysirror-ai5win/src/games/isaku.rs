//! 遺作.

use super::dungeon::{self, Dungeon};
use super::shared;
use crate::audio::Channel;
use crate::engine::{Engine, Key, Params, R};
use crate::formats::picture::Picture;
use crate::gfx::{Rect, rect};
use crate::save::file;

/// The rows of the screen that hold the text.
const TEXT: Rect = rect(0, 388, 640, 72);
/// Where the window with the items is shown, above the game.
const ITEMS: Rect = rect(160, 224, 320, 32);
const ALL: Rect = rect(0, 0, 640, 480);

/// Overlays.
const LETTERS: usize = 0;
const WINDOW: usize = 1;

#[derive(Clone, Copy, Default)]
struct Request {
    allowed: bool,
    wanted: bool,
}

#[derive(Default)]
pub(crate) struct Isaku {
    pub dungeon: Dungeon,
    /// The text lies above the picture, and its rows when it was last taken.
    over: bool,
    seen: Vec<u32>,
    pointer: u32,
    /// Copies on one surface wait at each fourth.
    copies: u32,
    copied: u64,
    save: Request,
    load: Request,
    /// Whether the text can be hidden.
    hides: bool,
    /// Sounds of the windows.
    clicks: bool,
    items: bool,
    created: bool,
    open: bool,
    chosen: Option<i32>,
    ends: Vec<Option<Picture>>,
}

pub(crate) fn prepare(e: &mut Engine) {
    e.set_sw(e.p.words.flags, 0xf);
    e.set_volume(Channel::Music, -1500);
    e.set_volume(Channel::Effect(0), -1500);
    e.set_volume(Channel::Voice(0), -500);
    // A click with the right button opened a menu of the program.
    e.mouse_off[1] = true;
}
pub(crate) fn restore(e: &mut Engine) {
    e.turn(4, true);
    e.m.set_word(22, 20);
}

pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => e.use_font(),
        1 => e.show_number(p).await?,
        2 => return pointer(e, p),
        3 => return shared::animation(e, p).await,
        4 => match p.n(0) {
            0..=2 => return e.common_save(p),
            3 => e.join_flags(&file(p.n(1))),
            6 => (0..e.p.layout.flag_count).for_each(|i| {
                e.m.set_flag(i, 0);
            }),
            _ => return Ok(false),
        },
        5 => return sound(e, p).await,
        6 => return voice(e, p).await,
        7 => e.data_call(p, 0),
        8 => e.picture_call(p),
        9 => return display(e, p).await,
        10 => return pictures(e, p).await,
        11 if !p.is_empty() && p.n(0) == 0 => e.delay(16).await?,
        11 => e.wait_call(p).await?,
        12 => (e.text.back, e.text.front) = (p.n(0), p.n(1)),
        13 => e.exec_at(p.u(0)).await?,
        14 => e.area_call(p),
        15 => e.choice_number(p.n(0)),
        16 => e.time_call(),
        18 => e.key_call(p),
        20 => return school(e, p).await,
        22 => return items(e, p),
        23 => match p.n(0) {
            0 => e.own.isaku.over = true,
            1 | 3 => hide_letters(e),
            _ => return Ok(false),
        },
        24 => {
            e.turn(e.p.flags.measure, true);
            e.answer(0);
            e.exec_at(p.u(0)).await?;
            e.turn(e.p.flags.measure, false);
        }
        25 | 26 => {
            let own = &mut e.own.isaku;
            let menu = if no == 25 {
                &mut own.save
            } else {
                &mut own.load
            };
            match p.n(0) {
                0 => ask(e, no == 25),
                1 => menu.allowed = p.n(1) != 0,
                2 => menu.wanted = false,
                3 => {
                    let wanted = menu.wanted;
                    e.answer_word(wanted.into());
                }
                _ => return Ok(false),
            }
        }
        27 => match p.n(0) {
            0 => e.own.isaku.hides = true,
            1 => {
                if e.held(Key::Ctrl) {
                    e.wait_call(p).await?;
                }
                e.own.isaku.hides = false;
            }
            _ => return Ok(false),
        },
        _ => return Ok(false),
    }
    Ok(true)
}

fn pointer(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => e.show_cursor(true),
        1 => e.show_cursor(false),
        2 => e.keep_pointer(),
        3 => e.move_pointer(p.i(1), p.i(2)),
        4 => {
            let first = match p.u(1) {
                n @ 0..=6 => 30 + n * 2,
                8 => 44,
                n @ 13..=16 => 20 + n * 2,
                n => {
                    e.note(format!("there is no pointer {n}"));
                    30
                }
            };
            e.use_cursor(first, &[500, 500]);
        }
        5 => e.own.isaku.pointer = 0,
        6 => e.answer_word(0),
        7 => e.answer(e.own.isaku.pointer),
        8 => e.own.isaku.pointer = p.n(1),
        _ => return Ok(false),
    }
    Ok(true)
}

async fn sound(e: &mut Engine, p: &Params) -> R<bool> {
    let (music, effect) = (Channel::Music, Channel::Effect(0));
    if !e.is(e.p.flags.sound) {
        return Ok(true);
    }
    match p.n(0) {
        0 => e.play_music(p.s(1)),
        1 => e.start_fade(music, -5000, 2000, true),
        2 => e.stop_sound(music),
        3 => e.play_effect(p.s(1), 0),
        4 => e.stop_sound(effect),
        5 => e.start_fade(effect, -5000, 2000, true),
        n @ (7 | 8) => {
            let c = if n == 7 { music } else { effect };
            e.start_fade(c, -5000, 500, true);
            while e.playing(c) && !e.held(Key::Shift) {
                e.peek().await?;
            }
        }
        9 => e.wait_sound(effect).await?,
        _ => return Ok(false),
    }
    Ok(true)
}
async fn voice(e: &mut Engine, p: &Params) -> R<bool> {
    if !e.is(e.p.flags.voice) {
        return Ok(true);
    }
    match p.n(0) {
        0 => e.play_voice(p.s(1), 0),
        1 => e.stop_sound(Channel::Voice(0)),
        2 => {
            e.play_voice(p.s(1), 0);
            e.wait_sound(Channel::Voice(0)).await?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

async fn display(e: &mut Engine, p: &Params) -> R<bool> {
    e.anim.halt_all();
    let out = p.len() > 1;
    match p.n(0) {
        0 if out => e.gfx.freeze(),
        0 => e.gfx.unfreeze(),
        1 | 2 => shared::fade(e, p, 1000).await?,
        _ => return Ok(false),
    }
    Ok(true)
}

async fn pictures(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        n @ (0 | 1) => {
            match n {
                0 => e.copy_call(p),
                _ => e.masked_call(p, e.mask()),
            }
            if p.n(2) == p.n(4) {
                let own = &mut e.own.isaku;
                own.copies += 1;
                if own.copies % 4 == 1 {
                    let last = own.copied;
                    e.own.isaku.copied = e.keep_pace(last, 4).await?;
                }
            }
        }
        2 => e.fill_text(p.corners(1)),
        3 => e.swap_call(p),
        4 => e.swap_text(p.corners(1)),
        5 => {
            let r = p.corners(1);
            let (x, y) = p.at(6);
            e.rows(Some((p.u(5), r.x, r.y)), (p.u(8), x, y), r.w, r.h)
                .await?;
        }
        6 => e.compose_call(p, e.mask()),
        7 => {
            let (new, old) = (p.u(5), p.u(8));
            let mut at = e.now();
            for a in (0..256).step_by(8) {
                if e.held(Key::Ctrl) {
                    break;
                }
                e.gfx.copy(old, ALL, 0, (0, 0));
                e.gfx.blend(new, ALL, 0, (0, 0), a);
                e.pace(&mut at, 33).await?;
            }
            e.gfx.copy(new, ALL, 0, (0, 0));
        }
        _ => return Ok(false),
    }
    Ok(true)
}

async fn school(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => dungeon::load(e, p.u(1), [p.u(5), p.u(6), p.u(7)], p.u(8))?,
        1 => dungeon::enter(e, p.n(1), p.n(2), p.n(3))?,
        2 => dungeon::draw(e).await?,
        3 => {
            let seen = dungeon::walk(e, p.n(1)).await?;
            e.answer_word(seen);
        }
        9 => {
            e.use_cursor(p.u(1) + 25, &[500]);
            return Ok(true);
        }
        _ => return Ok(false),
    }
    let d = &e.own.isaku.dungeon;
    for (i, v) in [(23, d.x as u32), (24, d.y as u32), (3, d.way as u32)] {
        e.m.set_word(i, v);
    }
    Ok(true)
}

fn click(e: &mut Engine, name: &[u8]) {
    if e.own.isaku.clicks {
        e.play_effect(name, 0);
    }
}
fn ask(e: &mut Engine, save: bool) {
    let own = &mut e.own.isaku;
    let menu = if save { &mut own.save } else { &mut own.load };
    menu.wanted |= menu.allowed;
    let sound: &[u8] = if menu.allowed {
        b"winopn.wav"
    } else {
        b"error.wav"
    };
    click(e, sound);
}

// The window with the items, which the original opened beside the game.

fn items(e: &mut Engine, p: &Params) -> R<bool> {
    let far = (ITEMS.w, ITEMS.h);
    match p.n(0) {
        0 => {
            show_items(e, false);
            let own = &mut e.own.isaku;
            (own.items, own.created, own.chosen) = (true, true, None);
            e.gfx.overlays[WINDOW].surface.px.fill(0xc800_0000);
        }
        1 => toggle(e),
        2 => e.answer_word((e.own.isaku.items && e.own.isaku.open).into()),
        3 => {
            let (x, y) = if e.own.isaku.items {
                (ITEMS.x, ITEMS.y)
            } else {
                (0, 0)
            };
            for (i, x, y) in [(11, x, y), (12, x + ITEMS.w - 1, y + ITEMS.h - 1)] {
                e.set_sl(i, y as u32 * 0x1_0000 + x as u32);
            }
        }
        4 => {
            let (x, y) = e.pointer();
            let inside = e.own.isaku.items && x >= ITEMS.x && y >= ITEMS.y;
            let (x, y) = if inside {
                (x - ITEMS.x, y - ITEMS.y)
            } else {
                far
            };
            if x < ITEMS.w && y < ITEMS.h {
                e.own.isaku.chosen = Some(x / 32);
            }
            let w = e.p.words.cursor;
            e.set_sw(w, x as u32);
            e.set_sw(w + 1, y as u32);
        }
        5 => e.own.isaku.items |= e.own.isaku.created,
        6 => {
            show_items(e, false);
            e.own.isaku.items = false;
        }
        7 => {
            let on = e.own.isaku.items;
            let [left, right] = e.buttons();
            let down = (on && (left || e.held(Key::Enter)), on && right);
            e.set_sl(13, u32::from(down.1) << 16 | u32::from(down.0));
        }
        8 => draw_items(e),
        9 => e.answer_word(0),
        _ => return Ok(false),
    }
    Ok(true)
}
fn draw_items(e: &mut Engine) {
    if !e.own.isaku.open {
        return;
    }
    let from = e.gfx.surface(7).clone();
    let to = &mut e.gfx.overlays[WINDOW].surface;
    for y in 0..ITEMS.h {
        for x in 0..ITEMS.w {
            to.set(ITEMS.x + x, ITEMS.y + y, from.at(x, y) | 0xff00_0000);
        }
    }
    e.gfx.dirty = true;
}
fn show_items(e: &mut Engine, on: bool) {
    e.own.isaku.open = on;
    e.gfx.overlays[WINDOW].shown = on;
    e.gfx.dirty = true;
    // Clicks belong to the window while it is there.
    e.mouse_off[0] = on;
}
fn toggle(e: &mut Engine) {
    if !e.own.isaku.items {
        return;
    }
    let on = !e.own.isaku.open;
    show_items(e, on);
    click(e, if on { b"winopn.wav" } else { b"wincls.wav" });
    draw_items(e);
}

// The text above a picture.

fn hide_letters(e: &mut Engine) {
    e.own.isaku.over = false;
    let o = &mut e.gfx.overlays[LETTERS];
    o.shown = false;
    for y in TEXT.y..TEXT.y + TEXT.h {
        (0..TEXT.w).for_each(|x| o.surface.set(x, y, 0));
    }
    e.gfx.dirty = true;
}
fn show_letters(e: &mut Engine) {
    if !e.own.isaku.over || e.m.flag(2007) == 0 {
        return;
    }
    let range = (TEXT.y * 640) as usize..((TEXT.y + TEXT.h) * 640) as usize;
    let mask = e.gfx.depth.color(e.mask());
    let rows = e.gfx.surface(5).px[range.clone()].to_vec();
    if rows == e.own.isaku.seen {
        return;
    }
    let o = &mut e.gfx.overlays[LETTERS];
    o.shown = true;
    for (t, &c) in o.surface.px[range].iter_mut().zip(&rows) {
        if c & 0xff_ffff != mask & 0xff_ffff {
            *t = c | 0xff00_0000;
        }
    }
    e.gfx.dirty = true;
    e.own.isaku.seen = rows;
}
/// Show the picture behind the text until a key is pressed.
async fn without_text(e: &mut Engine) -> R {
    if !e.own.isaku.hides {
        return Ok(());
    }
    let over = e.own.isaku.over;
    let at = (0, TEXT.y);
    if over {
        e.gfx.overlays[LETTERS].shown = false;
        e.gfx.dirty = true;
    } else {
        e.gfx.copy(5, rect(0, 316, TEXT.w, TEXT.h), 0, at);
    }
    let key = loop {
        e.peek().await?;
        if let Some(k) = [Key::Tab, Key::Enter, Key::Cancel]
            .into_iter()
            .find(|&k| e.held(k))
        {
            break k;
        }
    };
    e.wait_up(key).await?;
    if over {
        e.gfx.overlays[LETTERS].shown = true;
        e.gfx.dirty = true;
    } else {
        e.gfx.copy(5, TEXT, 0, at);
    }
    Ok(())
}

pub(crate) async fn update(e: &mut Engine) -> R {
    let open = e.own.isaku.open;
    if e.held(Key::Space) || open && e.held(Key::Cancel) {
        let key = if e.held(Key::Space) {
            Key::Space
        } else {
            Key::Cancel
        };
        e.wait_up(key).await?;
        toggle(e);
    }
    for (key, save) in [(Key::S, true), (Key::L, false)] {
        if e.held(key) {
            e.wait_up(key).await?;
            ask(e, save);
        }
    }
    if e.held(Key::Tab) {
        e.wait_up(Key::Tab).await?;
        without_text(e).await?;
    }
    if e.own.isaku.open {
        for (key, by) in [(Key::Left, 9), (Key::Right, 1)] {
            if e.held(key) {
                e.wait_up(key).await?;
                let i = e.own.isaku.chosen.map_or(0, |i| (i + by) % 10);
                e.own.isaku.chosen = Some(i);
                e.move_pointer(ITEMS.x + 16 + i * 32, ITEMS.y + 16);
            }
        }
    }
    show_letters(e);
    Ok(())
}

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    let heap = 3132;
    match no {
        0 => {
            e.gfx.shift = (i32::from(p.n(1) as i16), i32::from(p.n(2) as i16));
            e.gfx.dirty = true;
        }
        2 if p.n(1) >= 100 => e.use_cursor(p.u(1) - 100, &[500]),
        3 => {
            if let Some(d) = e.read_part("FLAG08", heap, 100) {
                e.m.put(heap, &d);
            }
        }
        4 => {
            let d = e.m.get(heap, 100).map(<[u8]>::to_vec).unwrap_or_default();
            e.write_part("FLAG08", heap, &d);
        }
        6 => {
            let mut at = e.now();
            for x in (0..254).step_by(4) {
                e.gfx.copy(1, rect(x, 0, 640, 480), 0, (0, 0));
                e.pace(&mut at, 16).await?;
            }
        }
        7 => {
            let end = e.now() + u64::from(p.n(1)) * 16;
            e.answer(0);
            while e.now() < end && !e.held(Key::Shift) {
                if e.held(Key::Cancel) {
                    e.answer(1);
                    break;
                }
                e.peek().await?;
            }
        }
        8 => {
            let (from, to) = (p.n(12) * 8, (p.n(13) * 8).min(255));
            let mut at = e.now();
            for a in (from..to).step_by(8) {
                e.gfx.fill(0, ALL, 0);
                e.gfx.blend(3, ALL, 0, (0, 0), a);
                e.pace(&mut at, 33).await?;
            }
            if to == 255 {
                e.gfx.copy(3, ALL, 0, (0, 0));
            }
        }
        9 => {
            let ends = (1..=13).map(|i| {
                let name = format!("A30_{i:02}.G16");
                e.read_picture(name.as_bytes())
            });
            e.own.isaku.ends = ends.collect();
        }
        10 => {
            let mut at = e.now();
            for pic in std::mem::take(&mut e.own.isaku.ends) {
                if let Some(pic) = pic {
                    e.gfx.draw(0, &pic, pic.x, pic.y);
                }
                e.pace(&mut at, 50).await?;
            }
        }
        11 => e.own.isaku.clicks = true,
        12 => e.own.isaku.clicks = false,
        13 => credits(e).await?,
        _ => return Ok(false),
    }
    Ok(true)
}

/// The names move up through a window whose edges are half visible.
async fn credits(e: &mut Engine) -> R {
    const AREA: Rect = rect(140, 160, 360, 160);
    let mask = e.gfx.depth.color(e.mask()) & 0xff_ffff;
    let edge = |y: i32| match y {
        0..32 => y * 8,
        128.. => (159 - y) * 8,
        _ => 255,
    };
    let kept = std::mem::take(&mut e.gfx.overlays[LETTERS]);
    e.gfx.overlays[LETTERS].surface = crate::gfx::Surface::new(640, 480, 0);
    e.gfx.overlays[LETTERS].shown = true;
    let mut at = e.now();
    for step in 1..AREA.h + 1600 {
        let (top, from) = ((AREA.h - step).max(0), (step - AREA.h).max(0));
        let lines = e.gfx.surface(1).clone();
        let to = &mut e.gfx.overlays[LETTERS].surface;
        for y in 0..AREA.h {
            for x in 0..AREA.w {
                let c = lines.at(AREA.x + x, from + y - top) & 0xff_ffff;
                let shown = y >= top && c != mask;
                let a = if shown { edge(y) as u32 } else { 0 };
                to.set(AREA.x + x, AREA.y + y, c | a << 24);
            }
        }
        e.gfx.dirty = true;
        let ms = if e.held(Key::Ctrl) { 16 } else { 50 };
        e.pace(&mut at, ms).await?;
    }
    e.gfx.overlays[LETTERS] = kept;
    e.gfx.overlays[LETTERS].shown = false;
    e.gfx.dirty = true;
    Ok(())
}

/// While a text is measured only its letters are counted.
pub(crate) async fn draw(e: &mut Engine, text: &[u8]) -> R {
    if !e.is(e.p.flags.measure) {
        return e.draw_text(text).await;
    }
    e.answer(e.m.long(18) + shared::width(e, text));
    Ok(())
}
