//! The remakes from 2003 on: 同級生 and 野々村病院 of 2008, ドラゴンナイト 4,
//! 下級生 2, 花と蛇, 脱衣雀 3, らいむいろ戦奇譚 and 流奇譚 X. They share their
//! system calls. The utility calls are known for 同級生 and in part for the
//! others.

mod dk4;
mod windows;

use super::{doukyuusei, pages, shared};
use crate::audio::Channel;
use crate::engine::{Engine, Key, Params, R};
use crate::files::places;
use crate::gfx::{Rect, Surface, rect};
use crate::ini::Ini;
use crate::memory::DATA;
use crate::profile::Game;
use crate::save::file;

const MUSIC: Channel = Channel::Music;
const SILENT: i32 = -5000;

// Bits of the flag word that the calls themselves use.
const LOG: u16 = 0x10;
const LOG_TEXT: u16 = 0x20;
const HALT: u16 = 0x400;
const MEASURE: u16 = 0x800;
const EFFECTS: u16 = 0x2000;

// Where each file goes, as distances in the data area.
const LIBRARY: usize = 0x10_0000;
const SECOND: usize = 0x18_0000;
const PROGRAMS: usize = 0x20_0000;
const AREAS: usize = 0x28_0000;
const FILES: usize = 0x30_0000;
const PICTURES: usize = 0x40_0000;
const FREE: usize = 0x60_0000;
const TOWN: usize = 0x68_0000;
/// Largest library.
const LIBRARY_SIZE: usize = 0x8_0000;

/// The word that names the surface where the next picture is made.
const STAGE: usize = 23;
/// Bytes behind the system longs before the free part of the variables.
pub(super) const MORE_WORDS: usize = 200;

/// Lines that are kept, and the address of the first one.
const LINES: usize = 66;
const LINE_PLACE: u32 = 0x7000_0000;
/// Texts that were read, one bit each.
const READ_SIZE: usize = 5000;
const READ_FILE: &str = "MesSkip.dat";
const SETTINGS: &str = "SETTINGS";
/// The name of the player in the free part, with its closing zero.
const NAME_SIZE: usize = 20;

/// The part of the screen for texts, and that of the date.
const WINDOW: Rect = rect(0, 392, 640, 74);
const BAR: Rect = rect(0, 0, 640, 32);

#[derive(Default)]
pub(crate) struct Remakes {
    dk4: dk4::State,
    /// Entries of the choices, in groups: code and number.
    groups: Vec<Vec<(usize, usize, u32)>>,
    group: usize,
    /// The group that the player chooses from.
    open: Vec<(usize, usize, u32)>,
    procedures: Vec<Vec<crate::script::Place>>,
    lines: Vec<Vec<u8>>,
    line: Vec<u8>,
    /// Texts go here while the name of an entry is asked for.
    label: Option<Vec<u8>>,
    read: Vec<u8>,
    settings: Vec<(String, String, i32)>,
    /// The text window, the bar above it and its row.
    window: bool,
    bar: bool,
    bar_row: i32,
    date: Option<Surface>,
    changed: bool,
    /// Family name and given name of 下級生 2.
    names: Option<[String; 2]>,
}

pub(crate) fn has(game: Game) -> bool {
    game.is_remake()
}

pub(crate) fn prepare(e: &mut Engine) {
    e.set_sw(e.p.words.flags, (0x8002 | HALT | EFFECTS).into());
    (e.text.back, e.text.front) = (0, 0xff_ffff);
    let own = &mut e.own.remakes;
    own.bar_row = 360;
    own.read = vec![0; READ_SIZE];
    let kept = Ini::read(&e.save_or_empty(SETTINGS));
    e.own.remakes.settings = kept.numbers().collect();
}
pub(crate) fn restore(e: &mut Engine) {
    let places = [0, PICTURES, PROGRAMS, AREAS, FILES, LIBRARY, FREE, TOWN];
    e.set_sl(0, 0);
    for (i, v) in places.into_iter().enumerate().skip(1) {
        e.set_sl(i, (DATA + v) as u32);
    }
    e.set_sw(STAGE, 10);
    if e.sl(e.p.longs.mask) == 0 {
        e.set_sl(e.p.longs.mask, 0xff00);
    }
}
pub(crate) fn update(e: &mut Engine) {
    if std::mem::take(&mut e.own.remakes.changed) {
        windows::show(e);
    }
}

