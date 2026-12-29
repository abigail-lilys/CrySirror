//! 同級生, the edition of 1999 for Windows.

use super::shared;
use crate::anim::Drawn;
use crate::audio::Channel;
use crate::engine::{Engine, Key, Param, Params, R};
use crate::files::Kind;
use crate::gfx::{Rect, rect};
use crate::memory::DATA;
use crate::save::file;

const ALL: Rect = rect(0, 0, 640, 480);
/// The surface with the frames of the text and the bars.
const PARTS: usize = 7;
/// Where that surface has the bar with the date.
const BAR: i32 = 106;

#[derive(Default)]
pub(crate) struct Doukyuusei {
    /// The text box is drawn again when an animation goes over it.
    box_stays: bool,
}

pub(crate) fn prepare(e: &mut Engine) {
    let w = e.p.words;
    for (i, v) in [(w.flags, 0xf), (w.front, 0x7fff), (w.weight, 1)] {
        e.set_sw(i, v);
    }
    e.own.town.later = true;
    // Some scenes ask for a map before one is loaded. An empty one is there.
    e.m.put(DATA + 0x3e000, &[0; 4]);
    e.m.put(DATA + 0x34000, &[2, 0, 0xff]);
    e.set_volume(Channel::Music, -1500);
    e.set_volume(Channel::Effect(0), -1500);
    e.set_volume(Channel::Voice(0), -500);
}

pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => e.use_font(),
        1 => e.show_number(p).await?,
        2 => match p.n(0) {
            0 => e.show_cursor(true),
            1 => e.show_cursor(false),
            2 => e.keep_pointer(),
            3 => e.move_pointer(p.i(1), p.i(2)),
            4 => e.use_cursor(p.u(1) * 2, &[500, 500]),
            _ => return Ok(false),
        },
        3 => return animation(e, p).await,
        4 => return save(e, p),
        5 => return sound(e, p).await,
        6 => return voice(e, p),
        7 => e.data_call(p, 0),
        8 => e.picture_call(p),
        9 => match p.n(0) {
            0 => shared::hide(e, p),
            1 => shared::fade(e, p, 1000).await?,
            _ => return Ok(false),
        },
        10 => return pictures(e, p).await,
        // The original was busy for longer than the one unit it waits.
        11 if p.list == [Param::Number(1)] => {
            let longer = Params {
                list: vec![Param::Number(20)],
                ..Params::default()
            };
            e.wait_call(&longer).await?;
        }
        11 => e.wait_call(p).await?,
        12 => (e.text.back, e.text.front) = (p.n(0), p.n(1)),
        13 => e.exec_at(p.u(0)).await?,
        14 => e.area_call(p),
        15 => e.choice_number(p.n(0)),
        16 => e.time_call(),
        17 => {
            let done = town(e, p).await?;
            if matches!(p.n(0), 8 | 10 | 11) {
                e.gfx.copy(0, rect(0, 448, 640, 32), PARTS, (0, 1248));
                e.gfx.copy(PARTS, rect(0, BAR, 640, 32), 0, (0, 448));
            }
            return Ok(done);
        }
        18 => e.key_call(p),
        19 => match p.n(0) {
            0 => e.clear_log(),
            1 => e.begin_line(),
            2 => e.end_line(),
            3 => e.answer(e.log_count()),
            4 => e.answer(e.log_place(p.n(1))),
            _ => return Ok(false),
        },
        24 => {
            e.turn(e.p.flags.measure, true);
            e.m.set_long(11, 0);
            e.exec_at(p.u(0)).await?;
            e.turn(e.p.flags.measure, false);
        }
        25 => match p.n(0) {
            0 => e.own.doukyuusei.box_stays = true,
            1 | 3 => e.own.doukyuusei.box_stays = false,
            _ => return Ok(false),
        },
        255 => {}
        _ => return Ok(false),
    }
    Ok(true)
}

async fn animation(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        9 => {
            for i in 0..10 {
                e.halt_animation(p.u(1).min(9) * 10 + i);
            }
        }
        10 | 13 => {
            if let Some(i) = shared::stream(e, p, 1) {
                e.wait_animation(i).await?;
            }
        }
        11 => e.pause_animations(0..100).await?,
        12 => e.anim.go_on(0..100),
        _ => return shared::animation(e, p).await,
    }
    Ok(true)
}

/// Flags of the memories. They last beyond one game.
const MEMORIES: std::ops::Range<usize> = 2001..3500;

