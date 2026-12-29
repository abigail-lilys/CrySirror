//! 同級生2.

use std::collections::HashMap;

use super::{colors, doukyuusei, shared};
use crate::audio::Channel;
use crate::engine::{Engine, Key, Params, R};
use crate::files::Kind;
use crate::gfx::{Rect, rect};
use crate::memory::{KEPT_PALETTE, PALETTE};

/// Colours that belong to the title. The others are the system's.
const OWN: usize = 236;

#[derive(Default)]
pub(crate) struct Doukyuusei2 {
    colors: Option<HashMap<u64, Vec<[u8; 3]>>>,
    /// Colours that the shown ones move to while the script goes on.
    goal: Option<Vec<[u8; 3]>>,
    goal_at: u64,
    kept: Vec<u8>,
    walk_at: u64,
    petals: Petals,
    snow: Snow,
}

/// The first values of the interface.
pub(super) fn interface(e: &mut Engine) {
    let w = e.p.words;
    let first = [
        (w.flags, 0x27),
        (w.text + 3, 480),
        (w.back, 7),
        (w.weight, 1),
        (19, 0xffff),
        (20, 0xffff),
        (w.mask, 8),
    ];
    for (i, v) in first {
        e.set_sw(i, v);
    }
}
pub(crate) fn prepare(e: &mut Engine) {
    interface(e);
    // Two discs hold the voices.
    for (i, name) in ["boy.arc", "girl.arc", "pr.arc", "sp.arc"]
        .into_iter()
        .enumerate()
    {
        if e.p.game == e.p.family && !e.files.replace(Kind::Voice, i, name) {
            e.note(format!("{name} is missing"));
        }
    }
}
pub(crate) fn restore(e: &mut Engine) {
    let own = &mut e.own.doukyuusei2;
    (own.goal, own.petals.on, own.snow.on) = (None, false, false);
}

pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => e.use_font(),
        1 => e.show_number(p).await?,
        2 => return pointer(e, p),
        3 => return animation(e, p).await,
        4 if p.n(0) <= 2 => return e.common_save(p),
        5 => match p.n(0) {
            0 => e.play_music(p.s(1)),
            1 => e.start_fade(Channel::Music, -5000, 1000, true),
            2 => e.start_fade(Channel::Music, -5000, 250, true),
            3 => e.play_effect(p.s(1), 0),
            4 => e.start_fade(Channel::Effect(0), -5000, 250, true),
            _ => return Ok(false),
        },
        6 => match p.n(0) {
            n @ (0 | 2) => {
                e.play_voice(p.s(1), 0);
                if n == 2 {
                    e.wait_sound(Channel::Voice(0)).await?;
                }
            }
            1 => e.stop_sound(Channel::Voice(0)),
            _ => return Ok(false),
        },
        7 => e.data_call(p, 0),
        8 => e.picture_call(p),
        9 => return palette(e, p).await,
        10 => match p.n(0) {
            0 => e.copy_call(p),
            1 => e.masked_call(p, e.mask()),
            2 => e.fill_text(p.corners(1)),
            4 => e.swap_text(p.corners(1)),
            5 => {
                let (from, to) = shared::ways(p);
                e.dissolve_fine(from, to, 255, 10).await?;
            }
            6 => e.compose_call(p, e.mask()),
            _ => return Ok(false),
        },
        11 => e.wait_call(p).await?,
        12 => e.color_pair(p.n(0), true),
        13 => e.exec_at(p.u(0)).await?,
        14 => e.area_call(p),
        15 => e.choice_number(p.n(0)),
        16 => e.time_call(),
        17 => return town(e, p).await,
        18 => return lines(e, p),
        // Every disc is there.
        19 => e.answer_word(1),
        20 => {
            let keys = [Key::Enter, Key::Cancel];
            while !e.any_held(&keys) {
                e.peek().await?;
            }
            while e.any_held(&keys) {
                e.peek().await?;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}
pub(super) fn pointer(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => e.show_cursor(true),
        1 => e.show_cursor(false),
        3 => e.keep_pointer(),
        4 => e.move_pointer(p.i(1), p.i(2)),
        5 => e.use_cursor(p.u(1) * 2, &[500, 500]),
        _ => return Ok(false),
    }
    Ok(true)
}
/// Animations with one number.
pub(super) async fn animation(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => e.load_animation(p.u(1), p.u(1)),
        1 => e.start_animation(p.u(1)),
        2 => e.stop_animation(p.u(1)),
        3 => e.halt_animation(p.u(1)),
        4 => e.wait_animation(p.u(1)).await?,
        5 => e.anim.stop_all(),
        6 => e.anim.halt_all(),
        7 => e.restart_animations(),
        _ => return Ok(false),
    }
    Ok(true)
}
/// The lines that can be read again.
pub(super) fn lines(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => e.clear_log(),
        1 => e.begin_old_line(),
        2 => e.end_old_line(),
        3 => e.answer_word(e.log_count().wrapping_sub(1)),
        4 => e.answer(e.log_place(p.n(1))),
        _ => return Ok(false),
    }
    Ok(true)
}

