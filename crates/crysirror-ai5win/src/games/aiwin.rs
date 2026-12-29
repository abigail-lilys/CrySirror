//! The titles of AIWIN: 臭作 with 256 colours, and 鬼作, 禿作 and 河原崎家の一族
//! with more. The first one counts columns of eight pixels, the others single
//! pixels. A title that is not known goes with the first.

mod menu;
mod room;

use super::pages;
use crate::aiwin::Entry;
use crate::anim::State;
use crate::audio::Channel;
use crate::engine::{Engine, Key, Params, R};
use crate::formats::film::Film;
use crate::formats::picture::Pixels;
use crate::gfx::{Rect, rect};
use crate::memory::PALETTE;
use crate::profile::Game;

const MUSIC: Channel = Channel::Music;
const EFFECT: Channel = Channel::Effect(0);
const VOICE: Channel = Channel::Voice(0);
const SILENT: i32 = -5000;
/// Animation files, one for the first ten programs and one for the others.
const PROGRAMS: usize = 0xa_0000;

// System words of the first title.
const TIME: usize = 13;
/// A change of colours cannot be cut short.
const WHOLE: usize = 19;
/// The first 16 colours stay as they are.
const FIXED: usize = 69;
/// The mask of the first title, and its first own colour.
const MASK: u32 = 10;

/// Colours 26 to 41 belong to the program.
const LOW: std::ops::Range<usize> = 10..26;
const OWN: std::ops::Range<usize> = 26..42;
const HIGH: std::ops::Range<usize> = 42..246;

#[derive(Default)]
pub(crate) struct Aiwin {
    pub menus: Vec<Vec<Entry>>,
    /// Texts go here while the name of an entry is asked for.
    label: Option<Vec<u8>>,
    music: Vec<u8>,
    effect: Vec<u8>,
    /// Colours of the last picture that did not change those of the script.
    other_colors: Vec<[u8; 3]>,
    /// The text window is on the screen.
    window: bool,
    zoomed: Rect,
    plan: room::Plan,
}

pub(crate) fn has(game: Game) -> bool {
    matches!(game, Game::Shuusaku | Game::Kisaku | Game::Kawarazakike)
}
fn is_first(e: &Engine) -> bool {
    e.p.family == Game::Shuusaku
}
/// 臭作 itself, whose program draws rooms, clocks and menus.
fn is_shuusaku(e: &Engine) -> bool {
    e.p.game == Game::Shuusaku
}
/// The colour that copies leave out.
pub(crate) fn mask(e: &Engine) -> u32 {
    match e.p.family {
        Game::Shuusaku => MASK,
        Game::Kisaku => 0x3e0,
        _ => 0xff00,
    }
}

pub(crate) fn prepare(e: &mut Engine) {
    let w = e.p.words;
    let first = is_first(e);
    e.set_sw(w.text + 2, if first { 79 } else { 639 });
    e.set_sw(w.text + 3, 479);
    e.text.bold = true;
    if first {
        for (i, v) in [
            (w.back, 0xff),
            (TIME, 32),
            (w.line_space, 18),
            (60, 0xffff),
            (61, 0xffff),
        ] {
            e.set_sw(i, v);
        }
        if is_shuusaku(e) {
            e.set_sw(
                50,
                e.options.ini.number("ENV", "KETTEI").unwrap_or(0) as u32,
            );
            for (name, i) in [("selwaku.gpx", 5), ("bll.gpx", 0)] {
                room::picture(e, name, i, true);
            }
        }
    } else {
        e.set_sw(w.line_space, 20);
        e.set_sw(TIME, 16);
        (e.text.back, e.text.front) = (
            0,
            if e.p.depth.is_true() {
                0xff_ffff
            } else {
                0x7fff
            },
        );
    }
}
pub(crate) fn restore(e: &mut Engine) {
    e.own.aiwin.window = false;
}
pub(crate) async fn update(e: &mut Engine) -> R {
    if is_shuusaku(e) {
        room::update(e);
    }
    Ok(())
}

