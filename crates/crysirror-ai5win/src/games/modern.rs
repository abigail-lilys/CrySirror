//! The engine from 1999 to 2002, with nearly the same system calls in all of
//! its titles: 愛姉妹, Be-Yond, 脱衣雀, ELLE, 恋姫, あしたの雪之丞 and 鬼作 as an
//! animation. The utility calls differ.

use super::{ime, shared};
use crate::audio::Channel;
use crate::engine::{Engine, Key, Params, R};
use crate::gfx::{OVERLAYS, Overlay, Rect, Surface, mix, pack, rect, unpack};
use crate::memory::{DATA, DATA_SIZE};
use crate::profile::Game;
use crate::save::file;
use crate::text::{CLOSERS, OPENERS};

const VOICE: Channel = Channel::Voice(0);
const MUSIC: Channel = Channel::Music;
const SILENT: i32 = -5000;
/// How long a sound takes to fade.
const FADE: u32 = 3000;
/// A mixing call is one frame of a longer change.
const FRAME: u64 = 16;

#[derive(Default)]
pub(crate) struct Modern {
    next_music: Option<Vec<u8>>,
    next_voice: Option<Vec<u8>>,
    /// The surface behind each picture that lies above the screen.
    above: [usize; OVERLAYS],
    /// Which way the wheel was turned: 1 up, 2 down.
    wheel: u32,
    gradient: Option<Params>,
}

/// The titles of this module.
pub(crate) fn has(game: Game) -> bool {
    use Game::*;
    matches!(
        game,
        AiShimai | Beyond | Elle | Koihime | Yukinojou | Yukinojou2
    )
}
fn is(e: &Engine, games: &[Game]) -> bool {
    games.contains(&e.p.family)
}
fn is_beyond(e: &Engine) -> bool {
    is(e, &[Game::Beyond])
}
fn is_elle(e: &Engine) -> bool {
    is(e, &[Game::Elle, Game::Koihime])
}
fn is_yukinojou(e: &Engine) -> bool {
    is(e, &[Game::Yukinojou, Game::Yukinojou2])
}
/// Whether this is 愛姉妹 itself, whose letters are pictures of its own.
fn is_sisters(e: &Engine) -> bool {
    is(e, &[Game::AiShimai]) && !e.p.generic
}

pub(crate) fn prepare(e: &mut Engine) {
    let w = e.p.words;
    e.set_sw(w.flags, if is_beyond(e) { 0xf } else { 0x60f });
    let high = !e.p.depth.is_true();
    if high {
        e.set_sw(w.mask, 0x3e0);
    }
    (e.text.back, e.text.front) = (0, if high { 0x7fff } else { 0xff_ffff });
    if is_yukinojou(e) {
        e.set_sl(e.p.longs.areas, 0x10_0000);
        e.set_sl(MASKS, 0x50_0000);
        let place = if e.p.family == Game::Yukinojou {
            0x69_7298
        } else {
            0x19_0000
        };
        e.set_sl(e.p.longs.picture, place);
    }
    if is_sisters(e) {
        layer(e, 0).shown = true;
    }
}
pub(crate) fn restore(e: &mut Engine) {
    if is_sisters(e) {
        e.turn(e.p.flags.log_text, false);
        e.turn(0x21, true);
    } else {
        e.turn(e.p.flags.animation, true);
    }
    e.set_sl(e.p.longs.map_data, 0);
    e.own.modern.next_voice = None;
}
pub(crate) fn update(e: &mut Engine) {
    ime::update(e);
    match e.take_wheel() {
        0 => {}
        n => e.own.modern.wheel = if n > 0 { 1 } else { 2 },
    }
}
/// The picture above the screen, as large as the view.
fn layer(e: &mut Engine, i: usize) -> &mut Overlay {
    let (w, h) = e.gfx.view;
    e.gfx.dirty = true;
    let o = &mut e.gfx.overlays[i];
    if o.surface.px.is_empty() {
        o.surface = Surface::new(w, h, 0);
    }
    o
}

pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => e.use_font(),
        1 => e.show_number(p).await?,
        2 => return Ok(pointer(e, p)),
        3 if is_yukinojou(e) => e.note("the animations of this title are not known"),
        3 => return animation(e, p).await,
        4 => return save(e, p),
        5 if is_beyond(e) => return sound_beyond(e, p).await,
        5 => return sound(e, p).await,
        6 if is_beyond(e) => return voice_beyond(e, p).await,
        6 => return Ok(voice(e, p)),
        7 => return Ok(data(e, p)),
        8 => picture(e, p),
        9 => match p.n(0) {
            0 => shared::hide(e, p),
            1 => shared::fade(e, p, 250).await?,
            _ => return Ok(false),
        },
        10 => return pictures(e, p).await,
        11 => e.wait_call(p).await?,
        12 => (e.text.back, e.text.front) = (p.n(0), p.n(1)),
        13 => e.exec_at(p.u(0)).await?,
        14 if p.len() > 2 && !is_sisters(e) => {
            let list = p.n(2);
            e.area_at(
                p.n(0),
                p.n(1),
                list.checked_sub(DATA as u32).unwrap_or(list),
            );
        }
        14 => e.area_call(p),
        15 => e.choice_number(p.n(0)),
        16 => e.time_call(),
        18 => e.key_call(p),
        19 => match p.n(0) {
            0 => e.clear_log(),
            1 => e.begin_line(),
            2 => e.end_line(),
            3 => e.answer(e.log_count()),
            4 => e.answer(e.log_place(p.n(1))),
            5 => e.answer_word(e.log_has_voice(p.n(1)).into()),
            _ => return Ok(false),
        },
        // Two titles run a script from a file by the call that measures texts.
        21 if is_yukinojou(e) && (DATA..DATA + DATA_SIZE).contains(&p.u(0)) => {
            e.turn(2, true);
            e.exec_at(p.u(0)).await?;
        }
        21 => e.length_call(p),
        22 if is_sisters(e) => match p.n(0) {
            1 if e.m.flag(MERGE) == 1 => merge_text(e),
            1 => {}
            2 => clear_text(e),
            _ => return Ok(false),
        },
        22 if is_beyond(e) || is_elle(e) => return Ok(above(e, p)),
        23 if !is_beyond(e) => return Ok(ime::call(e, p)),
        // Films are left out.
        24 if e.p.family == Game::Elle => {
            e.answer_word(1);
            e.answer(1);
        }
        17 | 20 | 22 | 24 if !is_sisters(e) => {}
        _ => return Ok(false),
    }
    Ok(true)
}

fn pointer(e: &mut Engine, p: &Params) -> bool {
    match p.n(0) {
        0 => e.show_cursor(true),
        1 => e.show_cursor(false),
        2 => e.keep_pointer(),
        3 => e.move_pointer(p.i(1), p.i(2)),
        4 => match (p.u(1), is_sisters(e)) {
            (0, _) => e.plain_cursor(),
            (1, true) => e.use_cursor(0, &[200, 200, 200, 500]),
            (2, true) => e.use_cursor(4, &[500, 500]),
            (i, _) => e.use_cursor(i - 1, &[500]),
        },
        5 => e.own.modern.wheel = 0,
        6 => {
            let way = std::mem::take(&mut e.own.modern.wheel);
            e.answer(way);
        }
        9 if is_beyond(e) => e.answer(0),
        _ => return false,
    }
    true
}

async fn animation(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        8 => e.anim.go_on(0..100),
        n @ (9 | 10 | 12) => {
            let slot = shared::stream(e, p, 1);
            let from = if n == 9 { e.m.long(2) as usize } else { p.u(3) };
            match slot {
                _ if n == 12 => {
                    let runs = slot.is_some_and(|i| e.anim.running(i..i + 1));
                    e.answer_word((!runs).into());
                    // Only the two numbers are written.
                    p.lack.set(false);
                }
                Some(i) => e.load_animation_at(i, i, from),
                None => {}
            }
            if n == 9 {
                p.lack.set(false);
            }
        }
        13 => e.answer_word(e.anim.running(0..100).into()),
        _ => return shared::animation(e, p).await,
    }
    Ok(true)
}

/// Flags that last beyond one game: first ones and how many follow.
const SISTERS_KEPT: &[(usize, usize)] = &[(700, 181), (1065, 735), (2005, 1), (2009, 1)];
const BEYOND_KEPT: &[(usize, usize)] = &[(200, 800), (1200, 800), (2030, 12), (2100, 1900)];

fn save(e: &mut Engine, p: &Params) -> R<bool> {
    let name = file(p.or(1, 0));
    let first = if is_beyond(e) { 11 } else { 12 };
    let (at, size) = (e.p.layout.system_longs + first * 4, 200);
    match p.n(0) {
        0 => {
            let done = e.resume(&name)?;
            let kept = match e.p.family {
                _ if !done || e.p.generic => return Ok(true),
                Game::AiShimai => SISTERS_KEPT,
                Game::Beyond => BEYOND_KEPT,
                _ => return Ok(true),
            };
            if e.read_save(&file(0)).is_some() {
                for &(from, count) in kept {
                    e.load_flag_range(&file(0), from, from + count - 1);
                }
            }
            if is_beyond(e) {
                e.m.set_flag(2015, 1);
            }
        }
        1 => e.save_all(&name),
        2 => {
            e.load_flags(&name);
            super::restore(e);
        }
        3 => e.join_flags(&name),
        4 => {
            if let Some(d) = e.read_part(&name, at, size) {
                e.m.put(at, &d);
            }
        }
        5 => e.write_part(&name, at, &e.m.raw[at..at + size]),
        6 => e.m.fill(e.p.layout.flags, e.p.layout.flag_count, 0),
        7 | 9 if is_elle(e) => e.load_flag_range(&name, p.u(2), p.u(3)),
        8 | 10 if is_elle(e) => e.save_flag_range(&name, p.u(2), p.u(3)),
        7 => e.load_heap(&name, p),
        8 => e.save_heap(&name, p),
        _ => return Ok(false),
    }
    Ok(true)
}