fn kept_flags(e: &Engine) -> Option<Vec<u8>> {
    let l = e.p.layout;
    let d = e.read_save(&file(0))?;
    d.get(l.flags..l.flags + l.flag_count).map(<[u8]>::to_vec)
}
fn load_memories(e: &mut Engine) {
    let Some(kept) = kept_flags(e) else { return };
    for i in MEMORIES {
        if kept[i] != 0 && e.m.flag(i) == 0 || kept[i] > 5 {
            e.m.set_flag(i, kept[i]);
        }
    }
    for i in [1896, 1897] {
        e.m.set_flag(i, kept[i]);
    }
}
/// Change the flags of the common save.
fn change_kept(e: &Engine, change: impl Fn(usize, u8, u8) -> u8) {
    let l = e.p.layout;
    let mut kept = kept_flags(e).unwrap_or_else(|| vec![0; l.flag_count]);
    for (i, k) in kept.iter_mut().enumerate() {
        *k = change(i, *k, e.m.flag(i));
    }
    e.write_part(&file(0), l.flags, &kept);
}
fn save(e: &mut Engine, p: &Params) -> R<bool> {
    let name = file(p.or(1, 0));
    // The words from the twelfth on belong to no single script.
    let (at, size) = (e.p.layout.system_longs + 44, 800);
    match p.n(0) {
        0 | 1 => return e.common_save(p),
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
        5 => {
            let d = e.m.get(at, size).map(<[u8]>::to_vec).unwrap_or_default();
            e.write_part(&name, at, &d);
        }
        6 => (0..e.p.layout.flag_count).for_each(|i| {
            e.m.set_flag(i, 0);
        }),
        7 => e.load_words(&name, p.s(2)),
        8 => load_memories(e),
        9 => change_kept(e, |i, old, new| {
            if MEMORIES.contains(&i) && new != 0 {
                new
            } else {
                old
            }
        }),
        10 => e.save_flags(&name),
        _ => return Ok(false),
    }
    Ok(true)
}

async fn sound(e: &mut Engine, p: &Params) -> R<bool> {
    let channel = |e: &Engine, i: u32| {
        if i > 2 {
            e.note(format!("there is no sound channel {i}"));
        }
        Channel::Effect(i.min(2) as usize)
    };
    match p.n(0) {
        0 => e.play_music(p.s(1)),
        1 => e.start_fade(Channel::Music, -5000, 2000, true),
        2 => e.stop_sound(Channel::Music),
        3 | 7 => {
            let c = channel(e, p.n(2));
            e.play(c, Kind::Effect, p.s(1), false);
            if p.n(0) == 7 {
                shared::hear(e, c).await?;
            }
        }
        4 => match p.u(1) {
            i @ 0..=2 => e.stop_sound(Channel::Effect(i)),
            _ => (0..3).for_each(|i| e.stop_sound(Channel::Effect(i))),
        },
        5 => {
            let c = channel(e, p.n(1));
            e.start_fade(c, -5000, 3000, true);
        }
        _ => return Ok(false),
    }
    Ok(true)
}
fn voice(e: &mut Engine, p: &Params) -> R<bool> {
    let all = [Channel::Voice(0), Channel::Voice(1)];
    match p.n(0) {
        0 => {
            // The voices are sorted into three archives by their names.
            let archive = match p.s(1).first().map_or(0, u8::to_ascii_uppercase) {
                ..b'L' => "BSIDE.ARC",
                b'L'..b'S' => "LSIDE.ARC",
                _ => "SSIDE.ARC",
            };
            let same = |e: &Engine| {
                e.files
                    .archives(Kind::Voice)
                    .first()
                    .is_some_and(|a| a.name.eq_ignore_ascii_case(archive))
            };
            if !same(e) {
                all.into_iter().for_each(|c| e.stop_sound(c));
                e.files.replace(Kind::Voice, 0, archive);
            }
            e.play_voice(p.s(1), p.u(2).min(1));
        }
        1 => e.stop_sound(all[p.u(1).min(1)]),
        3 => e.answer(e.playing(all[0]).into()),
        _ => return Ok(false),
    }
    Ok(true)
}