/// Texts have no unit of their own: `％` begins a line.
pub(crate) async fn draw(e: &mut Engine, text: &[u8]) -> R {
    if let Some(label) = &mut e.own.aiwin.label {
        label.extend_from_slice(text);
        return Ok(());
    }
    let letters = e.letters(text);
    let all: String = letters.iter().map(|l| l.0).collect();
    e.shapes(&all, e.text.size).await?;
    let first = is_first(e);
    let w = e.p.words;
    let word = |i: usize| i32::from(e.sw(i));
    let (left, right, line) = (word(w.text), word(w.text + 2), word(w.line_space));
    let (mut x, mut y) = (word(w.pen), word(w.pen + 1));
    // Columns, or pixels.
    let (unit, end) = if first {
        (1, left + right)
    } else {
        (8, right + 1)
    };
    let line = if !first && line < 8 { 20 } else { line };
    let surface = e.target();
    for (c, wide) in letters {
        if matches!(c, '％' | '\n') {
            (x, y) = (left, y + line);
            continue;
        }
        let step = if wide { unit * 2 } else { unit };
        if x + step > end && (first || right > left) {
            (x, y) = (left, y + line);
        }
        e.draw_letter(c, if first { x * 8 } else { x }, y, surface);
        x += step;
    }
    e.set_sw(w.pen, x as u32);
    e.set_sw(w.pen + 1, y as u32);
    Ok(())
}

// Statements.

/// An area by its first and last column or pixel.
fn area(e: &Engine, p: &Params, i: usize) -> Rect {
    if is_first(e) {
        let ((x, y), (right, bottom)) = (p.at(i), p.at(i + 2));
        rect(x * 8, y, (right - x + 1) * 8, bottom - y + 1)
    } else {
        p.corners(i)
    }
}
fn point(e: &Engine, p: &Params, i: usize) -> (i32, i32) {
    let (x, y) = p.at(i);
    (if is_first(e) { x * 8 } else { x }, y)
}

pub(crate) async fn statement(e: &mut Engine, op: u8, p: &Params) -> R<bool> {
    let first = is_first(e);
    match op {
        0x0e => return load(e, p),
        0x0f => return Ok(save(e, p)),
        0x15 => {
            let text = e.digits(p.n(0), 0, false);
            draw(e, &text).await?;
        }
        0x16 if first => {
            let c = p.n(0);
            e.set_sw(e.p.words.back, c);
            (e.text.back, e.text.front) = ((c >> 8 & 0xff) + 10, (c & 0xff) + 10);
        }
        0x16 => {
            (e.text.front, e.text.back) = (p.n(0), p.or(1, 0));
            e.set_sw(e.p.words.back, e.text.back);
        }
        0x20 => wait(e, p.or(0, 0)).await?,
        0x21 => clear(e),
        0x22 => finish_message(e).await?,
        0x23 => picture(e, p),
        0x24..=0x26 => {
            let ((from, r), (to, at)) = ((p.u(4), area(e, p, 0)), (p.u(7), point(e, p, 5)));
            match op {
                0x24 => e.gfx.copy(from, r, to, at),
                0x25 => e.gfx.copy_masked(from, r, to, at, mask(e)),
                _ => e.gfx.swap(from, r, to, at),
            }
        }
        0x27 => e.gfx.fill(e.target(), area(e, p, 0), background(e)),
        0x28 => e.gfx.invert(e.target(), area(e, p, 0)),
        0x29 if first => {
            let i = p.u(0);
            if i < 16 || (32..246).contains(&i) {
                let [r, g, b] = [1, 2, 3].map(|k| p.n(k) as u8);
                e.m.put(PALETTE + (10 + i) * 4, &[b, g, r, 1]);
            }
        }
        0x2a..=0x2c if first => colors(e, op, p).await?,
        0x2a..=0x2c => {
            if p.len() >= 3 {
                e.fade_out(color(e, p), 250, true).await?;
            } else {
                e.fade_in(250, true).await?;
            }
        }
        0x2d => match p.or(0, u32::MAX) {
            0 => e.show_cursor(true),
            1 => e.show_cursor(false),
            2 => {
                let (x, y) = e.pointer();
                e.m.set_long(23, x as u32);
                e.m.set_long(24, y as u32);
            }
            3 => e.move_pointer(p.i(1), p.i(2)),
            4 if p.n(1) == 0 => e.plain_cursor(),
            4 => e.use_cursor(p.u(1) - 1, &[500]),
            _ => return Ok(false),
        },
        0x2e => return animation(e, p).await,
        0x2f => e.own.aiwin.music = p.s(0).to_vec(),
        0x30 => e.own.aiwin.effect = p.s(0).to_vec(),
        0x31 => e.play_voice(p.s(0), 0),
        0x32 => return sound(e, p).await,
        0x33 if first => film(e, p.s(0)).await?,
        0x34 if !first => blend(e, p),
        _ => return Ok(false),
    }
    Ok(true)
}