/// A range of colours in two values, as far as there are any.
pub(super) fn range(p: &Params, i: usize) -> std::ops::Range<usize> {
    let from = p.u(i).min(256);
    from..from + p.u(i + 1).min(256 - from)
}
async fn palette(e: &mut Engine, p: &Params) -> R<bool> {
    let f = e.p.flags;
    if e.is(f.save_palette) {
        e.m.copy(PALETTE, KEPT_PALETTE, 0x400);
    }
    match p.n(0) {
        n @ (1 | 7) => {
            let gray = if n == 1 { 1 } else { 2 };
            if p.len() > gray {
                e.m.fill(PALETTE, OWN * 4, p.n(gray) as u8);
            }
            let ms = if n == 1 { 400 } else { p.n(1) * 50 };
            if n == 7 && p.n(1) == 0xff {
                creep(e).await?;
            } else {
                let to = e.colors_at(PALETTE, 0..OWN);
                e.change_colors(&to, ms).await?;
            }
            e.keep_colors(PALETTE, 0..256);
        }
        2 => {
            let to = e.colors_at(PALETTE, range(p, 1));
            e.change_colors(&to, 400).await?;
            e.keep_colors(PALETTE, 0..256);
        }
        5 => e.show_colors(PALETTE, range(p, 1)),
        6 => {
            let goal = e
                .colors_at(PALETTE, 0..OWN)
                .into_iter()
                .map(|c| c.1)
                .collect();
            (e.own.doukyuusei2.goal, e.own.doukyuusei2.goal_at) = (Some(goal), e.now());
        }
        _ => return Ok(false),
    }
    if e.is(f.load_palette) {
        e.m.copy(KEPT_PALETTE, PALETTE, 0x400);
    }
    Ok(true)
}
/// Move each part of each colour by one. False when all are there.
fn nearer(e: &mut Engine, goal: &[[u8; 3]]) -> bool {
    let mut moved = false;
    for (c, to) in e.gfx.palette.iter_mut().zip(goal) {
        for (v, &to) in c.iter_mut().zip(to) {
            moved |= *v != to;
            *v = if *v < to {
                *v + 1
            } else {
                *v - u8::from(*v > to)
            };
        }
    }
    e.gfx.dirty |= moved;
    moved
}
async fn creep(e: &mut Engine) -> R {
    let goal: Vec<_> = e
        .colors_at(PALETTE, 0..OWN)
        .into_iter()
        .map(|c| c.1)
        .collect();
    let mut at = e.now();
    while nearer(e, &goal) {
        e.pace(&mut at, 20).await?;
    }
    Ok(())
}

