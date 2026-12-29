//! 下級生, the edition for Windows 95.

use super::doukyuusei2::{animation, lines, pointer, range};
use super::{doukyuusei, shared};
use crate::anim::Drawn;
use crate::audio::Channel;
use crate::engine::{Engine, Key, Params, R};
use crate::gfx::{Rect, mix, pack, rect};
use crate::memory::{KEPT_PALETTE, PALETTE};
use crate::save::file;

const VIEW: Rect = rect(0, 0, 640, 400);
const OWN: usize = 236;
/// Bytes of the name of the player on the heap.
const NAME: (usize, usize) = (2880, 32);

pub(crate) struct Kakyuusei {
    /// The first colours, as they were put aside.
    low: [u8; 64],
    ride: Option<Ride>,
    /// Since when a time is measured, or how long to wait.
    ticks: u64,
    clock: u64,
}

impl Default for Kakyuusei {
    fn default() -> Self {
        Self {
            low: [0; 64],
            ride: None,
            ticks: 0,
            clock: 0,
        }
    }
}

pub(crate) fn prepare(e: &mut Engine) {
    super::doukyuusei2::interface(e);
}
pub(crate) fn restore(e: &mut Engine) {
    e.own.kakyuusei.ride = None;
    e.anim.frame_ms = e.p.frame_ms;
}

pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => e.use_font(),
        1 => e.show_number(p).await?,
        2 => return pointer(e, p),
        3 => match p.n(0) {
            7 => e.reload_animations(),
            8 => e.wait_animations().await?,
            _ => return animation(e, p).await,
        },
        4 => return save(e, p),
        5 => match p.n(0) {
            0 => e.play_music(p.s(1)),
            1 => e.start_fade(Channel::Music, -5000, 250, true),
            2 => e.start_fade(Channel::Music, -5000, 3000, true),
            3 => e.play_effect(p.s(1), p.u(2).min(2)),
            4 => e.start_fade(Channel::Effect(p.u(1).min(2)), -5000, 3000, true),
            5 => e.stop_sound(Channel::Effect(p.u(1).min(2))),
            _ => return Ok(false),
        },
        6 => match p.n(0) {
            0 => {
                if e.is(e.p.flags.voice) {
                    e.play_voice(p.s(1), 0);
                }
            }
            1 => e.stop_sound(Channel::Voice(0)),
            2 => e.answer_word(e.playing(Channel::Voice(0)).into()),
            _ => return Ok(false),
        },
        7 => e.data_call(p, 0),
        8 => {
            let to = e.target();
            if to < 2 {
                e.anim.halt_all();
            }
            e.show_picture(p.s(0), to);
        }
        9 => return palette(e, p).await,
        10 => {
            let (from, to) = shared::ways(p);
            match p.n(0) {
                0 => e.copy_call(p),
                1 => e.masked_call(p, e.mask()),
                2 => e.fill_text(p.corners(1)),
                5 => e.dissolve(from, to, Some(0), 30, false).await?,
                7 => e.dissolve_fine(from, to, 0, 30).await?,
                _ => return Ok(false),
            }
        }
        11 if !p.is_empty() && p.n(0) == 0 => e.peek().await?,
        11 => e.wait_call(p).await?,
        12 => e.color_pair(p.n(0), true),
        13 => e.exec_at(p.u(0)).await?,
        14 => e.area_call(p),
        15 => e.choice_number(p.n(0)),
        16 => e.time_call(),
        17 => return town(e, p).await,
        18 => return lines(e, p),
        _ => return Ok(false),
    }
    Ok(true)
}

fn load_name(e: &mut Engine) {
    let at = e.p.layout.heap + NAME.0;
    if let Some(d) = e.read_part("FLAG08", at, NAME.1) {
        e.m.put(at, &d);
    }
}
fn save(e: &mut Engine, p: &Params) -> R<bool> {
    let name = file(p.n(1));
    match p.n(0) {
        0 => {
            e.resume(&name)?;
            if e.read_save("FLAG08").is_some() {
                load_name(e);
            }
        }
        1 | 2 => return e.common_save(p),
        3 => {
            let l = e.p.layout;
            let mut data = e.save_or_empty(&name);
            data.resize(l.size.max(data.len()), 0);
            for i in (0..l.flag_count).filter(|&i| e.m.flag(i) != 0) {
                data[l.flags + i] = e.m.flag(i);
            }
            // The system longs from the 61st on.
            let r = l.system_longs + 240..l.system_longs + 440;
            data[r.clone()].copy_from_slice(&e.m.raw[r]);
            e.write_save(&name, &data);
        }
        4 => e.load_words(&name, p.s(2)),
        _ => return Ok(false),
    }
    Ok(true)
}