/// An effect channel by the number of the script.
fn effect(e: &Engine, i: u32) -> Channel {
    if i > 2 {
        e.note(format!("there is no sound channel {i}"));
    }
    Channel::Effect(i.min(2) as usize)
}
async fn sound(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => e.play_music(p.s(1)),
        1 => e.stop_sound(MUSIC),
        n @ (2 | 3) => e.fade(MUSIC, SILENT, FADE, true, n == 3).await?,
        4 => e.own.modern.next_music = Some(p.s(1).to_vec()),
        5 => {
            if let Some(name) = e.own.modern.next_music.take() {
                e.play_music(&name);
            }
        }
        6 => {
            effect(e, p.n(2));
            e.play_effect(p.s(1), p.u(2).min(2));
        }
        7 => e.stop_sound(effect(e, p.n(1))),
        n @ (8 | 9) => {
            let c = effect(e, p.n(1));
            e.fade(c, SILENT, FADE, true, n == 9).await?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}
fn say(e: &mut Engine, name: &[u8], i: usize) {
    if e.is(e.p.flags.voice) {
        e.play_voice(name, i);
    }
}
fn log_voice(e: &mut Engine) {
    if e.is(e.p.flags.log) {
        e.log_voice();
    }
}
fn voice(e: &mut Engine, p: &Params) -> bool {
    let i = usize::from(p.or(2, 0) != 0);
    match p.n(0) {
        0 => say(e, p.s(1), i),
        1 => e.stop_sound(Channel::Voice(i)),
        5 => e.answer(e.playing(Channel::Voice(i)).into()),
        3 if i == 0 => {
            log_voice(e);
            e.own.modern.next_voice = Some(p.s(1).to_vec());
        }
        4 if i == 0 => {
            say_next(e);
        }
        _ => return false,
    }
    true
}
/// Play the voice that waits. False when there is none.
fn say_next(e: &mut Engine) -> bool {
    log_voice(e);
    let next = e.own.modern.next_voice.take();
    if let Some(name) = &next {
        say(e, name, 0);
    }
    e.answer(next.is_some().into());
    next.is_some()
}

// Be-Yond.

/// Flags that tell its scripts about fades.
const MUSIC_FADES: usize = 4020;
const EFFECT_FADES: usize = 4021;

/// Hundredths of a decibel of a step from 0 to 4.
fn level(step: u32) -> i32 {
    (step.min(4) as i32 - 4) * 1000
}
/// Wait for a sound until a key is pressed.
async fn listen(e: &mut Engine, c: Channel) -> R {
    while e.playing(c) && !e.any_held(&[Key::Enter, Key::Ctrl]) {
        e.peek().await?;
    }
    Ok(())
}
async fn sound_beyond(e: &mut Engine, p: &Params) -> R<bool> {
    let no = p.n(0);
    if no <= 2 {
        e.m.set_flag(MUSIC_FADES, u8::from(no == 2));
    } else if (4..=6).contains(&no) {
        e.m.set_flag(EFFECT_FADES, u8::from(no == 6));
    }
    match no {
        0 => e.play_music(p.s(1)),
        1 => e.stop_sound(MUSIC),
        2 => e.start_fade(MUSIC, SILENT, FADE, true),
        3 => {
            e.start_fade(MUSIC, SILENT, FADE, true);
            let hurried = |e: &Engine| {
                e.m.flag(2019) == 1 || e.m.flag(2020) == 1 || e.any_held(&[Key::Enter, Key::Ctrl])
            };
            while e.playing(MUSIC) && !hurried(e) {
                e.peek().await?;
            }
            e.stop_sound(MUSIC);
        }
        4 => {
            effect(e, p.n(2));
            e.play_effect(p.s(1), p.u(2).min(2));
        }
        5 => e.stop_sound(effect(e, p.n(1))),
        6 => e.start_fade(effect(e, p.n(1)), SILENT, FADE, true),
        7 => listen(e, effect(e, p.n(1))).await?,
        8 => e.set_volume(MUSIC, p.i(1).clamp(SILENT, 0)),
        9 => e.set_volume(MUSIC, level(e.own.volume[0])),
        10 => e.answer_word(e.playing(MUSIC).into()),
        _ => return Ok(false),
    }
    Ok(true)
}
async fn voice_beyond(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        n @ (0 | 2) => {
            say(e, p.s(1), 0);
            if n == 2 && e.is(e.p.flags.voice) {
                listen(e, VOICE).await?;
            }
        }
        1 => e.stop_sound(VOICE),
        3 => {
            let on = e.playing(VOICE).into();
            e.answer_word(on);
            e.answer(on);
        }
        4 => e.set_volume(VOICE, p.i(1).clamp(SILENT, 0)),
        5 => e.set_volume(VOICE, level(e.own.volume[2])),
        6 => {
            log_voice(e);
            e.own.modern.next_voice = Some(p.s(1).to_vec());
        }
        n @ (7 | 8) => {
            let said = say_next(e);
            e.answer_word(said.into());
            if n == 8 && said && e.is(e.p.flags.voice) {
                listen(e, VOICE).await?;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn data(e: &mut Engine, p: &Params) -> bool {
    match (p.text(0), p.n(0)) {
        (Some(_), _) => {
            e.data_call(p, 0);
            p.lack.set(false);
        }
        (_, 0) => e.data_call(p, 1),
        // A list of areas goes where the calls look for it.
        (_, 2) if is_yukinojou(e) => {
            let at = e.sl(e.p.longs.areas);
            e.load_data(p.s(1), at.checked_sub(DATA as u32).unwrap_or(at));
        }
        _ => return false,
    }
    true
}

fn picture(e: &mut Engine, p: &Params) {
    if is_sisters(e) || is_beyond(e) || p.len() < 3 {
        return e.picture_call(p);
    }
    e.anim.halt_all();
    if p.len() > 3 {
        // Small letters beside the text. The file is only put into memory.
        let Some((_, d)) = e.files.picture(p.s(0)) else {
            return e.note(format!("{} is missing", e.files.decode(p.s(0))));
        };
        if !p.u(3).checked_sub(DATA).is_some_and(|at| e.m.load(at, &d)) {
            e.note(format!("{} does not fit", e.files.decode(p.s(0))));
        }
        return;
    }
    shared::picture_at(e, p.s(0), Some(p.at(1)));
}

/// A mixing table in the data: its width and height, then a step per pixel.
fn table(e: &Engine, at: usize) -> Option<(Vec<u8>, i32)> {
    let size = |i: usize| usize::from(e.m.u16(DATA + at + i));
    let (w, h) = (size(0), size(2));
    let fits = w * h > 0 && at + 4 + w * h <= DATA_SIZE;
    if !fits {
        e.note("a mixing table is outside of the data");
    }
    Some((
        e.m.get(DATA + at + 4, w * h).filter(|_| fits)?.to_vec(),
        w as i32,
    ))
}
/// Mix two pictures into a third place by a table.
fn mix_two(
    e: &mut Engine,
    a: (usize, Rect),
    b: (usize, i32, i32),
    to: (usize, i32, i32),
    at: usize,
) {
    if let Some((steps, w)) = table(e, at) {
        e.gfx.blend_two(a, b, to, (&steps, w));
    }
}
fn third(p: &Params) -> (usize, i32, i32) {
    let (x, y) = p.at(9);
    (p.u(11), x, y)
}

async fn mixed(e: &mut Engine, p: &Params) -> R {
    let at = e.now();
    e.blend_call(p);
    if !e.held(Key::Ctrl) {
        e.keep_pace(at, FRAME).await?;
    }
    Ok(())
}

async fn pictures(e: &mut Engine, p: &Params) -> R<bool> {
    let wide = e.p.depth.is_true();
    let mask = if wide { e.wide_mask() } else { e.mask() };
    let no = p.n(0);
    match no {
        0 => e.copy_call(p),
        1 => e.masked_call(p, mask),
        2 => e.fill_text(p.corners(1)),
        3 if !is_sisters(e) => e.swap_call(p),
        4 => e.swap_text(p.corners(1)),
        11 if is_beyond(e) => crossfade(e, p).await?,
        _ if is_sisters(e) => match no {
            6 => mixed(e, p).await?,
            7 => e.blend_table_call(p),
            _ => return Ok(false),
        },
        _ if is_yukinojou(e) => match no {
            5 | 8 if p.len() > 11 => e.compose_call(p, mask),
            5 => e.copy_call(p),
            6 => mixed(e, p).await?,
            7 if p.len() > 9 => mix_strips(e, p),
            9 if p.len() > 9 => e.blend_call(p),
            7..=9 => {}
            _ => return Ok(false),
        },
        5 if is_elle(e) && p.len() > 9 => e.blend_call(p),
        5 => {
            let (from, to) = shared::ways(p);
            e.dissolve(from, to, None, 30, false).await?;
        }
        6 if is_beyond(e) || p.len() > 11 => e.compose_call(p, mask),
        6 if !is_elle(e) => mixed(e, p).await?,
        6 if p.len() > 9 => e.blend_call(p),
        6 if p.len() > 6 => {
            let i = e.target();
            let rate = p.n(6);
            e.gfx.blend_fill(
                i,
                p.corners(1),
                p.n(5),
                if rate > 15 { 255 } else { rate as u8 * 16 },
            );
        }
        7 if !is_beyond(e) && !is_elle(e) => e.blend_table_call(p),
        7 | 10 if p.len() > 12 => {
            let ((a, r), b) = shared::ways(p);
            mix_two(e, (a, r), b, third(p), p.u(12));
        }
        7 | 10 if is_elle(e) && p.len() > 9 => {
            let (a, b) = shared::ways(p);
            mix_two(e, a, b, b, p.u(9));
        }
        8 if is_elle(e) => e.masked_call(p, mask),
        9 if is_elle(e) && p.len() > 11 => e.compose_call(p, mask),
        9 if is_elle(e) => e.masked_call(p, mask),
        _ => return Ok(false),
    }
    Ok(true)
}
async fn crossfade(e: &mut Engine, p: &Params) -> R {
    let ((from, r), (new, x, y)) = shared::ways(p);
    let new_r = rect(x, y, r.w, r.h);
    let (to, x, y) = third(p);
    let mut at = e.now();
    for a in (0..255).step_by(8) {
        e.gfx.copy(from, r, to, (x, y));
        e.gfx.blend(new, new_r, to, (x, y), a);
        e.pace(&mut at, 33).await?;
    }
    e.gfx.copy(new, new_r, to, (x, y));
    Ok(())
}
/// Mix by a table that may be wider than the area.
fn mix_strips(e: &mut Engine, p: &Params) {
    let ((from, r), (to, x, y)) = shared::ways(p);
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let (left, more) = (p.or(10, 0) as usize, p.or(11, 0) as usize);
    let (w, h) = (r.w as usize, r.h as usize);
    let at = p.u(9) + 4 + left;
    // The place counts from the start of memory or of the data.
    let all = h.saturating_mul(w + more);
    let steps =
        e.m.get(at, all)
            .or_else(|| e.m.get(DATA + at, all))
            .map(<[u8]>::to_vec);
    let Some(steps) = steps else {
        return e.note("a mixing table is outside of memory");
    };
    if more == 0 {
        return e.gfx.blend_table(from, r, to, (x, y), &steps, 15);
    }
    for (row, line) in steps.chunks_exact(w + more).enumerate() {
        for (i, &a) in line[..w].iter().enumerate().filter(|s| *s.1 != 0) {
            let (dx, dy) = (i as i32, row as i32);
            let one = rect(r.x + dx, r.y + dy, 1, 1);
            e.gfx.blend(from, one, to, (x + dx, y + dy), a.into());
        }
    }
}

/// Surfaces that lie above the screen, without their mask colour.
fn above(e: &mut Engine, p: &Params) -> bool {
    let i = p.u(1);
    if i >= OVERLAYS {
        e.note(format!("there is no picture {i} above the screen"));
        return true;
    }
    match p.n(0) {
        0 => e.own.modern.above[i] = p.u(2),
        1 | 3 => {
            let from = e.own.modern.above[i];
            let r = rect(p.i(2), p.i(3), p.i(4), p.i(5));
            if from == 0 {
                return true;
            }
            let mask = e.p.depth.color(e.mask());
            let source = e.gfx.surface(from).clone();
            let o = layer(e, i);
            o.shown = true;
            let Some(r) = r.clip(o.surface.w.min(source.w), o.surface.h.min(source.h)) else {
                return true;
            };
            for y in r.y..r.y + r.h {
                for x in r.x..r.x + r.w {
                    let c = source.at(x, y);
                    if c != mask {
                        o.surface.set(x, y, c | 0xff00_0000);
                    }
                }
            }
        }
        2 => {
            let part = is_beyond(e) && p.len() > 5;
            let r = if part {
                rect(p.i(2), p.i(3), p.i(4), p.i(5))
            } else {
                rect(0, 0, 9999, 9999)
            };
            let o = layer(e, i);
            clear(&mut o.surface, r);
            o.shown = false;
        }
        _ => return false,
    }
    true
}
fn clear(s: &mut Surface, r: Rect) {
    if let Some(r) = r.clip(s.w, s.h) {
        for y in r.y..r.y + r.h {
            (r.x..r.x + r.w).for_each(|x| s.set(x, y, 0));
        }
    }
}

// The letters of 愛姉妹.
//
// They come in grey, with a table of how much covers what is below. Text goes
// to a surface of its own, the table 256 rows under the grey, and one call
// puts both together above the screen.

/// Flags that choose how text is drawn.
const MERGE: usize = 2001;
const FONT: usize = 2002;
const DIRECT: usize = 2017;
const RED: usize = 2018;
const TEXT: usize = 7;
const COVER: i32 = 256;
/// The part of the text surface that is shown, and where.
const LINES: Rect = rect(0, 0, 640, 128);
const LINES_TOP: i32 = 336;

struct Font {
    size: i32,
    /// Places in the data: the codes, how much each pixel covers, its shade.
    codes: usize,
    cover: usize,
    shade: usize,
    /// Colours of the shades, blue first.
    colors: Option<usize>,
}
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// Onto the text surface, to be put together later.
    Apart,
    Shades,
    Red,
}

impl Font {
    fn of(e: &Engine, no: u8) -> Option<Self> {
        let place = |i: usize| Some(e.m.long(i) as usize).filter(|&at| at > 0 && at < DATA_SIZE);
        Some(match no {
            0 => Self {
                size: 28,
                codes: place(0)?,
                cover: place(1)?,
                shade: place(2)?,
                colors: None,
            },
            _ => {
                let first = usize::from(no) * 3 + 1;
                Self {
                    size: if no == 2 { 49 } else { 47 },
                    codes: place(3)?,
                    colors: Some(place(first)?),
                    cover: place(first + 1)?,
                    shade: place(first + 2)?,
                }
            }
        })
    }
    /// Number of a letter in the font.
    fn find(&self, e: &Engine, code: u16) -> Option<usize> {
        let count = usize::from(e.m.u16(DATA + self.codes));
        let at = |i: usize| DATA + self.codes + 2 + i * 2;
        (0..count).find(|&i| e.m.u16(at(i)) == code)
    }
}

pub(crate) async fn draw(e: &mut Engine, text: &[u8]) -> R {
    let no = e.m.flag(FONT);
    if !is_sisters(e) || no > 3 {
        return e.draw_text(text).await;
    }
    let (direct, red) = (e.m.flag(DIRECT) != 0, e.m.flag(RED) != 0);
    let own = e.options.encoding == crysirror_system35::io::Encoding::Sjis;
    if let Some(font) = Font::of(e, no).filter(|_| own) {
        let way = match no {
            0 if red => Way::Red,
            0 if !direct => Way::Apart,
            _ => Way::Shades,
        };
        let to = if no > 0 || direct { e.target() } else { TEXT };
        draw_own(e, text, &font, to, way);
        return Ok(());
    }
    // A translation has letters that the fonts of the game lack.
    let space = i32::from(e.sw(e.p.words.char_space));
    let kept = (e.text.size, e.text.front);
    if space >= 20 {
        e.text.size = e
            .text
            .size
            .max((space - 2).min(if no == 0 { 26 } else { 40 }));
    }
    if red && no == 0 {
        e.text.front = 0xff;
    }
    if no == 0 && !direct {
        let size = e.text.size;
        for (c, x, y) in e.place_text(text).await? {
            let line = e.shape(c.encode_utf8(&mut [0; 4]), size);
            let front = if red {
                pack([255, 0, 0])
            } else {
                pack([255; 3])
            };
            e.stamp(&line, x, y, TEXT, front, front);
            let cover = pack([16; 3]);
            e.stamp(&line, x, y + COVER, TEXT, cover, cover);
        }
    } else {
        e.draw_text(text).await?;
    }
    (e.text.size, e.text.front) = kept;
    Ok(())
}
fn draw_own(e: &mut Engine, text: &[u8], f: &Font, to: usize, way: Way) {
    let w = e.p.words;
    let word = |i: usize| i32::from(e.sw(i));
    let (left, right) = (word(w.text), word(w.text + 2));
    let (space, line) = (word(w.char_space), word(w.line_space));
    let (mut x, mut y) = (word(w.pen), word(w.pen + 1));
    let mut hung = false;
    for pair in text.chunks_exact(2) {
        let Some(i) = f.find(e, u16::from_le_bytes([pair[0], pair[1]])) else {
            e.note(format!("the font has no letter {}", e.files.decode(pair)));
            continue;
        };
        let c = e.files.decode(pair).chars().next().unwrap_or(' ');
        if x + space > right && OPENERS.contains(c) {
            (x, y) = (left, y + line);
        }
        // A closing mark hangs behind the line before.
        hung = x == left && !hung && CLOSERS.contains(c);
        if hung {
            (x, y) = (right, (y - line).max(0));
        }
        draw_shape(e, f, i, (to, x, y), way);
        x += space;
        if x + space > right {
            (x, y) = (left, y + line);
        }
    }
    e.set_sw(w.pen, x as u32);
    e.set_sw(w.pen + 1, y as u32);
}
fn draw_shape(e: &mut Engine, f: &Font, i: usize, (to, x, y): (usize, i32, i32), way: Way) {
    let bytes = (f.size * f.size) as usize;
    let part = |at: usize| Some(e.m.get(DATA + at + i * bytes, bytes)?.to_vec());
    let (Some(cover), Some(shade)) = (part(f.cover), part(f.shade)) else {
        return;
    };
    let colors = f
        .colors
        .and_then(|at| Some(e.m.get(DATA + at, 768)?.to_vec()));
    let s = e.gfx.surface(to);
    for (n, (&cover, &shade)) in cover.iter().zip(&shade).enumerate() {
        let (x, y) = (x + n as i32 % f.size, y + n as i32 / f.size);
        if way == Way::Apart {
            if shade != 0 {
                s.set(x, y, pack([shade; 3]));
            }
            if cover != 0 {
                s.set(x, y + COVER, pack([cover; 3]));
            }
            continue;
        }
        if cover == 0 {
            continue;
        }
        let color = match &colors {
            Some(c) => [2, 1, 0].map(|k| c[usize::from(shade) * 3 + k]),
            None => [shade; 3],
        };
        let old = s.at(x, y);
        let a = u32::from(cover.min(15)) * 16 - 8;
        let c = if cover > 15 && colors.is_none() {
            pack(color)
        } else {
            mix(pack(color), old, a)
        };
        s.set(
            x,
            y,
            if way == Way::Red {
                pack([unpack(c)[0], 0, 0])
            } else {
                c
            },
        );
    }
}
fn merge_text(e: &mut Engine) {
    clear_text(e);
    let from = e.gfx.surface(TEXT).clone();
    let o = layer(e, 0);
    for y in 0..LINES.h {
        for x in 0..LINES.w {
            let a = match from.at(x, y + COVER) & 0xff {
                0 => continue,
                a @ 1..=15 => a * 16 - 8,
                _ => 255,
            };
            o.surface
                .set(x, y + LINES_TOP, a << 24 | from.at(x, y) & 0xff_ffff);
        }
    }
}
fn clear_text(e: &mut Engine) {
    clear(
        &mut layer(e, 0).surface,
        rect(0, LINES_TOP, LINES.w, LINES.h),
    );
}

// Utility calls.

/// System long with the place of the mixing tables of あしたの雪之丞.
const MASKS: usize = 5;

/// Show the picture in another place for one frame.
async fn shake(e: &mut Engine, p: &Params) -> R {
    e.gfx.shift = (p.or(1, 0) as i32, p.or(2, 0) as i32);
    e.gfx.dirty = true;
    e.delay(FRAME).await?;
    e.gfx.shift = (0, 0);
    e.gfx.dirty = true;
    Ok(())
}
/// Wait, but not longer than until a key is pressed.
async fn pause(e: &mut Engine, ms: u32, keys: &[Key]) -> R {
    let end = e.now() + u64::from(ms);
    while e.now() < end && !e.any_held(keys) {
        e.peek().await?;
    }
    Ok(())
}
/// Copy a text to another place in memory.
fn copy_text(e: &mut Engine, p: &Params) {
    let text = [e.m.text(p.u(2)), &[0]].concat();
    e.m.put(p.u(1), &text);
}

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match e.p.family {
        Game::AiShimai => util_sisters(e, no, p).await,
        Game::Beyond => util_beyond(e, no, p).await,
        Game::Elle | Game::Koihime => {
            match no {
                0 => shake(e, p).await?,
                1 | 6 => {}
                2 => copy_text(e, p),
                14 | 15 => e.m.set_word(0, 0),
                18 if p.or(1, 0) <= 10_000 => {
                    pause(e, p.or(1, 0), &[Key::Enter, Key::Ctrl]).await?
                }
                18 => {}
                22 => e.answer(e.now() as u32),
                _ => return Ok(false),
            }
            Ok(true)
        }
        _ => util_yukinojou(e, no, p).await,
    }
}

async fn util_beyond(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => shake(e, p).await?,
        1 => e.gfx.dirty = true,
        6 => {
            // Names that its scripts look up behind the variables.
            let (flag, places): (usize, &[usize]) = match p.n(1) {
                1 => (4000, &[100]),
                2 => (4005, &[116, 132]),
                4 => (4003, &[180]),
                5 => (4004, &[196]),
                _ => return Ok(false),
            };
            e.m.set_flag(flag, 1);
            for (i, at) in places.iter().enumerate() {
                let text = p.s(2 + i);
                let text = [&text[..text.len().min(15)], &[0]].concat();
                e.m.put(e.p.layout.heap + at, &text);
            }
        }
        11 => {
            let (kind, step) = (p.u(1), p.n(2).min(4));
            let (i, c) = [(0, MUSIC), (2, VOICE), (1, Channel::Effect(0))][kind.min(2)];
            e.own.volume[i] = step;
            e.set_volume(c, level(step));
        }
        12 => {
            let v = e.own.volume;
            for (i, v) in [v[0], v[1], v[2], 4, 1].into_iter().enumerate() {
                e.m.set_word(i, v.min(4));
            }
        }
        13 | 25 => {}
        20 | 35 => match p.or(1, 0) {
            0 => e.peek().await?,
            ms => pause(e, ms, &[Key::Enter, Key::Cancel, Key::Ctrl]).await?,
        },
        22 | 34 => e.answer(e.now() as u32),
        30 | 31 => {
            if let Some(name) = p.text(1) {
                e.note(format!("the film {} is left out", e.files.decode(name)));
            }
            e.answer_word(0);
            e.answer(0);
        }
        36 => {
            let down = e.any_held(&[Key::Enter, Key::Ctrl]).into();
            e.answer_word(down);
            e.answer(down);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Places on the two maps of 愛姉妹 that a zoom begins with.
const TOWN: [(i32, i32); 5] = [(60, 8), (129, 320), (416, 312), (368, 40), (0, 0)];
const SCHOOL: [(i32, i32); 5] = [(452, 336), (20, 304), (436, 32), (8, 8), (216, 204)];

/// Number of a place by its name, also in Chinese.
fn place_number(name: &str, school: bool) -> u32 {
    let has = |s: &str| name.chars().any(|c| s.contains(c));
    let kinds: &[&str] = if school {
        &["", "体體", "美", "屋顶頂楼台", "教"]
    } else {
        &["学學", "北", "事", "野"]
    };
    let found = kinds.iter().rposition(|s| has(s));
    let outside = school && has("外");
    if outside {
        0
    } else {
        found.map_or(255, |i| i as u32)
    }
}

async fn util_sisters(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => shake(e, p).await?,
        1 => e
            .gfx
            .copy(0, rect(p.i(1), p.i(2), p.i(3), p.i(4)), TEXT, (0, 0)),
        2 => copy_text(e, p),
        3 => next_line(e, p),
        4 => {
            // The name stands behind a mark.
            let name = e.files.decode(e.m.text(p.u(2) + 1));
            e.answer_word(place_number(&name, p.n(1) != 0));
        }
        5 => {
            let places = if p.n(1) != 0 { SCHOOL } else { TOWN };
            match places.get(p.u(2)) {
                Some(&(x, y)) => e.zoom(rect(x, y, 180, 136), 2, 0, 350).await?,
                None => e.note("a zoom begins with an unknown place"),
            }
        }
        // Settings of the start program, which nothing changes here.
        6 | 11 => e.answer(0),
        16 => e.answer(1),
        7 => {
            for b in [16, 2, 8, 255, 0] {
                e.push_log(b);
            }
        }
        8 => e.next_line(),
        9 | 15 => {}
        10 => return Err(crysirror_system35::Stop::Quit),
        12 => {
            if p.n(1) == 0 {
                e.own.modern.next_voice = None;
            }
        }
        13 => e.zoom(rect(p.i(1), p.i(2), 160, 120), 5, 0, 350).await?,
        14 => credits(e, p.i(1).clamp(0, 1280)).await?,
        _ => return Ok(false),
    }
    Ok(true)
}
/// Copy as many letters as fit in a line, from an offset on.
fn next_line(e: &mut Engine, p: &Params) {
    let (at, to, most, from) = (p.u(1), p.u(2), p.u(3), p.u(4));
    let rest = {
        let all = e.m.text(at).to_vec();
        // Do not begin inside of a letter.
        let mut start = 0;
        while start < from && start < all.len() {
            start += e.char_size(all[start]);
        }
        let start = start.max(from);
        (start, all.get(start..).unwrap_or(&[]).to_vec())
    };
    let (start, text) = rest;
    let line = e.cut_text(&text, most);
    let size = line.len() as u32;
    e.m.put(to, &[line, &[0, 0]].concat());
    e.answer_word(size);
    e.answer(start as u32);
}
async fn credits(e: &mut Engine, end: i32) -> R {
    let mut at = e.now();
    for y in (-end..480).rev() {
        e.gfx.copy(1, rect(0, 0, 400, 1280), 0, (120, y));
        if e.held(Key::Cancel) {
            e.answer(1);
            return Ok(());
        }
        e.pace(&mut at, FRAME).await?;
    }
    e.answer(0);
    Ok(())
}

async fn util_yukinojou(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => shake(e, p).await?,
        2 => copy_text(e, p),
        3 if p.len() > 8 => e.copy_call(p),
        27 if p.len() > 11 => e.compose_call(p, e.wide_mask()),
        80 if p.len() > 11 => e.own.modern.gradient = Some(p.clone()),
        81 => gradient(e, p),
        84 => {
            let name = p.s(1);
            let found = e
                .files
                .data(name)
                .or_else(|| Some(e.files.picture(name)?.1));
            let Some(d) = found else {
                e.note(format!("{} is missing", e.files.decode(name)));
                return Ok(true);
            };
            let at = match p.u(2) {
                0 => {
                    e.set_sl(MASKS, 0x50_0000);
                    0x50_0000
                }
                at => at.checked_sub(DATA).unwrap_or(at),
            };
            // The first part holds the script that runs.
            if at < 0x4_0000 || !e.m.load(at, &d) {
                e.note(format!("{} does not fit", e.files.decode(name)));
            }
        }
        3..=5 | 27 | 28 | 33..=35 | 39 | 43 | 50 | 53 | 80 | 85 | 205..=208 | 267 => {}
        _ => return Ok(false),
    }
    Ok(true)
}
/// One step of a change from one picture to another, row by row.
fn gradient(e: &mut Engine, p: &Params) {
    let Some(way) = e.own.modern.gradient.clone() else {
        return;
    };
    let ((new, n), (old, ox, oy)) = shared::ways(&way);
    let (to, x, y) = third(&way);
    let (w, h, at) = (p.i(1), p.i(2), p.u(3));
    let step = (e.sl(19) & 0xff) as usize;
    let first = if e.m.get(at, h.max(0) as usize * 256).is_some() {
        at
    } else {
        DATA + at
    };
    for row in 0..h.min(n.h) {
        let a = e.m.u8(first + row as usize * 256 + step);
        // The table says how much of the second picture is left.
        e.gfx
            .copy(new, rect(n.x, n.y + row, w, 1), to, (x, y + row));
        e.gfx
            .blend(old, rect(ox, oy + row, w, 1), to, (x, y + row), a.into());
    }
}