fn name(e: &Engine, p: &Params) -> String {
    let no = p.n(1);
    if is_first(e) {
        format!("FLAG{no}")
    } else {
        format!("FLAG{no:04}")
    }
}
/// The parts of a save: longs, words, and flags with what follows them.
fn part(e: &Engine, p: &Params) -> Option<(usize, usize)> {
    let l = e.p.layout;
    Some(match p.n(0) {
        2 if is_first(e) => (l.flags, l.size - l.flags),
        2 => (l.flags, l.flag_count),
        3 => (l.longs, 26 * 4),
        4 if l.words + p.u(2) * 2 + 2 <= l.flags => (l.words + p.u(2) * 2, 2),
        _ => return None,
    })
}
fn load(e: &mut Engine, p: &Params) -> R<bool> {
    let name = name(e, p);
    if p.n(0) == 0 {
        let size = e.p.layout.size;
        let Some(mut d) = e.read_save(&name) else {
            e.note(format!("{name} is not there"));
            return Ok(true);
        };
        d.resize(size, 0);
        let script: Vec<u8> = d
            .iter()
            .copied()
            .take(e.p.layout.name - 1)
            .take_while(|&b| b != 0)
            .collect();
        if e.files.has_script(&script) {
            e.m.put(0, &d);
            restore(e);
            e.sc.next = Some(script);
        } else {
            e.note(format!("{name} has no script to go on with"));
        }
        return Ok(true);
    }
    let part = part(e, p);
    if let Some((at, size)) = part
        && let Some(d) = e.read_part(&name, at, size)
    {
        e.m.put(at, &d);
    }
    Ok(part.is_some())
}
fn save(e: &mut Engine, p: &Params) -> bool {
    let name = name(e, p);
    let l = e.p.layout;
    // The menu that is open does not go into a save.
    let open = is_shuusaku(e).then(|| e.m.word(116));
    if open.is_some() {
        e.m.set_word(116, 0);
    }
    let known = match p.n(0) {
        0 => {
            e.save_all(&name);
            true
        }
        3 => {
            // The most of both, flag by flag.
            let mut d = e.save_or_empty(&name);
            d.resize(l.size, 0);
            for i in 0..l.flag_count {
                let (old, new) = (d[l.flags + i], e.m.flag(i));
                let bits = is_first(e) && (1350..1400).contains(&i);
                d[l.flags + i] = if bits {
                    old | new
                } else {
                    (old & 0xf0).max(new & 0xf0) | (old & 15).max(new & 15)
                };
            }
            let mut end = l.flags + l.flag_count;
            if is_first(e) {
                d[l.heap..l.size].copy_from_slice(&e.m.raw[l.heap..l.size]);
                end = l.size;
            }
            e.write_part(&name, l.flags, &d[l.flags..end]);
            true
        }
        4 => {
            let part = part(e, p);
            if let Some((at, size)) = part {
                e.write_part(&name, at, &e.m.raw[at..at + size]);
            }
            part.is_some()
        }
        _ => false,
    };
    if let Some(v) = open {
        e.m.set_word(116, v.into());
    }
    known
}

async fn wait(e: &mut Engine, time: u32) -> R {
    if time > 0 {
        let end = e.now() + u64::from(time) * 10;
        while e.now() < end && !e.held(Key::Shift) && (is_first(e) || !e.held(Key::Ctrl)) {
            e.peek().await?;
        }
        return Ok(());
    }
    loop {
        if e.held(Key::Ctrl) {
            return e.delay(16).await;
        }
        if e.held(Key::Enter) {
            return e.wait_up(Key::Enter).await;
        }
        e.peek().await?;
    }
}
fn background(e: &Engine) -> u32 {
    if is_first(e) {
        u32::from(e.sw(e.p.words.back) >> 8) + 10
    } else {
        e.text.back
    }
}
fn pen_home(e: &mut Engine) {
    let w = e.p.words;
    e.set_sw(w.pen, e.sw(w.text).into());
    e.set_sw(w.pen + 1, e.sw(w.text + 1).into());
}
fn clear(e: &mut Engine) {
    let w = e.p.words;
    let [x, y, right, bottom] = [0, 1, 2, 3].map(|i| i32::from(e.sw(w.text + i)));
    let unit = if is_first(e) { 8 } else { 1 };
    let r = rect(x * unit, y, (right - x + 1) * unit, bottom - y + 1);
    e.gfx.fill(e.target(), r, background(e));
    pen_home(e);
}
/// Wait until the text was read, and take it away.
async fn finish_message(e: &mut Engine) -> R {
    let own = is_shuusaku(e);
    let mut hidden = false;
    loop {
        if !hidden && e.held(Key::Enter) {
            e.wait_up(Key::Enter).await?;
            break;
        }
        if !hidden && e.held(Key::Ctrl) {
            e.delay(16).await?;
            break;
        }
        if own && e.held(Key::Cancel) {
            e.wait_up(Key::Cancel).await?;
            room::swap_window(e);
            hidden = !hidden;
            if hidden {
                e.anim.go_on(1..2);
            } else {
                e.pause_animations(1..2).await?;
            }
        }
        e.peek().await?;
    }
    if own {
        room::clear_window(e);
    }
    if e.p.family == Game::Kisaku {
        clear(e);
    } else {
        pen_home(e);
    }
    e.stop_sound(VOICE);
    Ok(())
}