// Statements.

pub(crate) fn choice_group(e: &mut Engine, p: &Params) {
    let i = p.u(0);
    if i >= 128 {
        return e.note(format!("there is no group {i} of choices"));
    }
    let own = &mut e.own.remakes;
    own.group = i;
    own.groups.resize(own.groups.len().max(i + 1), Vec::new());
    own.groups[i].clear();
}
/// An entry whose code begins here.
pub(crate) fn define_choice(e: &mut Engine, p: &Params) {
    let entry = (e.sc.base, e.sc.ip, p.or(0, 0));
    let own = &mut e.own.remakes;
    own.groups
        .resize(own.groups.len().max(own.group + 1), Vec::new());
    own.groups[own.group].push(entry);
}
pub(crate) fn keep_procedures(e: &mut Engine) {
    if e.own.remakes.procedures.len() < 16 {
        e.own.remakes.procedures.push(e.sc.procedures.clone());
    }
}
pub(crate) fn bring_procedures(e: &mut Engine) {
    if let Some(p) = e.own.remakes.procedures.pop() {
        e.sc.procedures = p;
    }
}
/// The player chooses. The script draws all of it in its procedures.
pub(crate) async fn choose(e: &mut Engine, p: &Params) -> R {
    const KEYS: [(Key, usize); 6] = [
        (Key::Enter, 2),
        (Key::Cancel, 3),
        (Key::Up, 4),
        (Key::Down, 5),
        (Key::Left, 6),
        (Key::Right, 7),
    ];
    let f = e.p.flags;
    let own = &mut e.own.remakes;
    let i = p.or(0, own.group as u32) as usize;
    own.open = own.groups.get(i).cloned().unwrap_or_default();
    let count = own.open.len() as u32;
    e.set_sw(e.p.words.menu_count, count);
    e.turn(f.menu_return, false);
    call_if(e, 8).await?;
    let mut last = None;
    let mut again = 0;
    let done = |e: &Engine| e.is(f.menu_return) || e.is(f.leave) || e.restart;
    while !done(e) {
        call_if(e, 9).await?;
        if done(e) {
            break;
        }
        let held = KEYS.into_iter().find(|&(k, _)| e.held(k));
        match held {
            Some((Key::Enter | Key::Cancel, no)) => call_if(e, no).await?,
            // A key that stays down moves on after a while.
            Some((key, no)) if last != Some(key) || e.now() >= again => {
                again = e.now() + if last == Some(key) { 120 } else { 250 };
                call_if(e, no).await?;
            }
            _ => {}
        }
        last = held.map(|h| h.0);
        if !done(e) {
            e.peek().await?;
        }
    }
    e.turn(f.menu_return, false);
    Ok(())
}
async fn call_if(e: &mut Engine, no: usize) -> R {
    if e.sc.procedures[no].is_some() {
        e.call(no).await?;
    }
    Ok(())
}

pub(crate) async fn draw(e: &mut Engine, text: &[u8]) -> R {
    if let Some(label) = &mut e.own.remakes.label {
        label.extend_from_slice(text);
        return Ok(());
    }
    if e.is(MEASURE) {
        e.answer(e.m.long(18) + text.len() as u32);
        return Ok(());
    }
    if e.is(LOG) && e.is(LOG_TEXT) {
        e.own.remakes.line.extend_from_slice(text);
    }
    e.draw_text(text).await?;
    touched(e, e.target());
    Ok(())
}
/// The text window shows a surface. It is made anew when that changes.
fn touched(e: &mut Engine, surface: usize) {
    let own = &mut e.own.remakes;
    own.changed |= own.window && matches!(surface, 1 | 4 | 8);
}

pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => e.use_font(),
        1 => {
            let text = e.digits(p.or(0, 0), p.or(1, 0) as usize, false);
            draw(e, &text).await?;
        }
        2 => match p.n(0) {
            0 => e.show_cursor(true),
            1 => e.show_cursor(false),
            2 => e.keep_pointer(),
            3 => e.move_pointer(p.i(1), p.i(2)),
            4 => e.use_cursor(p.or(1, 0) as usize * 2, &[500, 500]),
            5 => {
                let turned = e.take_wheel();
                e.m.set_word(18, (turned < 0).into());
                e.m.set_word(25, (turned != 0).into());
            }
            6 => {
                e.take_wheel();
            }
            _ => return Ok(false),
        },
        3 => return Ok(animation(e, p)),
        4 => return save(e, p),
        5 => match p.n(0) {
            0 => p.text(1).into_iter().for_each(|n| e.play_music(n)),
            1 => e.stop_sound(MUSIC),
            2 => e.start_fade(MUSIC, SILENT, p.or(1, 10).saturating_mul(50), true),
            _ => return Ok(false),
        },
        7 if e.game() == Game::DragonKnight4 => return Ok(dk4::voice(e, p)),
        23 if e.game() == Game::DragonKnight4 => return dk4::movie(e, p).await,
        24 if e.game() == Game::DragonKnight4 => return dk4::records(e, p),
        31 if e.game() == Game::DragonKnight4 => return dk4::scene(e, p).await,
        32 if e.game() == Game::DragonKnight4 => return dk4::fade(e, p).await,
        6 | 7 => return Ok(sound(e, no, p)),
        8 => return data(e, p).await,
        9 => {
            if e.is(HALT) {
                e.anim.halt_all();
            }
            picture(e, p, 0);
        }
        10 => return display(e, p).await,
        11 => return Ok(pictures(e, p)),
        12 => e.delay(p.or(0, 0).into()).await?,
        13 => (e.text.back, e.text.front) = (p.n(0), p.n(1)),
        14 => call_far(e, p.n(0)).await?,
        15 => e.area_at(p.n(0), p.n(1), p.n(2).saturating_sub(DATA as u32)),
        16 => {
            let no = e.own.remakes.open.get(p.u(0)).map_or(0xffff, |o| o.2);
            e.answer_word(no);
        }
        18 => {
            let down = key(p.n(0)).is_some_and(|k| e.held(k));
            e.answer((u32::from(down) == p.n(1)).into());
        }
        19 => return lines(e, p).await,
        20 => {
            e.turn(MEASURE, true);
            e.answer(0);
            call_far(e, p.n(0)).await?;
            e.turn(MEASURE, false);
        }
        22 if p.or(0, 2) < 2 => e.keep_pointer(),
        // Where the text window is, and who speaks.
        21 | 22 | 33 => {}
        25 => picture(e, p, usize::from(p.text(0).is_none())),
        26 => read_texts(e, p),
        27 => {
            let words = |i: usize| e.files.decode(p.s(i)).to_ascii_uppercase();
            let (section, name) = (words(1), words(2));
            match p.n(0) {
                0 => e.answer_word(setting(e, &section, &name, p.or(3, 0) as i32) as u32),
                1 => set_setting(e, section, name, p.i(3)),
                _ => return Ok(false),
            }
        }
        29 => e.answer(e.now() as u32),
        _ => return Ok(false),
    }
    Ok(true)
}
/// The keys have an order of their own.
fn key(no: u32) -> Option<Key> {
    const KEYS: [Key; 12] = [
        Key::Enter,
        Key::Cancel,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Shift,
        Key::Ctrl,
        Key::Backspace,
        Key::PageUp,
        Key::PageDown,
        Key::Space,
    ];
    KEYS.get(no as usize).copied()
}

/// Run code that lies anywhere in memory, or show a line that was kept.
async fn call_far(e: &mut Engine, place: u32) -> R {
    match place.checked_sub(LINE_PLACE) {
        Some(i) => match e.own.remakes.lines.get(i as usize).cloned() {
            Some(text) => draw(e, &text).await,
            None => Ok(()),
        },
        None => e.exec_at(place as usize).await,
    }
}

fn animation(e: &mut Engine, p: &Params) -> bool {
    let slot = || p.u(1).min(10) * 32 + p.u(2).min(31);
    match p.n(0) {
        0 => {
            let file = p.or(3, e.sl(2)) as usize;
            e.load_animation_at(slot(), slot(), file.saturating_sub(DATA));
        }
        1 => e.start_animation(slot()),
        2 => e.stop_animation(slot()),
        3 => e.anim.rest(slot()..slot() + 1),
        4 => (0..e.anim.slots.len()).for_each(|i| e.start_animation(i)),
        5 => e.anim.stop_all(),
        6 | 8 => e.anim.rest(0..usize::MAX),
        7 => e.anim.halt_all(),
        9 => e.anim.pause(),
        10 => e.anim.go_on(0..usize::MAX),
        11 => {
            let first = p.u(1).min(10) * 32;
            e.anim.rest(first..first + 32);
        }
        _ => return false,
    }
    true
}

