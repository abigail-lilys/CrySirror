//! 脱衣雀 2 and 百鬼, whose engine is between the usual one and the remakes.
//!
//! The first one plays its game of tiles, its shop and its town in the
//! program itself. No source describes them, so these calls only answer zero.

use super::shared;
use crate::audio::Channel;
use crate::engine::{Engine, Key, Param, Params, R};
use crate::files::Kind;
use crate::gfx::Rect;
use crate::memory::{DATA, MENU_NUMBERS, MENU_PLACES, STAGE, STAGE_SIZE};
use crate::profile::Game;
use crate::save::file;

const SILENT: i32 = -5000;
const MUSIC: Channel = Channel::Music;

#[derive(Default)]
pub(crate) struct Datsuijan2 {
    /// Levels of the music and the voices, and whether each is off.
    level: [i32; 2],
    off: [bool; 2],
    clock: u64,
    /// Effects that the script plays by a number.
    effects: [Vec<u8>; 16],
    /// A number that the program keeps for the script.
    tile: u32,
    procedures: Option<Vec<crate::script::Place>>,
}

pub(crate) fn has(game: Game) -> bool {
    matches!(game, Game::Datsuijan2 | Game::Hyakki)
}
fn is_first(e: &Engine) -> bool {
    e.p.family == Game::Datsuijan2
}

pub(crate) fn prepare(e: &mut Engine) {
    let w = e.p.words;
    (e.text.back, e.text.front) = (0, 0x7fff);
    e.set_sw(w.mask, 0x3e0);
    if is_first(e) {
        e.set_sw(w.flags, 0xf);
        e.set_sw(w.text + 2, 639);
        e.set_sw(w.text + 3, 479);
    } else {
        e.set_sw(w.flags, 0x60f);
        e.set_sw(24, 15);
        e.set_sw(w.weight, 1);
    }
}
pub(crate) fn restore(e: &mut Engine) {
    let places: &[usize] = if is_first(e) {
        e.turn(4, true);
        &[
            0,
            0x20_0000,
            0x10_0000,
            0x20_0000,
            0x18_0000,
            MENU_NUMBERS,
            MENU_PLACES,
        ]
    } else {
        const AT: [usize; 7] = [0x60_0000, 0x20_0000, 0x28_0000, 0x4_0000, 0, 0x30_0000, 0];
        &[
            0,
            DATA + AT[0],
            DATA + AT[1],
            DATA + AT[2],
            DATA + AT[3],
            DATA + AT[4],
            DATA + AT[5],
            MENU_PLACES,
            MENU_PLACES,
            MENU_NUMBERS,
            0,
        ]
    };
    for (i, &v) in places.iter().enumerate() {
        e.set_sl(i, v as u32);
    }
    if is_first(e) {
        e.set_sl(11, 0x40_0000);
    }
}

pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    let first = is_first(e);
    match no {
        0 => e.use_font(),
        1 => e.show_number(p).await?,
        2 => match p.n(0) {
            0 => e.show_cursor(true),
            1 => e.show_cursor(false),
            2 => {
                let (x, y) = e.pointer();
                e.m.set_word(17, x as u32);
                e.m.set_word(18, y as u32);
            }
            3 => e.move_pointer(p.i(1), p.i(2)),
            _ => return Ok(false),
        },
        3 => return animation(e, p).await,
        4 => return save(e, p),
        5 if first => return Ok(sound(e, p)),
        6 if first => return Ok(voice(e, p)),
        5..=7 if !first => return Ok(play(e, no, p)),
        7 | 8 if (no == 7) == first => return Ok(data(e, p)),
        8 | 9 if (no == 8) == first => {
            let at = (p.len() > 2).then(|| p.at(1));
            shared::picture_at(e, p.s(0), at);
        }
        10 if first => match p.n(0) {
            0 => {
                let c = if p.len() > 3 { color(p, 1) } else { 0 };
                e.fade_out(c, 250, true).await?;
            }
            1 => {
                // The last picture is kept, and nothing moves meanwhile.
                let on = e.is(4);
                e.turn(4, false);
                e.gfx.copy(0, crate::gfx::rect(0, 0, 640, 480), 15, (0, 0));
                e.fade_in(250, true).await?;
                e.turn(4, on);
            }
            _ => return Ok(false),
        },
        10 => match p.n(0) {
            0 => shared::hide(e, p),
            1 => shared::fade(e, p, 500).await?,
            2 => e.gfx.cover(None),
            _ => return Ok(false),
        },
        11 if first => return Ok(pictures(e, p)),
        11 => return Ok(pictures_hyakki(e, p)),
        12 => e.wait_call(p).await?,
        13 if first && p.len() > 5 => (e.text.front, e.text.back) = (color(p, 0), color(p, 3)),
        13 if first => (e.text.front, e.text.back) = (p.n(0), p.n(1)),
        13 => (e.text.back, e.text.front) = (p.n(0), p.n(1)),
        14 => e.exec_at(p.u(0)).await?,
        15 => return Ok(areas(e, p)),
        16 => e.choice_number(p.n(0)),
        17 => e.time_call(),
        19 => keys(e, p),
        20 => match p.n(0) {
            0 => e.clear_log(),
            1 => e.begin_line(),
            2 => e.end_line(),
            3 => e.answer(e.log_count()),
            4 => e.answer(e.log_place(p.n(1))),
            5 => e.answer_word(e.log_has_voice(p.n(1)).into()),
            _ => return Ok(false),
        },
        22 => e.length_call(p),
        24 if first => return clock(e, p).await,
        27 if first => {
            let i = p.u(1).min(15);
            match p.n(0) {
                0 => e.own.datsuijan2.effects[i] = p.s(2).to_vec(),
                1 if !e.own.datsuijan2.effects[i].is_empty() => {
                    let name = e.own.datsuijan2.effects[i].clone();
                    e.play_effect(&name, 0);
                }
                2 => e.stop_sound(Channel::Effect(0)),
                _ => return Ok(false),
            }
        }
        // Films are left out.
        32 if first => {
            e.answer_word(0);
            e.answer(0);
        }
        9 | 18 | 21 | 23 | 24..=31 => {}
        _ => return Ok(false),
    }
    Ok(true)
}
/// Red, green and blue of five bits each.
fn color(p: &Params, i: usize) -> u32 {
    (p.n(i) & 31) << 10 | (p.n(i + 1) & 31) << 5 | p.n(i + 2) & 31
}

/// Animations are named by a group and a number of up to 32.
async fn animation(e: &mut Engine, p: &Params) -> R<bool> {
    let slot = || p.or(2, 0).saturating_mul(32).saturating_add(p.or(3, 0)) as usize;
    match p.n(0) {
        0 => {
            let name = p.text(2).or_else(|| p.text(1)).unwrap_or(&[]);
            e.anim.halt_all();
            match e.files.data(name) {
                Some(d) if d.len() <= STAGE_SIZE => {
                    e.m.fill(STAGE, STAGE_SIZE, 0);
                    e.m.put(STAGE, &d);
                }
                _ => e.note(format!("the animation {} is missing", e.files.decode(name))),
            }
        }
        1 => e.load_animation_at(slot(), slot(), STAGE - DATA),
        2 => {
            e.load_animation_at(slot(), slot(), STAGE - DATA);
            e.start_animation(slot());
        }
        3 => e.stop_animation(slot()),
        5 => e.halt_animation(slot()),
        6 => e.anim.halt_all(),
        7 => {
            let end = e.now() + 5000;
            while e.anim.running(0..usize::MAX) && e.now() < end {
                if e.any_held(&[Key::Ctrl, Key::Enter]) {
                    e.anim.halt_all();
                    break;
                }
                e.peek().await?;
            }
        }
        8 => e.anim.pause(),
        10 => e.anim.go_on(0..usize::MAX),
        _ => return Ok(false),
    }
    Ok(true)
}