fn picture(e: &mut Engine, p: &Params) {
    let Some(pic) = e.read_picture(p.s(0)) else {
        return;
    };
    let w = e.p.words.picture;
    let i = e.target();
    if is_first(e) {
        // A place moves the picture away from its own one.
        let (x, y) = if p.len() > 1 { point(e, p, 1) } else { (0, 0) };
        e.gfx.draw(i, &pic, pic.x + x, pic.y + y);
        if let Pixels::Indexed(_, colors) = &pic.pixels {
            if e.is(e.p.flags.load_palette) {
                room::keep(e, &colors[..], 0..256);
            } else {
                e.own.aiwin.other_colors = colors.to_vec();
            }
        }
        for (k, v) in [pic.x / 8, pic.y, pic.w as i32 / 8, pic.h as i32]
            .into_iter()
            .enumerate()
        {
            e.set_sw(w + k, v as u32);
        }
        return;
    }
    let (x, y) = if p.len() >= 3 {
        p.at(1)
    } else {
        (pic.x, pic.y)
    };
    e.gfx.draw(i, &pic, x, y);
    for (k, v) in [x, y, pic.w as i32, pic.h as i32].into_iter().enumerate() {
        e.set_sw(w + k, v as u32);
    }
}

// Colours of the first title.

fn ranges(e: &Engine, own: bool) -> Vec<std::ops::Range<usize>> {
    let low = (e.sw(FIXED) == 0).then_some(LOW);
    low.into_iter()
        .chain(own.then_some(OWN))
        .chain([HIGH])
        .collect()
}
fn show_colors(e: &mut Engine) {
    for r in ranges(e, false) {
        e.show_colors(PALETTE, r);
    }
}
fn goal(e: &Engine, one: Option<[u8; 3]>, own: bool) -> Vec<(usize, [u8; 3])> {
    let all = ranges(e, own).into_iter().flatten();
    all.map(|i| (i, one.unwrap_or_else(|| e.m.color(PALETTE, i))))
        .collect()
}
/// Go over to one colour, or to those of the script.
async fn cross(e: &mut Engine, one: Option<[u8; 3]>, own: bool) -> R {
    let to = goal(e, one, own);
    let ms = u32::from(e.sw(TIME)) * 16;
    let start = e.now();
    let old = e.gfx.palette;
    loop {
        let t = e.now() - start;
        if t >= u64::from(ms) || e.sw(WHOLE) == 0 && e.held(Key::Shift) {
            break;
        }
        for &(i, c) in &to {
            e.gfx.palette[i] = std::array::from_fn(|k| part_of(old[i][k], c[k], t as u32, ms));
        }
        e.gfx.dirty = true;
        e.peek().await?;
    }
    to.iter().for_each(|&(i, c)| e.gfx.palette[i] = c);
    e.gfx.dirty = true;
    Ok(())
}
fn part_of(a: u8, b: u8, t: u32, all: u32) -> u8 {
    let (a, b) = (i64::from(a), i64::from(b));
    (a + (b - a) * i64::from(t) / i64::from(all.max(1))) as u8
}
/// The same with one step for each part of a colour at a time.
async fn creep(e: &mut Engine, one: Option<[u8; 3]>) -> R {
    let to = goal(e, one, false);
    let ms = u64::from(e.sw(TIME));
    let mut at = e.now();
    loop {
        let mut done = true;
        for &(i, c) in &to {
            for (k, &c) in c.iter().enumerate() {
                let now = &mut e.gfx.palette[i][k];
                *now = now.saturating_add_signed((i16::from(c) - i16::from(*now)).signum() as i8);
                done &= *now == c;
            }
        }
        e.gfx.dirty = true;
        if done || e.sw(WHOLE) == 0 && e.held(Key::Shift) {
            break;
        }
        e.pace(&mut at, ms).await?;
    }
    to.iter().for_each(|&(i, c)| e.gfx.palette[i] = c);
    e.peek().await
}
async fn colors(e: &mut Engine, op: u8, p: &Params) -> R {
    let one = (!p.is_empty()).then(|| [0, 1, 2].map(|i| p.n(i) as u8));
    match op {
        0x2a => {
            goal(e, one, false)
                .into_iter()
                .for_each(|(i, c)| e.gfx.palette[i] = c);
            e.gfx.dirty = true;
        }
        0x2b => cross(e, one, false).await?,
        _ => creep(e, one).await?,
    }
    Ok(())
}
/// Colours that an animation brings. They begin at the first own colour.
pub(crate) fn animation_colors(e: &mut Engine, place: usize) {
    let new = super::doukyuusei2::file_colors(e, place);
    for i in ranges(e, false).into_iter().flatten() {
        e.gfx.palette[i] = new[i - 10];
    }
    e.gfx.dirty = true;
}
/// Three parts as a colour of the later titles.
fn color(e: &Engine, p: &Params) -> u32 {
    let mut c = [0, 1, 2].map(|i| p.n(i));
    if e.p.depth.is_true() {
        if c.iter().all(|&v| v < 32) {
            c = c.map(|v| v << 3);
        }
        (c[0] & 255) << 16 | (c[1] & 255) << 8 | c[2] & 255
    } else {
        (c[0] & 31) << 10 | (c[1] & 31) << 5 | c[2] & 31
    }
}
/// One picture over another one, into a third place.
fn blend(e: &mut Engine, p: &Params) {
    let (r, to, at) = (p.corners(0), p.u(7), p.at(5));
    if p.len() < 12 {
        return e.gfx.copy(p.u(4), r, to, at);
    }
    let a = p.n(11);
    e.gfx.copy(p.u(10), rect(p.i(8), p.i(9), r.w, r.h), to, at);
    e.gfx
        .blend(p.u(4), r, to, at, if a < 32 { a * 8 } else { a.min(255) });
}