async fn town(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        // A walk to a point is not disturbed.
        5 if e.walks() => {}
        n @ (8 | 11) => {
            if n == 8 {
                e.run_people(false).await?;
                e.clear_town();
                e.place_people();
            }
            e.gfx.copy(4, rect(0, 0, 640, 80), 0, (0, 8));
            e.draw_town().await?;
            draw_frame(e);
            if n == 8 && e.m.word(18) == 0xfffe {
                e.wait_up(Key::Cancel).await?;
            }
        }
        10 => {
            e.draw_town().await?;
            draw_frame(e);
        }
        21 => e.hurry_walk(0),
        24 | 25 => return Ok(false),
        _ => return doukyuusei::town(e, p).await,
    }
    Ok(true)
}

/// The boxes with the date, the time, the money and the place.
fn draw_frame(e: &mut Engine) {
    let word = |i: usize| i32::from(e.m.word(i));
    let (month, day, weekday) = (word(7) / 100, word(7) % 100, word(4));
    let (hour, minute) = ((word(19) / 100).min(23), (word(19) % 100).min(59));
    let mut money = word(12);
    let place = i32::from(e.m.flag(2047)).min(6);
    e.gfx.copy(0, rect(0, 8, 640, 80), 4, (0, 0));
    let mut part = |x, y, w, h, to| e.gfx.copy(5, rect(x, y, w, h), 0, to);
    part(0, 80, 88, 80, (8, 8));
    part(92, 80, 88, 80, (544, 8));
    part(if month == 12 { 546 } else { 570 }, 144, 24, 36, (12, 12));
    // The sheet has the first week, then the days of December.
    let i = (if day > 7 { day - 8 } else { day } - 1).clamp(0, 23);
    part(432 + i % 5 * 38, i / 5 * 36, 38, 36, (36, 12));
    let (x, y) = match (day, weekday) {
        // Two holidays, and Sunday.
        (1, _) => (594, 144),
        (23, _) => (608, 144),
        (_, 0) => (608, 180),
        (_, d) => (622, (d.clamp(1, 6) - 1) * 36),
    };
    part(x, y, 14, 36, (78, 12));
    part(if hour >= 12 { 326 } else { 312 }, 132, 14, 32, (12, 51));
    let mut h = if hour > 12 { hour - 12 } else { hour };
    if h >= 10 {
        part(342, 80, 4, 28, (32, 54));
        h -= 10;
    }
    for (n, x) in [(h, 38), (minute / 10, 60), (minute % 10, 76)] {
        part(198 + n * 14, 80, 14, 28, (x, 54));
    }
    if money >= 1000 {
        part(328, 108, 4, 24, (586, 58));
    }
    for i in (0..5).rev() {
        part(
            208 + money % 10 * 12,
            108,
            12,
            24,
            (562 + i * 12 + if i > 1 { 4 } else { 0 }, 56),
        );
        money /= 10;
        if money == 0 {
            break;
        }
    }
    let (x, y) = match place {
        0 => (448, 216),
        6 => (448, 252),
        n => (528, 180 + n * 36),
    };
    part(x, y, 80, 36, (548, 12));
}