fn save(e: &mut Engine, p: &Params) -> R<bool> {
    let name = file(p.or(1, 0));
    if !is_first(e) {
        match p.n(0) {
            0 | 1 => return e.common_save(p),
            2 => {
                e.load_flags(&name);
                super::restore(e);
            }
            3 => e.join_flags(&name),
            6 => e.m.fill(e.p.layout.flags, e.p.layout.flag_count, 0),
            7 => e.load_flag_range(&name, p.u(2), p.u(3)),
            8 => e.save_flag_range(&name, p.u(2), p.u(3)),
            _ => return Ok(false),
        }
        return Ok(true);
    }
    let l = e.p.layout;
    match p.n(0) {
        0 => {
            e.resume(&name)?;
        }
        // The first file holds what lasts beyond one game, the others a game.
        1 if p.n(1) == 0 => e.join_flags(&name),
        1 => e.save_all(&name),
        2 => {
            for (at, size) in [(l.flags, l.flag_count), (l.system_longs + 48, 400)] {
                if let Some(d) = e.read_part(&name, at, size) {
                    e.m.put(at, &d);
                }
            }
        }
        6 => e.m.fill(l.flags, l.flag_count, 0),
        9 | 10 => {
            let there = e.read_save(&name).is_some().into();
            e.answer_word(there);
            e.answer(there);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// The first text among the values.
fn name(p: &Params) -> Option<&[u8]> {
    (1..p.len()).find_map(|i| p.text(i))
}
fn both(e: &mut Engine, v: bool) {
    e.answer_word(v.into());
    e.answer(v.into());
}
/// Hundredths of a decibel of a level up to 100.
fn level(p: &Params) -> i32 {
    ((p.i(2) - 100) * 50).clamp(SILENT, 0)
}
fn sound(e: &mut Engine, p: &Params) -> bool {
    let c = Channel::Effect(p.or(1, 0) as usize % 3);
    let own = e.own.datsuijan2.level[0];
    match p.n(0) {
        0 => name(p).into_iter().for_each(|n| e.play_music(n)),
        1 => e.stop_sound(MUSIC),
        3 => e.start_fade(MUSIC, SILENT, 500, true),
        4 => e.start_fade(MUSIC, 0, 500, false),
        5 => both(e, e.playing(MUSIC)),
        7 => {
            e.own.datsuijan2.level[0] = level(p);
            if !e.own.datsuijan2.off[0] {
                e.set_volume(MUSIC, level(p));
            }
        }
        9 => name(p)
            .into_iter()
            .for_each(|n| e.play(c, Kind::Effect, n, false)),
        10 => e.stop_sound(c),
        14 => both(e, e.playing(c)),
        18 => {
            e.own.datsuijan2.off[0] = true;
            e.set_volume(MUSIC, SILENT);
            e.answer(own as u32);
        }
        19 => {
            e.own.datsuijan2.off[0] = false;
            e.set_volume(MUSIC, own);
        }
        _ => return false,
    }
    true
}
fn voice(e: &mut Engine, p: &Params) -> bool {
    let i = p.or(1, 0) as usize & 1;
    let c = Channel::Voice(i);
    let own = e.own.datsuijan2.level[1];
    match p.n(0) {
        0 if e.own.datsuijan2.off[1] => {}
        0 => name(p).into_iter().for_each(|n| e.play_voice(n, i)),
        1 => e.stop_sound(c),
        3 => both(e, e.playing(c)),
        5 => {
            e.own.datsuijan2.level[1] = level(p);
            if !e.own.datsuijan2.off[1] {
                e.set_volume(c, level(p));
            }
        }
        9 => {
            e.own.datsuijan2.off[1] = true;
            e.stop_sound(Channel::Voice(0));
            e.answer(own as u32);
        }
        10 => {
            e.own.datsuijan2.off[1] = false;
            e.set_volume(Channel::Voice(0), own);
        }
        _ => return false,
    }
    true
}
/// The three kinds of sound of 百鬼 have a call each.
fn play(e: &mut Engine, no: u32, p: &Params) -> bool {
    let c = [MUSIC, Channel::Effect(0), Channel::Voice(0)][no as usize - 5];
    match p.n(0) {
        0 => {
            if let Some(n) = name(p) {
                match c {
                    Channel::Music => e.play_music(n),
                    Channel::Effect(_) => e.play_effect(n, 0),
                    Channel::Voice(_) => e.play_voice(n, 0),
                }
            }
        }
        1 | 2 => e.stop_sound(c),
        _ => return false,
    }
    true
}

/// Load a file to an address, which may count from the start of the data.
fn load(e: &mut Engine, name: &[u8], at: usize, script: bool) {
    let found = if script {
        e.files.script(name)
    } else {
        e.files.data(name)
    };
    let at = at.checked_sub(DATA).unwrap_or(at);
    if !found.is_some_and(|d| e.m.load(at, &d)) {
        e.note(format!(
            "{} is missing or does not fit",
            e.files.decode(name)
        ));
    }
}
fn data(e: &mut Engine, p: &Params) -> bool {
    if p.text(0).is_some() {
        e.data_call(p, 0);
        return true;
    }
    let script = match p.n(0) {
        0 => false,
        1 if !is_first(e) => true,
        2 if !is_first(e) => !e.files.has_data(p.s(1)),
        _ => return false,
    };
    load(e, p.s(1), p.u(2), script);
    true
}

/// The pictures of 脱衣雀 2: the surface comes before the area.
fn pictures(e: &mut Engine, p: &Params) -> bool {
    let r = p.corners(2);
    let (from, to) = (p.u(1), p.u(6));
    // A fill ends before the place.
    let at = (p.or(7, 0) as i32, p.or(8, 0) as i32);
    let mask = e.mask();
    // How much of the first one stays.
    let part = |a: u32, b: u32| (a.saturating_mul(255) / a.saturating_add(b).max(1)).min(255);
    let second = Rect {
        x: at.0,
        y: at.1,
        ..r
    };
    match p.n(0) {
        1 => e.gfx.copy(from, r, to, at),
        3 => e.gfx.copy_masked(from, r, to, at, p.or(9, mask)),
        18 => e.gfx.fill(from, r, p.n(6)),
        29 => {
            e.gfx.copy(from, r, to, at);
            let a = part(p.n(10), p.n(9));
            if a > 0 {
                e.gfx.blend_fill(to, second, p.n(11), a as u8);
            }
        }
        n @ (31 | 35) => {
            let (ground, to, place) = (to, p.u(9), p.at(10));
            e.gfx.copy(ground, second, to, place);
            if n == 31 {
                e.gfx.blend(from, r, to, place, part(p.n(12), p.n(13)));
            } else {
                e.gfx.copy_masked(from, r, to, place, p.or(14, mask));
            }
        }
        _ => return false,
    }
    true
}
fn pictures_hyakki(e: &mut Engine, p: &Params) -> bool {
    let mask = e.mask();
    match p.n(0) {
        0 => e.copy_call(p),
        1 => e.masked_call(p, mask),
        2 => e.fill_text(p.corners(1)),
        3 => e.swap_call(p),
        4 => e.swap_text(p.corners(1)),
        5 if p.len() > 11 => e.compose_call(p, mask),
        5 | 6 if (10..13).contains(&p.len()) => e.blend_call(p),
        5 => e.copy_call(p),
        6 if p.len() > 12 => {
            let ((from, r), (ground, x, y)) = shared::ways(p);
            let (to, place) = (p.u(11), p.at(9));
            if (ground, (x, y)) != (to, place) {
                e.gfx.copy(ground, Rect { x, y, ..r }, to, place);
            }
            e.gfx.blend(from, r, to, place, p.n(12).min(255));
        }
        6 if p.len() > 6 => {
            let (i, a) = (e.target(), p.n(6));
            let a = if a <= 16 { a * 16 } else { a };
            e.gfx.blend_fill(i, p.corners(1), p.n(5), a.min(255) as u8);
        }
        7 => {
            // The place counts from the start of memory or of the data.
            let mut q = p.clone();
            let at = p.n(9);
            if q.len() > 9 && (at as usize) + 4 < DATA {
                q.list[9] = Param::Number(at + DATA as u32);
            }
            e.blend_table_call(&q);
        }
        _ => return false,
    }
    true
}

fn areas(e: &mut Engine, p: &Params) -> bool {
    let list = e.sl(e.p.longs.areas) as usize;
    match p.n(0) {
        1 => e.area_at(p.n(1), p.n(2), list.saturating_sub(DATA) as u32),
        2 => {
            let v = |i: usize, k: usize| i32::from(e.m.u16(list + i * 10 + k * 2));
            let ids = (0..1000).take_while(|&i| v(i, 0) != 0xffff);
            let found = ids.into_iter().find(|&i| v(i, 0) == p.i(1));
            if let Some(i) = found {
                e.move_pointer((v(i, 1) + v(i, 3)) / 2, (v(i, 2) + v(i, 4)) / 2);
            }
        }
        _ => return false,
    }
    true
}
fn keys(e: &mut Engine, p: &Params) {
    const ORDER: [Key; 8] = [
        Key::Enter,
        Key::Cancel,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Ctrl,
        Key::Shift,
    ];
    let down = |k: Key| u32::from(e.held(k));
    let v = match p.len() {
        0 | 1 => ORDER
            .iter()
            .enumerate()
            .fold(0, |all, (i, &k)| all | down(k) << i),
        _ => {
            let bit = ORDER.get(p.u(0)).map_or(0, |&k| down(k));
            (bit == p.n(1)).into()
        }
    };
    e.answer_word(v);
    e.answer(v);
}
async fn clock(e: &mut Engine, p: &Params) -> R<bool> {
    let time = u64::from(p.or(1, 0));
    match p.n(0) {
        0 => e.own.datsuijan2.clock = e.now(),
        1 => {
            while e.now() < e.own.datsuijan2.clock + time {
                e.peek().await?;
            }
        }
        4 => {
            let end = e.now() + time * 16;
            let keys: &[Key] = if p.or(2, 0) != 0 {
                &[Key::Enter, Key::Cancel, Key::Ctrl]
            } else {
                &[]
            };
            while e.now() < end && !e.any_held(keys) {
                e.peek().await?;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    if !is_first(e) {
        match no {
            6 => load(e, p.s(1), p.u(2), false),
            100 => e.m.set_long(23, e.now() as u32),
            101 => {
                e.peek().await?;
                e.m.set_long(24, e.now() as u32);
            }
            _ => return Ok(false),
        }
        return Ok(true);
    }
    match no {
        0 | 5..=8 | 12 | 13 | 999 | 9999 => {}
        11 => {
            e.wait_up(Key::Enter).await?;
            e.wait_up(Key::Cancel).await?;
        }
        126 => both(e, false),
        997 => e.own.datsuijan2.tile = p.n(1),
        998 => {
            let v = e.own.datsuijan2.tile;
            e.answer_word(v);
            e.answer(v);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Procedures can be put aside while a menu is open.
pub(crate) fn keep_procedures(e: &mut Engine) {
    e.own.datsuijan2.procedures = Some(e.sc.procedures.clone());
}
pub(crate) fn bring_procedures(e: &mut Engine) {
    if let Some(kept) = e.own.datsuijan2.procedures.clone() {
        e.sc.procedures = kept;
    }
}

/// Procedures of a choice may be missing here, and a held arrow key repeats.
pub(crate) async fn choose(e: &mut Engine) -> R {
    // The first numbers of the keys, of the start and of each round.
    let (keys, begin, round) = if is_first(e) {
        (2, 8, 9)
    } else {
        (0x20, 0x26, 0x27)
    };
    const ORDER: [Key; 6] = [
        Key::Enter,
        Key::Cancel,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
    ];
    let f = e.p.flags;
    let count = e.choice_places().filter(|&p| p != 0).count();
    e.set_sw(e.p.words.menu_count, count as u32);
    e.turn(f.menu_return, false);
    let over = |e: &Engine| e.is(f.menu_return) || e.is(f.leave) || e.restart;
    call(e, begin).await?;
    // The arrow that is held, and when it counts again.
    let mut last = ORDER
        .into_iter()
        .skip(2)
        .find(|&k| e.held(k))
        .map(|k| (k, e.now()));
    while !over(e) {
        e.peek().await?;
        call(e, round).await?;
        if over(e) {
            break;
        }
        let Some(i) = ORDER.into_iter().position(|k| e.held(k)) else {
            last = None;
            continue;
        };
        let (key, now) = (ORDER[i], e.now());
        if i > 1 {
            let again = last.filter(|l| l.0 == key);
            if again.is_some_and(|l| now < l.1) {
                continue;
            }
            last = Some((key, now + if again.is_some() { 120 } else { 250 }));
        }
        call(e, keys + i).await?;
        if i < 2 {
            e.wait_up(key).await?;
        }
    }
    e.turn(f.menu_return, false);
    e.menu.ready = false;
    Ok(())
}
async fn call(e: &mut Engine, no: usize) -> R {
    if e.sc.procedures[no].is_some() {
        e.call(no).await?;
    }
    Ok(())
}