fn save(e: &mut Engine, p: &Params) -> R<bool> {
    let l = e.p.layout;
    let more = l.heap - MORE_WORDS;
    let name = file(p.or(1, 0));
    // A part of the words behind the system variables.
    let words = || {
        let (from, count) = (p.u(2), p.u(3));
        let fits = from.saturating_add(count) * 2 <= MORE_WORDS;
        fits.then_some((more + from * 2, count * 2))
    };
    match p.n(0) {
        0 => {
            e.resume(&name)?;
        }
        1 => e.save_all(&name),
        2 => e.load_flags(&name),
        3 => e.join_flags(&name),
        4 => {
            e.m.fill(l.flags, l.flag_count, 0);
            e.m.fill(more, l.size - more, 0);
        }
        5 => {
            if let Some((at, size)) = words()
                && let Some(d) = e.read_part(&name, at, size)
            {
                e.m.put(at, &d);
            }
        }
        6 => {
            if let Some((at, size)) = words() {
                e.write_part(&name, at, &e.m.raw[at..at + size]);
            }
        }
        7 => e.load_heap(&name, p),
        8 => e.save_heap(&name, p),
        _ => return Ok(false),
    }
    Ok(true)
}

/// Effects and voices, with several of each at a time.
fn sound(e: &mut Engine, no: u32, p: &Params) -> bool {
    let i =
        |at: usize, most: usize| p.or(at, 0) as usize * usize::from((p.or(at, 0) as usize) < most);
    let channel = |at: usize| {
        if no == 6 {
            Channel::Effect(i(at, 3))
        } else {
            Channel::Voice(i(at, 2))
        }
    };
    match p.n(0) {
        0 if no == 6 => e.play_effect(p.s(1), i(2, 3)),
        0 => e.play_voice(p.s(1), i(2, 2)),
        1 => e.stop_sound(channel(1)),
        2 if no == 6 => e.start_fade(channel(1), SILENT, 300, true),
        3 => e.answer(e.playing(channel(1)).into()),
        _ => return false,
    }
    true
}

async fn data(e: &mut Engine, p: &Params) -> R<bool> {
    // A file that the script wrote has the name without folders.
    let own = |e: &Engine| {
        let name = e.files.decode(p.s(1));
        name.rsplit(['\\', '/'])
            .next()
            .unwrap_or_default()
            .to_owned()
    };
    match p.n(0) {
        0 => {
            let at = p.u(2);
            match e.files.data(p.s(1)).or_else(|| e.read_save(&own(e))) {
                Some(d) => {
                    if !e.m.load(at.wrapping_sub(DATA), &d) {
                        e.note(format!("{} does not fit", own(e)));
                    }
                }
                None => e.note(format!("{} is missing", own(e))),
            }
        }
        1 => match e.m.get(p.u(2), p.u(3)) {
            Some(d) => e.write_save(&own(e), d),
            None => e.note("a script writes a file from outside of memory"),
        },
        2 => library(e, p.s(1), e.sl(5) as usize).await?,
        3 => library(e, p.s(1), DATA + SECOND).await?,
        _ => return Ok(false),
    }
    Ok(true)
}
/// Procedures and subroutines that stay in memory.
async fn library(e: &mut Engine, name: &[u8], at: usize) -> R {
    let Some(mut d) = e.files.script(name) else {
        e.note(format!("the library {} is missing", e.files.decode(name)));
        return Ok(());
    };
    if let Some(n) = places(&d) {
        d.drain(..n);
    }
    if d.len() > LIBRARY_SIZE || !e.m.load(at.wrapping_sub(DATA), &d) {
        e.note(format!("the library {} does not fit", e.files.decode(name)));
        return Ok(());
    }
    e.exec_at(at).await
}