async fn change(e: &mut Engine, ms: u32) -> R {
    let to = e.colors_at(PALETTE, 0..OWN);
    e.change_colors(&to, ms).await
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
            change(e, if n == 1 { 1000 } else { p.n(1) * 50 }).await?;
            e.keep_colors(PALETTE, 0..256);
        }
        5 => e.show_colors(PALETTE, range(p, 1)),
        _ => return Ok(false),
    }
    if e.is(f.load_palette) {
        e.m.copy(KEPT_PALETTE, PALETTE, 0x400);
    }
    Ok(true)
}

async fn town(e: &mut Engine, p: &Params) -> R<bool> {
    match p.n(0) {
        n @ (8 | 10 | 11) => {
            if n == 8 {
                e.run_people(false).await?;
                e.clear_town();
                e.place_people();
            }
            e.draw_town().await?;
            // The boxes with the date and the time.
            for (x, from) in [(16, 0), (504, 120)] {
                e.gfx.copy(0, rect(x, 16, 120, 128), 8, (from, 0));
                e.gfx
                    .copy_masked(8, rect(from, 256, 120, 128), 0, (x, 16), 0);
            }
        }
        21 => e.hurry_walk(p.u(1)),
        22 | 24 | 25 => return Ok(false),
        _ => return doukyuusei::town(e, p).await,
    }
    Ok(true)
}