async fn animation(e: &mut Engine, p: &Params) -> R<bool> {
    let size = if is_first(e) { 0x1_0000 } else { 0x2_0000 };
    if let Some(name) = p.text(0) {
        let second = usize::from(p.or(1, 0) != 0);
        match e.files.data(name) {
            Some(d) if d.len() <= size => {
                e.m.load(PROGRAMS + second * size, &d);
                (second * 10..second * 10 + 10).for_each(|i| e.halt_animation(i));
            }
            _ => e.note(format!("the animation {} is missing", e.files.decode(name))),
        }
        return Ok(true);
    }
    let no = p.n(0);
    let second = usize::from(no >= 16);
    let slot = || p.u(1).min(100) + second * 10;
    match no & 15 {
        0 => e.load_animation_at(slot(), p.u(2), PROGRAMS + second * size),
        1 => e.start_animation(slot()),
        2 => e.pause_animations(slot()..slot() + 1).await?,
        3 => {
            e.start_animation(slot());
            while e.anim.running(slot()..slot() + 1) {
                e.peek().await?;
            }
        }
        4 => e.halt_animation(slot()),
        6 if second == 0 => e.anim.go_on(0..10),
        7 if second == 0 => e.pause_animations(0..10).await?,
        8 if second == 0 => e.anim.go_on(slot()..slot() + 1),
        _ => return Ok(false),
    }
    Ok(true)
}

async fn sound(e: &mut Engine, p: &Params) -> R<bool> {
    let ms = || p.n(1).saturating_add(1).saturating_mul(1500);
    match p.n(0) {
        0 => {
            let name = e.own.aiwin.music.clone();
            e.play_music(&name);
        }
        1 => e.stop_sound(MUSIC),
        3 => e.start_fade(MUSIC, SILENT, ms(), true),
        5 if is_first(e) => e.set_volume(MUSIC, (p.i(1) * 50 + SILENT).min(0)),
        16 => {
            let name = e.own.aiwin.effect.clone();
            e.play_effect(&name, 0);
        }
        17 => e.stop_sound(EFFECT),
        19 => e.start_fade(EFFECT, SILENT, ms(), true),
        20 => e.fade(EFFECT, SILENT, ms(), true, true).await?,
        22 => e.wait_sound(EFFECT).await?,
        _ => return Ok(false),
    }
    Ok(true)
}