/// Draw a picture. Its name is value `i`, and a place can follow.
fn picture(e: &mut Engine, p: &Params, i: usize) {
    if let Some(name) = p.text(i) {
        shared::picture_at(e, name, (p.len() >= i + 3).then(|| p.at(i + 1)));
        touched(e, e.target());
    }
}
fn whole(e: &Engine) -> Rect {
    rect(0, 0, e.gfx.view.0, e.gfx.view.1)
}
fn stage(e: &Engine) -> usize {
    match e.sw(STAGE).into() {
        i if (1..e.gfx.surfaces.len()).contains(&i) => i,
        _ => 10,
    }
}
fn has_effects(e: &Engine) -> bool {
    e.is(EFFECTS) && setting(e, "DISPEFFECT", "ISPLAY", 0) != 2
}
/// Change over to the picture that was made on another surface.
async fn cross(e: &mut Engine, step: u32) -> R {
    let (all, from) = (whole(e), stage(e));
    e.gfx.copy(0, all, 11, (0, 0));
    if has_effects(e) && step > 0 {
        let mut at = e.now();
        for a in (step..256).step_by(step as usize) {
            e.gfx.copy(11, all, 0, (0, 0));
            e.gfx.blend(from, all, 0, (0, 0), a);
            e.pace(&mut at, 16).await?;
            if e.held(Key::Ctrl) || e.restart {
                break;
            }
        }
    }
    e.gfx.copy(from, all, 0, (0, 0));
    Ok(())
}
async fn display(e: &mut Engine, p: &Params) -> R<bool> {
    let moves = e.is(e.p.flags.animation);
    e.turn(e.p.flags.animation, false);
    e.anim.rest(0..usize::MAX);
    let color = (p.len() > 1).then(|| p.n(1));
    let (all, from) = (whole(e), stage(e));
    let known = match (p.n(0), color) {
        (0, None) => {
            e.gfx.copy(from, all, 0, (0, 0));
            true
        }
        (0, Some(c)) => {
            e.gfx.fill(0, all, c);
            true
        }
        (no @ (1 | 2), _) => {
            if let (1, Some(c)) = (no, color) {
                e.gfx.fill(from, all, c);
            }
            cross(e, 32).await?;
            true
        }
        _ => false,
    };
    e.turn(e.p.flags.animation, moves);
    Ok(known)
}

fn pictures(e: &mut Engine, p: &Params) -> bool {
    let mask = e.wide_mask();
    // Fills have fewer values.
    let v = |i: usize| p.or(i, 0);
    let (from, r, to) = (v(5) as usize, p.corners(1), v(8) as usize);
    let (x, y) = (v(6) as i32, v(7) as i32);
    let target = e.target();
    let changed = match p.n(0) {
        0 => {
            e.gfx.copy(from, r, to, (x, y));
            to
        }
        1 => {
            e.gfx.copy_masked(from, r, to, (x, y), mask);
            to
        }
        2 => {
            e.fill_text(r);
            target
        }
        3 => {
            e.gfx.swap(from, r, to, (x, y));
            to
        }
        4 => {
            e.gfx.swap_colors(target, r, p.n(5), p.n(6));
            target
        }
        5 => {
            e.gfx.blend(from, r, to, (x, y), p.or(9, 128).min(255));
            to
        }
        6 if p.len() >= 13 => {
            // One picture over a ground, into a third place.
            let (ground, place, to, a) = ((to, x, y), p.at(9), p.u(11), p.n(12));
            if (to, place.0, place.1) != ground {
                e.gfx.copy(ground.0, rect(x, y, r.w, r.h), to, place);
            }
            match a {
                0 => {}
                1..=254 => e.gfx.blend(from, r, to, place, a),
                _ => e.gfx.copy(from, r, to, place),
            }
            to
        }
        6 => {
            e.gfx
                .blend_fill(target, r, p.or(5, 0), p.or(6, 128).min(255) as u8);
            target
        }
        7 => {
            e.gfx.copy_over(from, r, to, (x, y));
            to
        }
        8 => {
            e.gfx.copy_with_alpha(from, r, to, (x, y));
            to
        }
        9 => {
            e.gfx.copy_masked_alpha(from, r, to, (x, y), mask);
            to
        }
        10 => {
            e.fill_text(r);
            e.gfx.fill_alpha(target, r, 0);
            target
        }
        _ => return false,
    };
    touched(e, changed);
    true
}