/// The text box and the window with the items lie above animations. Behind
/// them a clean copy of the picture is kept.
pub(crate) fn after_animation(e: &mut Engine, d: Drawn) {
    let within = |r: Rect| {
        let (x, y) = (d.area.x.max(r.x), d.area.y.max(r.y));
        let right = (d.area.x + d.area.w).min(r.x + r.w);
        let bottom = (d.area.y + d.area.h).min(r.y + r.h);
        rect(x, y, right - x, bottom - y)
    };
    let hidden = e.m.flag(2829) != 0;
    if d.composed || d.filled {
        return;
    }
    let (r, surface, clean, frame, shown) = if d.masked {
        if e.m.flag(3020) != 1 {
            return;
        }
        (
            within(rect(152, 128, 336, 144)),
            8,
            (240 - 152, -128),
            288,
            !hidden,
        )
    } else {
        (
            within(rect(16, 280, 608, 120)),
            7,
            (-16, -280),
            120,
            !hidden && e.m.flag(2808) == 1,
        )
    };
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let (x, y) = (r.x + clean.0, r.y + clean.1);
    e.gfx.copy(0, r, surface, (x, y));
    if shown {
        e.gfx
            .copy_masked(surface, rect(x, y + frame, r.w, r.h), 0, (r.x, r.y), 0);
    }
}

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    let name = e.p.layout.heap + NAME.0;
    match no {
        94 => {
            let r = range(p, 1);
            e.m.copy(
                PALETTE + r.start * 4,
                KEPT_PALETTE + r.start * 4,
                r.len() * 4,
            );
        }
        95 => e.m.copy(KEPT_PALETTE, PALETTE, 0x400),
        96 => {
            let low = e.own.kakyuusei.low;
            e.m.put(PALETTE, &low);
        }
        97 => e.answer_word(e.held(Key::Ctrl).into()),
        99 | 144 => e.answer_word(e.held(Key::Enter).into()),
        100 => {
            e.wait_up(Key::Enter).await?;
            e.wait_up(Key::Cancel).await?;
        }
        101 => e.own.kakyuusei.ticks = e.now(),
        102 => {
            let since = e.now().saturating_sub(e.own.kakyuusei.ticks);
            e.own.kakyuusei.ticks = 800u64.saturating_sub(since) / 200;
        }
        139 => {
            let ms = e.own.kakyuusei.ticks.min(20_000);
            if ms > 0 {
                e.delay(ms).await?;
            }
        }
        103 => {
            let mut at = e.now();
            for _ in 0..2 {
                e.peek().await?;
                if e.held(Key::Shift) {
                    break;
                }
                e.pace(&mut at, 30).await?;
            }
        }
        // Brown, for what is read again, and back.
        105 => {
            e.keep_colors(KEPT_PALETTE, 0..OWN);
            for i in 16..256 {
                let sum: u32 =
                    e.m.color(KEPT_PALETTE, i)
                        .iter()
                        .map(|&c| u32::from(c))
                        .sum();
                let by = |k: u32| (sum * k / 300).min(255) as u8;
                e.m.put(PALETTE + i * 4, &[by(100), by(102), by(120)]);
            }
            change(e, 1000).await?;
        }
        106 => {
            e.m.copy(KEPT_PALETTE + 64, PALETTE + 64, 240 * 4);
            change(e, 1000).await?;
        }
        107 => load_name(e),
        133 => {
            let d =
                e.m.get(name, NAME.1)
                    .map(<[u8]>::to_vec)
                    .unwrap_or_default();
            e.write_part("FLAG08", name, &d);
        }
        111 => {
            let flags = e.sw(e.p.words.number);
            let half = flags & 0x100 != 0;
            let text = e.digits(p.n(1), usize::from(flags & 0xff), half);
            e.push_log(if half { 2 } else { 1 });
            text.into_iter().for_each(|b| e.push_log(b));
            e.push_log(0);
        }
        127 => scroll(e, p).await?,
        128 => quake(e, p.n(1), p.n(2)).await?,
        129 => {
            // The original was slower while the picture turned.
            e.anim.frame_ms = 50;
            e.own.kakyuusei.ride = Some(Ride {
                y: 234,
                speed: 1,
                text: true,
                ..Ride::default()
            });
            e.gfx.copy(4, rect(143, 0, 345, 400), 0, (143, 0));
        }
        130 => restore(e),
        131 => {
            e.keep_colors(KEPT_PALETTE, 0..OWN);
            let low = e.m.get(KEPT_PALETTE, 64).unwrap_or_default();
            e.own.kakyuusei.low.copy_from_slice(low);
        }
        136 => {
            let part = p.n(6).min(100);
            for i in p.u(1).min(256)..(p.u(2) + 1).min(256) {
                let old = e.m.color(KEPT_PALETTE, i);
                let new: [u8; 3] = std::array::from_fn(|k| {
                    let to = p.n(3 + k).min(255);
                    ((u32::from(old[k]) * part + (100 - part) * to) / 100) as u8
                });
                e.m.put(KEPT_PALETTE + i * 4, &[new[2], new[1], new[0]]);
            }
        }
        137 => e.delay(p.n(1).into()).await?,
        138 => credits(e).await?,
        140 => e.answer_word(e.playing(Channel::Music).into()),
        141 => e.own.kakyuusei.clock = e.now(),
        142 => {
            let s = (e.now() - e.own.kakyuusei.clock) / 1000;
            let (m, s) = if s >= 6000 {
                (99, 59)
            } else {
                (s / 60, s % 60)
            };
            for (i, v) in [m / 10, m % 10, s / 10, s % 10].into_iter().enumerate() {
                e.m.set_flag(18 + i, v as u8);
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// The picture on surface 9 is larger than the screen. It moves by itself, or
/// with the arrow keys.
async fn scroll(e: &mut Engine, p: &Params) -> R {
    let far = ((p.i(3) - 640).max(0), (p.i(4) - 400).max(0));
    let how = p.n(5);
    let mut at = e.now();
    let show = |e: &mut Engine, (x, y): (i32, i32)| e.gfx.copy(9, rect(x, y, 640, 400), 0, (0, 0));
    /// Places between two corners, two columns (or rows) apart.
    fn way(from: (i32, i32), to: (i32, i32)) -> impl Iterator<Item = (i32, i32)> {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let long = if dx != 0 { dx.abs() } else { dy.abs() };
        let steps = (long + 1) / 2;
        (1..=steps).map(move |i| {
            let done = (i * 2).min(long);
            (from.0 + dx * done / long, from.1 + dy * done / long)
        })
    }
    if how == 0 {
        show(e, (0, 0));
        return Ok(());
    }
    if how & 8 == 0 {
        let to = (
            if how & 2 != 0 { far.0 } else { 0 },
            if how & 4 != 0 { far.1 } else { 0 },
        );
        for at_corner in [false, true] {
            let steps: Vec<_> = if at_corner {
                way(to, (0, 0)).collect()
            } else {
                way((0, 0), to).collect()
            };
            for place in steps {
                show(e, place);
                e.pace(&mut at, 30).await?;
            }
            if !at_corner {
                e.pace(&mut at, 250).await?;
            }
        }
        return Ok(());
    }
    let (mut x, mut y) = (0, 0);
    while !e.held(Key::Enter) {
        let on = |k: Key| i32::from(e.held(k)) * 4;
        x = (x + on(Key::Right) - on(Key::Left)).clamp(0, far.0);
        y = (y + on(Key::Down) - on(Key::Up)).clamp(0, far.1);
        show(e, (x, y));
        e.pace(&mut at, 30).await?;
    }
    e.wait_up(Key::Enter).await?;
    at = e.now();
    for place in way((x, y), (0, 0)) {
        show(e, place);
        e.pace(&mut at, 30).await?;
    }
    Ok(())
}

async fn quake(e: &mut Engine, times: u32, how: u32) -> R {
    let size = (how >> 4 & 15) as i32 + 1;
    let size = if size > 9 { size * 2 } else { size };
    let ms = u64::from((times >> 4 & 15) + 1).min(4) * 30;
    let mut at = e.now();
    for i in 0..times & 15 {
        let by = if i & 1 != 0 { -size } else { size };
        e.gfx.shift = (
            if how & 1 != 0 { by } else { 0 },
            if how & 2 != 0 { by } else { 0 },
        );
        e.gfx.dirty = true;
        e.pace(&mut at, ms).await?;
    }
    e.gfx.shift = (0, 0);
    e.gfx.dirty = true;
    e.pace(&mut at, ms).await
}

/// A ride in the amusement park: the ground turns behind both sides.
#[derive(Default)]
struct Ride {
    at: u64,
    y: i32,
    speed: i32,
    text: bool,
    /// The key that was down.
    key: Option<Key>,
}
const FASTEST: i32 = 65;

pub(crate) fn update(e: &mut Engine) {
    let now = e.now();
    let Some(mut r) = e.own.kakyuusei.ride.take_if(|r| now >= r.at + 50) else {
        return;
    };
    r.at = now;
    for (x, w) in [(0, 144), (487, 153)] {
        // The ground is a ring of 1800 rows.
        let first = (1800 - r.y).min(400);
        e.gfx.copy(9, rect(x, r.y, w, first), 0, (x, 0));
        e.gfx.copy(9, rect(x, 0, w, 400 - first), 0, (x, first));
    }
    for x in [92, 487] {
        e.gfx.copy_masked(4, rect(x, 0, 52, 400), 0, (x, 0), 0);
    }
    e.gfx.copy(7, rect(127, 0, 345, 104), 0, (143, 280));
    if r.text {
        e.gfx
            .copy_masked(7, rect(0, 120, 608, 104), 0, (16, 280), 0);
    }
    if r.speed < FASTEST {
        r.speed += 1;
        if r.speed == FASTEST {
            e.anim.halt_all();
            e.load_animation(1, 1);
            e.start_animation(1);
        }
    }
    r.y += r.speed;
    if r.y >= 1800 {
        r.y = 0;
    }
    match r.key {
        None => r.key = [Key::Enter, Key::Cancel].into_iter().find(|&k| e.held(k)),
        Some(k) if !e.held(k) => {
            r.text = k == Key::Enter || !r.text;
            r.key = None;
        }
        _ => {}
    }
    e.own.kakyuusei.ride = Some(r);
}

/// The names go up over a picture. They are four columns on surface 1.
async fn credits(e: &mut Engine) -> R {
    let high = 864;
    let colors = e.gfx.palette.map(pack);
    let color = |c: u32| colors[(c & 255) as usize];
    let ground: Vec<u32> = e.gfx.surface(2).px.iter().map(|&c| color(c)).collect();
    let mut at = e.now();
    for step in 0..399 + 2872 {
        if e.any_held(&[Key::Cancel, Key::Ctrl]) {
            e.wait_up(Key::Cancel).await?;
            break;
        }
        let names = e.gfx.surface(1).clone();
        let o = &mut e.gfx.overlays[0];
        o.shown = true;
        let (top, first) = ((399 - step).max(0), (step - 399).max(0));
        for (i, t) in o
            .surface
            .px
            .iter_mut()
            .enumerate()
            .take((VIEW.w * VIEW.h) as usize)
        {
            let (x, y) = (i as i32 % VIEW.w, i as i32 / VIEW.w);
            let back = ground[i];
            let from = first + y - top;
            let c = if x < 320 && y >= top && from < high * 4 {
                names.at(from / high * 320 + x, from % high)
            } else {
                0
            };
            let edge = match y {
                0..64 => y * 4,
                337.. => (400 - y) * 4,
                _ => 255,
            };
            *t = 0xff00_0000
                | if c == 0 {
                    back
                } else {
                    mix(color(c), back, edge.min(255) as u32)
                };
        }
        e.gfx.dirty = true;
        e.pace(&mut at, 60).await?;
    }
    e.gfx.overlays[0].shown = false;
    e.gfx.copy_masked(1, rect(960, 279, 320, 400), 0, (0, 0), 0);
    Ok(())
}