async fn pictures(e: &mut Engine, p: &Params) -> R<bool> {
    let mask = e.mask();
    match p.n(0) {
        0 => e.copy_call(p),
        1 => e.masked_call(p, mask),
        2 => e.fill_text(p.corners(1)),
        3 => e.swap_call(p),
        4 => e.swap_text(p.corners(1)),
        5 | 9 => {
            let (from, to) = shared::ways(p);
            let mask = (p.n(0) == 9).then_some(mask);
            e.dissolve(from, to, mask, 30, false).await?;
        }
        6 => e.compose_call(p, mask),
        11 => {
            let i = e.target();
            e.gfx.blend_fill(i, p.corners(1), 0, 127);
        }
        14 => {
            // One picture over another one that is there already.
            let rate = (p.n(12) / 2048).clamp(1, 254);
            let (from, r) = (p.u(5), p.corners(1));
            if p.at(6) != p.at(9) || p.n(8) != p.n(11) {
                e.gfx
                    .copy(p.u(8), rect(p.i(6), p.i(7), r.w, r.h), p.u(11), p.at(9));
            }
            e.gfx.blend(from, r, p.u(11), p.at(9), rate);
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// The calls of the town.
pub(super) async fn town(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        0 => e.load_town()?,
        1 => e.enter_town(p.u(1), p.u(2), p.n(3)),
        2 => e.clear_town(),
        4 => e.load_people(),
        5 => e.set_person_script(p.u(1), p.n(2) as u8),
        6 => e.place_people(),
        7 => e.set_person_state(p.u(1), p.n(2) as u8),
        8 => e.run_people(true).await?,
        9 => e.run_people(false).await?,
        10 | 11 => e.draw_town().await?,
        12 => e.listen_places(p.n(1)),
        13 => e.ask_place(),
        14 => e.move_person(p.u(1), p.n(2)),
        15 => e.walk_to(p.u(1), p.i(2), p.i(3)),
        16 => e.end_walk(),
        17 => e.answer_word(if e.walks() { 0xffff } else { 0 }),
        20 => e.follow_person(p.u(1), p.n(2)),
        22 => e.turn_person(p.u(1), p.n(2)),
        24 => e.town_colors(p.s(1), p.n(2) == 1),
        25 => e.town_picture(p.s(1), p.u(2), p.u(3), p.n(4)),
        _ => return Ok(false),
    }
    Ok(true)
}

/// Draw the part of the text box that an animation has gone over.
pub(crate) fn after_animation(e: &mut Engine, d: Drawn) {
    if !e.own.doukyuusei.box_stays || e.m.flag(4046) == 0 {
        return;
    }
    // Without its first rows the box is smaller.
    let cut = if e.m.flag(4084) != 0 { 32 } else { 0 };
    let (top, from) = (360 + cut, BAR + cut);
    let y = d.area.y.max(top);
    let h = (d.area.y + d.area.h).min(360 + BAR) - y;
    if h > 0 {
        let r = rect(d.area.x, y, d.area.w, h);
        e.gfx.blend_fill(0, r, 0, 127);
        let mask = e.mask();
        e.gfx
            .copy_masked(PARTS, rect(r.x, from + y - top, r.w, h), 0, (r.x, y), mask);
    }
}

/// Move something by eight rows at a time. What it hides is kept on the
/// surface of the parts and comes back behind it.
struct Slide {
    /// The thing and the place for what it hides, on the surface of the parts.
    thing: i32,
    hidden: i32,
    /// Its size, and its place on the screen.
    size: (i32, i32),
    at: (i32, i32),
    /// Rows per step.
    by: i32,
    /// Draw it with holes.
    holes: bool,
}
async fn slide(e: &mut Engine, s: Slide, steps: i32) -> R {
    let ((w, h), (x, mut y)) = (s.size, s.at);
    let spare = if s.holes { 1246 } else { 1216 };
    let thing = e.gfx.surface(PARTS).clone();
    let (rest, up) = (h - 8, s.by < 0);
    let mask = e.gfx.depth.color(e.mask()) & 0xff_ffff;
    let mut at = e.now();
    for _ in 0..steps {
        // The rows that the thing leaves come back.
        let (left, back) = if up { (rest, y + h) } else { (0, y - 8) };
        e.gfx
            .copy(PARTS, rect(0, s.hidden + left, w, 8), 0, (x, back));
        // Those that it covers now are kept.
        let (old, new) = if up { (0, 0) } else { (8, rest) };
        e.gfx.copy(
            PARTS,
            rect(0, s.hidden + old, w, rest),
            PARTS,
            (0, spare + if up { 8 } else { 0 }),
        );
        e.gfx
            .copy(0, rect(x, y + new, w, 8), PARTS, (0, spare + new));
        e.gfx
            .copy(PARTS, rect(0, spare, w, h), PARTS, (0, s.hidden));
        let kept = e.gfx.surface(PARTS).clone();
        let screen = e.gfx.surface(0);
        for dy in 0..h {
            for dx in 0..w {
                let c = thing.at(dx, s.thing + dy);
                let hole = s.holes && c & 0xff_ffff == mask;
                screen.set(
                    x + dx,
                    y + dy,
                    if hole { kept.at(dx, s.hidden + dy) } else { c },
                );
            }
        }
        e.gfx.dirty = true;
        e.pace(&mut at, 16).await?;
        y += s.by;
    }
    Ok(())
}

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    let (heap, common) = (e.p.layout.heap, file(0));
    let bar = |y, by| Slide {
        thing: BAR,
        hidden: 1248,
        size: (640, 32),
        at: (0, y),
        by,
        holes: false,
    };
    let sign = |y, by| Slide {
        thing: 1212,
        hidden: 1178,
        size: (144, 34),
        at: (248, y),
        by,
        holes: true,
    };
    match no {
        5 => {
            let to = usize::from(e.m.word(2));
            for i in 0..p.u(1) {
                let v = e.m.flag(p.u(i + 2));
                if !e.m.set_flag(to + i, v) {
                    e.note(format!("there is no flag {}", to + i));
                    break;
                }
            }
        }
        6 => {
            e.resume(&file(p.n(1)))?;
            load_memories(e);
        }
        7 => e.answer_word(e.held(Key::Ctrl).into()),
        11 => slide(e, bar(440, -8), 11).await?,
        12 => slide(e, bar(368, 8), 11).await?,
        13 => slide(e, sign(430, -8), 5).await?,
        14 => slide(e, sign(406, 8), 5).await?,
        16 => {
            let mut at = e.now();
            for y in (0..=480).rev().step_by(4) {
                e.gfx.copy(9, rect(0, y, 640, 480), 0, (0, 0));
                e.pace(&mut at, 16).await?;
            }
        }
        17 => {
            let name = e.m.text(heap);
            let same = (1..p.len()).any(|i| p.s(i) == name);
            e.answer(same.into());
        }
        18 => {
            let d = e.m.get(heap, 20).map(<[u8]>::to_vec).unwrap_or_default();
            e.write_part(&common, heap, &d);
        }
        400 => {
            if let Some(d) = e.read_part(&common, heap, 20) {
                e.m.put(heap, &d);
            }
        }
        // Whether the input method is open.
        21 | 25 => e.answer(0),
        19 | 20 | 22 | 500 => {}
        69 => e.answer(e.held(Key::Backspace).into()),
        70 => {
            let (before, now) = (e.m.long(4) != 0, e.held(Key::Backspace));
            e.m.set_long(20, (now && !before).into());
            if now != before {
                e.m.set_long(4, if now { u32::MAX } else { 0 });
            }
        }
        100 => {
            const WHOLE: [usize; 6] = [1721, 1789, 1834, 1859, 1860, 1863];
            change_kept(e, |i, old, new| match i {
                i if WHOLE.contains(&i) && new != 0 => new,
                0..1900 => old | new,
                _ => old,
            });
        }
        200 | 201 => train(e, no == 200).await?,
        300 => {}
        301 => {
            e.note("a film was left out");
        }
        501 => e.m.set_long(25, 0),
        600 => {
            let end = e.now() + u64::from(p.n(1));
            while e.now() < end && !(e.m.flag(4047) != 0 && e.held(Key::Cancel)) {
                e.peek().await?;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// A long picture of a train goes by in front of another one.
async fn train(e: &mut Engine, comes: bool) -> R {
    const TRAIN: usize = 11;
    let mask = e.mask();
    let ways: Vec<i32> = if comes {
        e.show_picture(b"Y04BTR.G16", TRAIN);
        (-632..=2080).step_by(8).collect()
    } else {
        (2088..2672).step_by(8).collect()
    };
    let mut at = e.now();
    for x in ways {
        e.gfx.copy(2, ALL, 0, (0, 0));
        e.gfx.copy_masked(
            TRAIN,
            rect(x.max(0), 0, 640, 480),
            0,
            ((-x).max(0), 0),
            mask,
        );
        e.pace(&mut at, 30).await?;
    }
    if !comes {
        e.gfx.copy(2, ALL, 0, (0, 0));
    }
    Ok(())
}

pub(crate) async fn draw(e: &mut Engine, text: &[u8]) -> R {
    if !e.is(e.p.flags.measure) {
        return e.draw_text(text).await;
    }
    e.m.set_long(11, e.m.long(11) + shared::width(e, text));
    Ok(())
}