/// The lines that the player can read again.
async fn lines(e: &mut Engine, p: &Params) -> R<bool> {
    let on = e.is(LOG);
    let count = e.own.remakes.lines.len();
    let there = (p.or(1, 0) as usize) < count;
    match p.n(0) {
        0 if on => e.own.remakes.lines.clear(),
        1 if on && !e.is(LOG_TEXT) => {
            e.turn(LOG_TEXT, true);
            e.own.remakes.line.clear();
        }
        2 if on && e.is(LOG_TEXT) => {
            e.turn(LOG_TEXT, false);
            let own = &mut e.own.remakes;
            if count >= LINES {
                own.lines.remove(0);
            }
            own.lines.push(std::mem::take(&mut own.line));
        }
        0..=2 => {}
        3 => e.answer(count as u32),
        4 => e.answer(if there { LINE_PLACE + p.n(1) } else { 0 }),
        // Lines keep no voice.
        5 => e.answer_word(0),
        6 => windows::read_again(e).await?,
        _ => return Ok(false),
    }
    Ok(true)
}
fn read_texts(e: &mut Engine, p: &Params) {
    let no = p.or(1, 0) as usize;
    let bit = 0x80u8 >> (no & 7);
    let mut answer = 0;
    match p.n(0) {
        0 => {
            let mut d = e.save_or_empty(READ_FILE);
            d.resize(READ_SIZE, 0);
            e.own.remakes.read = d;
        }
        1 => e.write_save(READ_FILE, &e.own.remakes.read),
        2 => e.own.remakes.read.fill(0),
        3 => {
            if let Some(b) = e.own.remakes.read.get_mut(no >> 3) {
                *b |= bit;
            }
        }
        4 => {
            answer = e
                .own
                .remakes
                .read
                .get(no >> 3)
                .is_some_and(|b| b & bit != 0)
                .into()
        }
        _ => {}
    }
    e.answer_word(answer);
}

/// A number of the settings file, with what the script changed in it.
fn setting(e: &Engine, section: &str, name: &str, other: i32) -> i32 {
    let own = e
        .own
        .remakes
        .settings
        .iter()
        .find(|s| s.0 == section && s.1 == name);
    own.map(|s| s.2)
        .or_else(|| e.options.ini.number(section, name))
        .unwrap_or(other)
}
fn set_setting(e: &mut Engine, section: String, name: String, v: i32) {
    let all = &mut e.own.remakes.settings;
    all.retain(|s| s.0 != section || s.1 != name);
    all.push((section, name, v));
    let text: String = all
        .iter()
        .map(|s| format!("[{}]\n{}={}\n", s.0, s.1, s.2))
        .collect();
    e.write_save(SETTINGS, text.as_bytes());
}