/// Put a table of the program into the colours in memory.
fn load_colors(e: &mut Engine, print: u64, to: usize, first: usize, count: usize) {
    if e.own.doukyuusei2.colors.is_none() {
        let program = e.options.program.clone().and_then(|n| e.files.loose(&n));
        e.own.doukyuusei2.colors = Some(program.map(|d| colors::find(&d)).unwrap_or_default());
    }
    let list = e
        .own
        .doukyuusei2
        .colors
        .as_ref()
        .and_then(|c| c.get(&print))
        .cloned();
    match list {
        Some(list) => {
            for (i, [r, g, b]) in list.into_iter().take(count).enumerate() {
                e.m.put(to + (first + i) * 4, &[b, g, r, 0]);
            }
        }
        None => e.note(
            "the program with the colours of the scenes is missing, or it is another edition",
        ),
    }
}
/// Whether two tables have the same colours in a range.
fn same(e: &Engine, shown: &[[u8; 3]], range: std::ops::Range<usize>) -> bool {
    range.into_iter().all(|i| e.m.color(PALETTE, i) == shown[i])
}
/// Go to black unless the picture keeps its colours. Gives whether it did.
async fn leave_colors(e: &mut Engine, shown: Vec<[u8; 3]>, compare: usize, first: usize) -> R {
    e.m.copy(KEPT_PALETTE, PALETTE, OWN * 4);
    if same(e, &shown, compare..OWN) {
        e.answer_word(0);
        return Ok(());
    }
    e.m.fill(PALETTE + first * 4, (OWN - first) * 4, 0);
    let to = e.colors_at(PALETTE, 0..OWN);
    e.change_colors(&to, 400).await?;
    e.keep_colors(PALETTE, 0..256);
    e.answer_word(1);
    Ok(())
}

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    // Some scenes have fewer colours for the interface.
    let low = if e.m.flag(2024) == 1 { 10 } else { 16 };
    let shown = |e: &Engine| e.gfx.palette[..OWN].to_vec();
    let sheet = |table: &[u64]| {
        table
            .get(p.n(1).wrapping_mul(4).wrapping_add(p.n(2)) as usize)
            .copied()
    };
    match no {
        90 => e.own.doukyuusei2.kept = e.m.get(0, 4096).unwrap_or_default().to_vec(),
        91 => {
            let kept = std::mem::take(&mut e.own.doukyuusei2.kept);
            if kept.is_empty() {
                e.note("no variables were put aside");
            } else {
                for r in [0x83a..0x857, 0xef8..0xf1c] {
                    e.m.put(r.start, &kept[r]);
                }
                e.m.set_flag(2030, kept[e.p.layout.flags + 2030]);
            }
            e.own.doukyuusei2.kept = kept;
        }
        92 => {
            e.own.doukyuusei2.snow = Snow {
                on: true,
                at: e.now(),
                ..Snow::default()
            }
        }
        93 | 124 => e.own.doukyuusei2.snow.on = false,
        125 => e.own.doukyuusei2.snow.on = true,
        94 => {
            let r = range(p, 1);
            e.m.copy(
                PALETTE + r.start * 4,
                KEPT_PALETTE + r.start * 4,
                r.len() * 4,
            );
        }
        95 => e.m.copy(KEPT_PALETTE, PALETTE, 0x400),
        96 => load_colors(e, colors::LOW.1, PALETTE, 0, low),
        97 => e.answer_word(e.held(Key::Ctrl).into()),
        99 => e.answer_word(e.held(Key::Enter).into()),
        100 => {
            e.wait_up(Key::Enter).await?;
            e.wait_up(Key::Cancel).await?;
        }
        103 => {
            let ms = if e.held(Key::Shift) { 27 } else { 54 };
            let last = e.own.doukyuusei2.walk_at;
            e.own.doukyuusei2.walk_at = e.keep_pace(last, ms).await?;
        }
        104 => load_colors(e, colors::MIDDLE.1, PALETTE, 16, 48),
        105 | 106 => {
            if no == 105 {
                e.keep_colors(KEPT_PALETTE, 0..OWN);
            }
            e.m.copy(KEPT_PALETTE + low * 4, PALETTE + low * 4, (256 - low) * 4);
        }
        107 => {
            if let Some(d) = e.read_part("FLAG06", 0xf5c, 14) {
                e.m.put(0xf5c, &d);
            }
        }
        108 => e.answer_word(e.held(Key::Cancel).into()),
        109 | 117 => {
            let table = if no == 109 {
                colors::WHOLE.1
            } else {
                colors::PETALS.1
            };
            load_colors(e, table, PALETTE, 0, 256);
            creep(e).await?;
            e.keep_colors(PALETTE, 0..256);
        }
        110 => load_colors(e, colors::TOWN.1[p.u(2) % 4], PALETTE, 16, 172),
        112 | 113 => {
            let table = if no == 112 {
                &colors::BROWN.1
            } else {
                &colors::BRIGHT.1
            };
            match sheet(table) {
                Some(t) => load_colors(e, t, PALETTE, 16, 220),
                None => e.note("there is no such picture of an ending"),
            }
        }
        114 => load_colors(e, colors::LOW_ENDING.1, PALETTE, 0, 16),
        115 => e.m.fill(PALETTE + 64, 220 * 4, 0),
        116 => {
            let mut at = e.now();
            for _ in 0..p.n(1) {
                e.pace(&mut at, 15).await?;
            }
        }
        118 => {
            e.own.doukyuusei2.petals = Petals {
                on: true,
                at: e.now(),
                ..Petals::default()
            }
        }
        119 => e.own.doukyuusei2.petals.on = false,
        120 => {
            let shown = shown(e);
            leave_colors(e, shown, 128, 16).await?;
        }
        122 => {
            e.keep_colors(PALETTE, 0..OWN);
            e.m.copy(KEPT_PALETTE + 64, PALETTE + 64, 112 * 4);
        }
        123 => {
            let shown = shown(e);
            load_colors(e, colors::LOW.1, KEPT_PALETTE, 0, low);
            leave_colors(e, shown, 10, 10).await?;
            if e.m.word(18) == 1 {
                let c = e.text.back;
                e.gfx.fill(0, rect(0, 0, 640, 400), c);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// A choice is not part of the lines that can be read again.
pub(super) fn choice(e: &mut Engine, begins: bool) {
    let flags = e.p.words.flags;
    if begins {
        e.own.choice_flags = e.sw(flags);
        e.turn(e.p.flags.log_on, false);
    } else {
        e.set_sw(flags, e.own.choice_flags.into());
    }
}

/// Colours in the animation files: blue, red, green.
pub(crate) fn file_colors(e: &Engine, at: usize) -> Vec<[u8; 3]> {
    (0..OWN)
        .map(|i| [1, 2, 0].map(|k| e.m.u8(at + i * 3 + k)))
        .collect()
}

pub(crate) fn update(e: &mut Engine) {
    let now = e.now();
    let own = &mut e.own.doukyuusei2;
    if now >= own.goal_at + 15
        && let Some(goal) = own.goal.take()
    {
        own.goal_at = now;
        if nearer(e, &goal) {
            e.own.doukyuusei2.goal = Some(goal);
        }
    }
    if e.own.doukyuusei2.petals.on && now >= e.own.doukyuusei2.petals.at + 25 {
        e.own.doukyuusei2.petals.at = now;
        blow(e);
    }
    if e.own.doukyuusei2.snow.on && now >= e.own.doukyuusei2.snow.at + 25 {
        e.own.doukyuusei2.snow.at = now;
        fall(e);
    }
}

/// Petals fly down to the left in front of the sky.
#[derive(Default)]
struct Petals {
    on: bool,
    at: u64,
    count: u32,
    list: Vec<Petal>,
}
struct Petal {
    size: i32,
    slow: u32,
    rest: u32,
    x: i32,
    y: i32,
    /// The rarer of the two turns, and its picture.
    other: bool,
    frame: i32,
}

/// The window that the petals fly through, and the colours of the sky.
const SKY: (i32, i32, i32, i32) = (96, 60, 448, 280);
const SKY_COLORS: u32 = 155;

/// The part of a petal that is inside the window.
fn petal_at(x: i32, y: i32) -> Option<Rect> {
    let cut = (-x).max(0);
    let r = rect(x + cut, y, 16 - cut, (SKY.3 - y).min(16));
    (r.w > 0 && r.h > 0 && r.x < SKY.2).then_some(r)
}
fn blow(e: &mut Engine) {
    let mut p = std::mem::take(&mut e.own.doukyuusei2.petals);
    if p.count.is_multiple_of(16) && p.list.len() < 30 {
        let slow = e.random(3);
        p.list.push(Petal {
            size: if slow != 1 && e.random(2) == 1 {
                1
            } else {
                slow as i32
            },
            slow,
            rest: 0,
            x: e.random(34) as i32 * 16,
            y: 0,
            other: false,
            frame: 9,
        });
    }
    p.count += 1;
    let (left, top) = (SKY.0, SKY.1);
    p.list.retain_mut(|p| {
        if let Some(r) = petal_at(p.x, p.y) {
            let r = rect(r.x + left, r.y + top, r.w, r.h);
            e.gfx.copy_behind(2, r, 0, (r.x, r.y), SKY_COLORS);
        }
        if p.rest == 0 {
            (p.x, p.y, p.rest) = (p.x - 1, p.y + 1, p.slow);
            p.frame += 1;
            if p.frame >= if p.other { 6 } else { 10 } {
                (p.frame, p.other) = (0, e.random(3) == 0);
            }
        } else {
            p.rest -= 1;
        }
        if p.x <= -16 || p.y >= SKY.3 {
            return false;
        }
        if let Some(r) = petal_at(p.x, p.y) {
            let col = p.size + if p.other { 0 } else { 3 };
            let from = rect(col * 16, p.frame * 16, r.w, r.h);
            e.gfx
                .copy_behind(3, from, 0, (r.x + left, r.y + top), SKY_COLORS);
        }
        true
    });
    p.on = true;
    e.own.doukyuusei2.petals = p;
}

#[derive(Default)]
struct Snow {
    on: bool,
    at: u64,
    count: u32,
    list: Vec<Option<Flake>>,
}
#[derive(Clone, Copy)]
struct Flake {
    size: i32,
    speed: u32,
    /// It falls behind people.
    behind: bool,
    x: i32,
    y: i32,
    left: bool,
    /// Steps until it turns, and those that it has made.
    turn: u32,
    age: u32,
}

/// Colours behind which the snow falls, and those that only the near flakes
/// go over.
const FAR_COLORS: u32 = 109;
const NEAR_COLORS: u32 = 9;

fn new_flake(e: &mut Engine, i: usize) -> Flake {
    let speed = e.random(3);
    let (size, behind) = match (speed, e.random(2) == 1) {
        (0, true) => (1, true),
        (1, behind) => (1, behind),
        (2, true) => (1, false),
        (2, false) => (2, true),
        _ => (0, false),
    };
    // One in each of ten columns, a little further along each time.
    let column = (i % 25 % 10) as i32;
    let first = [[8, 40], [24, 56]][i / 10 % 2][column as usize % 2];
    Flake {
        size,
        speed,
        behind,
        x: column * 64 + first,
        y: -7,
        left: true,
        turn: 4,
        age: 0,
    }
}
fn fall(e: &mut Engine) {
    let mut s = std::mem::take(&mut e.own.doukyuusei2.snow);
    s.list.resize(200, None);
    if s.count.is_multiple_of(32)
        && let Some(i) = s.list.iter().position(Option::is_none)
    {
        s.list[i] = Some(new_flake(e, i));
    }
    s.count += 1;
    for slot in &mut s.list {
        let Some(f) = slot else { continue };
        let r = rect(f.x, f.y, 8, 8);
        for to in [0, 2] {
            e.gfx.copy_behind(1, r, to, (f.x, f.y), FAR_COLORS);
        }
        let above = if f.behind { FAR_COLORS } else { NEAR_COLORS };
        for to in [0, 2] {
            e.gfx
                .copy_behind(3, rect(f.size * 8, 0, 8, 8), to, (f.x, f.y), above);
        }
        // Large ones move in two steps of three, small ones in one.
        let moves = match f.speed {
            0 => f.age % 3 < 2,
            1 => f.age % 2 == 0,
            _ => f.age % 3 == 0,
        };
        f.age += 1;
        if !moves {
            continue;
        }
        if f.y >= 400 {
            *slot = None;
            continue;
        }
        if f.turn == 0 {
            f.left = !f.left;
            f.turn = if f.left { 8 } else { 12 };
        } else {
            f.turn -= 1;
        }
        (f.x, f.y) = (f.x + if f.left { -1 } else { 1 }, f.y + 1);
    }
    s.on = true;
    e.own.doukyuusei2.snow = s;
}