/// A short film, which changes the picture under it.
async fn film(e: &mut Engine, name: &[u8]) -> R {
    const PLACE: (i32, i32) = (56, 72);
    let data = e.files.movie(name);
    let Some(film) = data.as_deref().and_then(Film::read) else {
        e.note(format!(
            "the film {} is missing or broken",
            e.files.decode(name)
        ));
        return Ok(());
    };
    for (i, &[r, g, b]) in film.colors.iter().enumerate().take(172).skip(31) {
        e.m.put(PALETTE + (10 + i) * 4, &[b, g, r]);
    }
    show_colors(e);
    let mut at = e.now();
    for i in 0..film.frames.len() {
        let s = e.gfx.surface(0);
        if !film.draw(i, s, PLACE) {
            e.note(format!("the film {} is broken", e.files.decode(name)));
            break;
        }
        e.pace(&mut at, 80).await?;
    }
    Ok(())
}

// Menus.

/// Let the player choose. Entries have their number and the place of their
/// text. Zero means none.
pub(crate) async fn choose(e: &mut Engine, entries: &[(u32, usize)], mode: u32) -> R<u32> {
    if entries.is_empty() {
        return Ok(0);
    }
    // Nothing moves behind a menu.
    let kept = pause(e);
    let taken = if is_shuusaku(e) {
        match mode {
            1 => menu::draw_lots(e, entries).await?,
            _ => menu::choose(e, entries, mode == 2).await?,
        }
    } else {
        let mut names = Vec::new();
        for &(_, at) in entries {
            e.own.aiwin.label = Some(Vec::new());
            e.run_entry(at).await?;
            let name = e.own.aiwin.label.take().unwrap_or_default();
            names.push(e.files.decode(&name));
        }
        let leave = !is_first(e) || mode == 2;
        pages::pick(e, &names, leave)
            .await?
            .map_or(0, |i| entries[i].0)
    };
    go_on(e, &kept);
    Ok(taken)
}
fn pause(e: &mut Engine) -> Vec<usize> {
    let running = |i: &usize| e.anim.slots[*i].state == State::Running;
    let kept: Vec<usize> = (0..e.anim.slots.len()).filter(running).collect();
    kept.iter()
        .for_each(|&i| e.anim.slots[i].state = State::Paused);
    kept
}
fn go_on(e: &mut Engine, kept: &[usize]) {
    kept.iter().for_each(|&i| e.anim.go_on(i..i + 1));
}

// Utility calls.

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match e.p.family {
        Game::Shuusaku => return room::util(e, no, p).await,
        Game::Kisaku => match no {
            0 | 10 => {}
            24 => wait_animation(e, p).await?,
            26 => quake(e, p.or(1, 4).min(20)).await?,
            _ => return Ok(false),
        },
        _ => match no {
            3 => {
                let from = p.or(1, 1) as usize;
                if (1..e.gfx.surfaces.len()).contains(&from) {
                    let (w, h) = e.gfx.view;
                    e.gfx.copy(from, rect(0, 0, w, h), 0, (0, 0));
                } else {
                    e.gfx.cover(None);
                }
            }
            // The title page: begin, load or leave.
            37 => {
                let names = ["はじめから", "続きから", "終了"].map(str::to_owned);
                let taken = pages::pick(e, &names, false).await?.unwrap_or(2);
                e.answer([1, 2, 6][taken]);
            }
            // Whether read texts are skipped.
            24 | 34 | 47 => e.answer(0),
            _ => return Ok(false),
        },
    }
    Ok(true)
}
/// Wait for the end of an animation. A key is answered with one.
async fn wait_animation(e: &mut Engine, p: &Params) -> R {
    let slot = p.or(2, 0) as usize + if p.or(1, 0) != 0 { 10 } else { 0 };
    let answer = loop {
        if e.any_held(&[Key::Enter, Key::Cancel, Key::Ctrl]) {
            break 1;
        }
        if e.anim
            .slots
            .get(slot)
            .is_none_or(|s| s.state == State::Halted)
        {
            break 0;
        }
        e.peek().await?;
    };
    e.answer(answer);
    Ok(())
}
async fn quake(e: &mut Engine, count: u32) -> R {
    let mut at = e.now();
    for i in 0..count {
        // The picture comes closer to its place each time.
        for far in [(count - i) as i32, 0] {
            e.gfx.shift = (0, far);
            e.gfx.dirty = true;
            e.pace(&mut at, 20).await?;
        }
    }
    Ok(())
}