// Utility calls.

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    if no == 0 {
        shake(e, p).await?;
        return Ok(true);
    }
    match e.p.family {
        Game::Doukyuusei2008 => return util_first(e, no, p).await,
        Game::Nonomura2008 => match no {
            1 if p.len() >= 6 => {
                let r = p.corners(2);
                e.gfx.copy(p.u(1), r, 0, (r.x, r.y));
            }
            2 => cross(e, p.or(1, 32)).await?,
            1 | 3 | 4 | 6..=8 => cross(e, 32).await?,
            _ => return Ok(false),
        },
        Game::DragonKnight4 => match no {
            10 => return dk4::message(e, p).await,
            11 => dk4::command(e, p),
            26 => return dk4::loading(e, p).await,
            // 0x42ec40 falls through the extension dispatcher for 41.
            41 => {}
            31 => return dk4::title(e, p).await,
            2 => {
                for i in p.u(1)..=p.u(2).min(e.p.layout.flag_count - 1) {
                    e.m.set_flag(i, p.n(3) as u8);
                }
            }
            20 => {
                if let Some(name) = p.text(2) {
                    shared::picture_at(e, name, None);
                }
            }
            21 => return dk4::notice::joined(e, p).await,
            204 => return dk4::notice::item(e, p).await,
            205 => return dk4::notice::recruit(e, p).await,
            23 => return dk4::world::battle::banner(e, p),
            202 => return dk4::town(e, p),
            203 => return dk4::inset(e, p).await,
            400 => return dk4::world::cinematic(e, p).await,
            10000 => return dk4::world::battle::dispatch(e, p).await,
            11000 => return dk4::world::dispatch(e, p).await,
            _ => return Ok(false),
        },
        _ => match no {
            2 => cross(e, p.or(1, 32)).await?,
            3 => cross(e, 32).await?,
            23 => {
                if e.m.word(5) == 0 {
                    e.m.set_word(5, 16);
                }
            }
            50 => {}
            501 if p.len() >= 6 => {
                e.gfx
                    .copy_over(p.u(5), rect(0, 0, p.i(3), p.i(4)), 0, p.at(1));
            }
            1100 => windows::ask_names(e, p).await?,
            _ => return Ok(false),
        },
    }
    Ok(true)
}
async fn util_first(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        1 => {
            let on = p.or(2, 0) == 1;
            let own = &mut e.own.remakes;
            match p.n(1) {
                0 => windows::keep_date(e),
                1 => (own.window, own.bar_row, own.bar) = (on, 360, on && e.m.flag(4006) == 1),
                2 => {
                    (own.window, own.bar_row, own.bar) = (false, 448, on);
                    if on {
                        windows::keep_date(e);
                    }
                }
                3 => own.window = on,
                _ => return Ok(false),
            }
            windows::show(e);
        }
        2 => cross(e, p.or(1, 32)).await?,
        3 => cross(e, 32).await?,
        4 => windows::choose_entry(e).await?,
        5 => windows::choose_place(e).await?,
        6 => {
            let p = Params {
                list: p.list.iter().skip(1).cloned().collect(),
                ..Params::default()
            };
            match p.n(0) {
                3 => e.clear_town(),
                21 => e.hurry_walk(p.u(1)),
                _ => return doukyuusei::town(e, &p).await,
            }
        }
        8 => roll(e).await?,
        9 => windows::ask_name(e).await?,
        10 | 11 => windows::choose_save(e, no == 11).await?,
        12 => {
            if pages::confirm(e, "ゲームを終了しますか？").await? {
                return Err(crysirror_system35::Stop::Quit);
            }
        }
        13 => {
            let at = e.p.layout.heap;
            if let Some(d) = e.read_part(&file(0), at, NAME_SIZE).filter(|d| d[0] != 0) {
                e.m.put(at, &d);
            }
        }
        14 => {
            let want = (p.n(1) << 8 | p.n(2) & 0xff) as u16;
            if let Some((_, x, y)) = windows::spots(e).into_iter().find(|s| s.0 == want) {
                e.move_pointer(x, y);
            }
        }
        15 => {
            // The nearest place in one direction.
            let (way, from) = (p.n(2), p.at(3));
            let mut best: Option<(i32, i32, i32)> = None;
            for (_, x, y) in windows::spots(e) {
                let (dx, dy) = (x - from.0, y - from.1);
                let fits = match way {
                    0 => dy < -4,
                    1 => dy > 4,
                    2 => dx < -4,
                    _ => dx > 4,
                };
                let far = dx * dx + dy * dy;
                if fits && best.is_none_or(|(b, ..)| far < b) {
                    best = Some((far, x, y));
                }
            }
            if let Some((_, x, y)) = best {
                e.move_pointer(x, y);
            }
        }
        7 | 350 | 351 => {}
        _ => return Ok(false),
    }
    Ok(true)
}

async fn shake(e: &mut Engine, p: &Params) -> R {
    let or = |v: u32, other: i32| if v == 0 { other } else { v as i32 };
    let (count, far) = (or(p.or(1, 4), 4).clamp(1, 30), or(p.or(2, 6), 6));
    let far = if (1..e.gfx.view.1).contains(&far) {
        far
    } else {
        8
    };
    for i in 0..count {
        e.gfx.shift = (0, if i & 1 == 1 { far } else { -far });
        e.gfx.dirty = true;
        e.delay(30).await?;
    }
    e.gfx.shift = (0, 0);
    e.gfx.dirty = true;
    Ok(())
}
/// Roll a tall picture from below its first page up to that page.
async fn roll(e: &mut Engine) -> R {
    let all = whole(e);
    if has_effects(e) {
        let step = if setting(e, "DISPEFFECT", "ISPLAY", 0) == 1 {
            4
        } else {
            2
        };
        let mut at = e.now();
        for row in (0..all.h).step_by(step).skip(1) {
            e.gfx.copy(
                7,
                Rect {
                    y: all.h - row,
                    ..all
                },
                0,
                (0, 0),
            );
            e.pace(&mut at, 16).await?;
            if e.any_held(&[Key::Ctrl, Key::Enter]) || e.restart {
                break;
            }
        }
    }
    e.gfx.copy(7, all, 0, (0, 0));
    Ok(())
}
