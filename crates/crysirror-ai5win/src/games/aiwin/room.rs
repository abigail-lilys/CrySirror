//! What the program of 臭作 draws itself: the text window, the clock, and the
//! changes of its pictures.
//!
//! Its two windows beside the picture, the timetable and the list of things,
//! and the gallery of scenes are left out. What they show is a list inside the
//! original program.

use super::*;
use crate::effects::BLOCK;
use crate::games::pages;
use crate::games::pages::HIGH as ABOVE;
use crate::profile::Shadow;

const VIEW: Rect = rect(0, 0, 640, 480);
/// The surface with the window and the digits.
const PARTS: usize = 4;
const WINDOW: (i32, i32, i32) = (640, 74, 371);
/// Days as the game counts them.
const SATURDAY: u32 = 6;
const SUNDAY: u32 = 0;
const MONDAY: u32 = 1;

/// The times that the player has planned.
#[derive(Default)]
pub(crate) struct Plan {
    open: bool,
    day: u32,
    time: u32,
    count: i32,
    shown: bool,
    at: u64,
}

/// Load a picture and take its colours, on the screen or into the table.
pub(super) fn picture(e: &mut Engine, name: &str, i: usize, show: bool) {
    let Some(pic) = e.read_picture(name.as_bytes()) else {
        return;
    };
    e.gfx.draw(i, &pic, pic.x, pic.y);
    if let Pixels::Indexed(_, colors) = &pic.pixels {
        if show {
            e.gfx.set_palette(&colors[..236], 0);
        } else {
            keep(e, &colors[..], 10..246);
        }
    }
}
/// Take colours into the table of the script.
pub(super) fn keep(e: &mut Engine, colors: &[[u8; 3]], range: std::ops::Range<usize>) {
    for i in range {
        let [r, g, b] = colors[i];
        e.m.put(PALETTE + i * 4, &[b, g, r, 0]);
    }
}

// The text window.

fn window_top(e: &Engine) -> i32 {
    e.gfx.origin.1 + WINDOW.2
}
fn window(e: &mut Engine, p: &Params) {
    let (w, h, _) = WINDOW;
    let y = window_top(e);
    let on = p.n(1) != 0;
    if on == std::mem::replace(&mut e.own.aiwin.window, on) {
        return;
    }
    if on {
        // The ground is kept twice, once with the frame over it.
        e.gfx.copy(0, rect(0, y, w, h), PARTS, (0, 80));
        e.gfx.copy(PARTS, rect(0, 80, w, h), PARTS, (0, 160));
        e.gfx
            .copy_masked(PARTS, rect(0, 0, w, h), PARTS, (0, 80), MASK);
        e.gfx.copy(PARTS, rect(0, 80, w, h), 0, (0, y));
        if e.anim.slots[1].state == State::Running {
            e.anim.slots[1].state = State::Pausing;
        }
    } else {
        e.gfx.copy(PARTS, rect(0, 160, w, h), 0, (0, y));
        e.anim.go_on(1..2);
    }
}
pub(super) fn clear_window(e: &mut Engine) {
    e.gfx.copy(
        PARTS,
        rect(0, 80, WINDOW.0, WINDOW.1),
        0,
        (0, window_top(e)),
    );
}
/// Hide the window while the player looks at the picture, or show it again.
pub(super) fn swap_window(e: &mut Engine) {
    e.gfx.swap(
        PARTS,
        rect(0, 160, WINDOW.0, WINDOW.1),
        0,
        (0, window_top(e)),
    );
}

// The clock.

fn clock(e: &mut Engine, day: u32, time: u32, (x, y): (i32, i32), to: usize) {
    let mut put = |sx: i32, sy: i32, w: i32, h: i32, dx: i32, dy: i32| {
        e.gfx.copy(PARTS, rect(sx, sy, w, h), to, (x + dx, y + dy));
    };
    let from = match day {
        SUNDAY => Some((240, 256)),
        MONDAY => Some((328, 240)),
        SATURDAY => Some((240, 240)),
        _ => None,
    };
    if let Some((sx, sy)) = from {
        put(sx, sy, 88, 48, 0, 0);
    }
    let (hour, minute) = ((time / 100) as i32, (time % 100) as i32);
    let (up, down) = if hour < 12 { (192, 216) } else { (216, 192) };
    put(up, 240, 24, 16, 0, 16);
    put(down, 256, 24, 16, 0, 32);
    let hour = if hour > 12 { hour - 12 } else { hour };
    put(if hour < 10 { 172 } else { 164 }, 240, 4, 32, 24, 16);
    put(hour % 10 * 16, 240, 16, 32, 28, 16);
    put(176, 240, 8, 32, 44, 16);
    put(minute / 10 * 16, 240, 16, 32, 52, 16);
    put(minute % 10 * 16, 240, 16, 32, 68, 16);
    put(188, 240, 4, 32, 84, 16);
}
const CLOCK: (i32, i32) = (88, 48);

/// Up to four quarters of an hour in a row, which blink in the corner.
fn plan(e: &mut Engine, p: &Params) -> bool {
    let (w, h) = CLOCK;
    match p.n(1) {
        0 => {
            e.gfx.copy(PARTS, rect(0, 272, w * 4, h), 0, (0, 0));
            e.gfx.copy(3, rect(0, 416, w, h), 0, (0, 0));
            e.own.aiwin.plan = Plan::default();
        }
        1 => {
            e.gfx.copy(0, rect(0, 0, w, h), 3, (0, 416));
            e.gfx.copy(3, rect(0, 0, w * 4, h), PARTS, (0, 272));
            e.own.aiwin.plan = Plan {
                open: true,
                day: e.m.long(4),
                time: e.m.long(19),
                ..Plan::default()
            };
        }
        2 => {
            let Plan {
                open,
                day,
                time,
                count,
                ..
            } = e.own.aiwin.plan;
            if !open || count >= 4 {
                return true;
            }
            clock(e, day, time, (count * w, 320), PARTS);
            let plan = &mut e.own.aiwin.plan;
            plan.count += 1;
            plan.time += 15;
            if plan.time % 100 == 60 {
                plan.time += 40;
            }
            if plan.time >= 2400 {
                plan.time = 0;
                plan.day = if plan.day == SATURDAY { SUNDAY } else { MONDAY };
            }
            (plan.shown, plan.at) = (true, e.io.borrow().now_ms);
            let count = plan.count;
            e.gfx.copy(PARTS, rect(0, 320, count * w, h), 0, (0, 0));
        }
        3 => {
            let plan = &mut e.own.aiwin.plan;
            if plan.count == 0 {
                return true;
            }
            plan.count -= 1;
            if plan.time == 0 {
                plan.day = if plan.day == MONDAY { SUNDAY } else { SATURDAY };
                plan.time = 2345;
            } else {
                plan.time -= if plan.time.is_multiple_of(100) {
                    55
                } else {
                    15
                };
            }
            let x = plan.count * w;
            e.gfx.copy(PARTS, rect(x, 272, w, h), 0, (x, 0));
        }
        _ => return false,
    }
    true
}
pub(super) fn update(e: &mut Engine) {
    let now = e.now();
    let plan = &mut e.own.aiwin.plan;
    if !plan.open || plan.count == 0 || now < plan.at + 1000 {
        return;
    }
    (plan.at, plan.shown) = (now, !plan.shown);
    let r = rect(
        0,
        if plan.shown { 320 } else { 0 },
        plan.count * CLOCK.0,
        CLOCK.1,
    );
    let from = if plan.shown { PARTS } else { 3 };
    e.gfx.copy(from, r, 0, (0, 0));
}
/// Quarters of an hour from Saturday 17:00 on.
fn quarter(day: u32, time: u32) -> Option<usize> {
    let hour = time / 100;
    let hour = match day {
        SATURDAY => hour.checked_sub(17)?,
        SUNDAY => hour + 7,
        MONDAY if hour < 5 => hour + 31,
        _ => return None,
    };
    Some((hour * 4 + time % 100 / 15) as usize)
}
/// Note in the timetable what the player knows of a room.
fn note_time(e: &mut Engine, p: &Params) {
    const FIRST: usize = 3000;
    let room = p.u(1);
    if room == 0xff {
        return;
    }
    match quarter(e.m.long(4), e.m.long(19)) {
        Some(at) if room < 11 => {
            let i = FIRST + room * 150 + at;
            // An event also means that somebody is there.
            let v = p.n(2) as u8;
            let v = if v == 4 { 6 } else { v };
            e.m.set_half(i, e.m.half(i) | v & 15);
        }
        _ => e.note("the timetable has no such place"),
    }
}

// Changes of the picture.

/// Change pixel by pixel, and with `colors` go over to those of the script.
async fn dissolve(e: &mut Engine, from: (usize, Rect), to: (i32, i32), ms: u64, colors: bool) -> R {
    let goal: Vec<(usize, [u8; 3])> = [10..26, 42..246]
        .into_iter()
        .flatten()
        .filter(|_| colors)
        .map(|i| (i, e.m.color(PALETTE, i)))
        .collect();
    let old = e.gfx.palette;
    let mut at = e.now();
    let to = (0, to.0, to.1);
    for (step, by) in BLOCK.into_iter().enumerate() {
        // Here the word allows to cut it short, which is just the other way.
        let ends = e.held(Key::Shift) && (e.sw(WHOLE) != 0) == colors;
        if ends {
            BLOCK.iter().for_each(|&by| e.dots(from, to, None, by, 4));
            break;
        }
        for &(i, c) in &goal {
            let c = std::array::from_fn(|k| part_of(old[i][k], c[k], step as u32 + 1, 16));
            e.gfx.palette[i] = c;
        }
        e.dots(from, to, None, by, 4);
        e.pace(&mut at, ms).await?;
    }
    goal.into_iter().for_each(|(i, c)| e.gfx.palette[i] = c);
    e.gfx.dirty = true;
    Ok(())
}
/// Grow the picture out of an area, or let it go back there.
async fn zoom(e: &mut Engine, from: usize, r: Rect, back: bool) -> R {
    const STEPS: i32 = 8;
    let mut at = e.now();
    let picture = e.gfx.surfaces.len();
    // The screen itself is the source on the way back.
    let copy = e.gfx.surfaces[from].clone();
    e.gfx.surfaces.push(copy);
    for i in 1..STEPS {
        let i = if back { STEPS - i } else { i };
        let part = |a: i32, b: i32| a + (b - a) / STEPS * i;
        let t = rect(
            part(r.x, 0),
            part(r.y, 0),
            part(r.w, VIEW.w),
            part(r.h, VIEW.h),
        );
        if back {
            e.gfx.copy(8, VIEW, 0, (0, 0));
        }
        e.scale(picture, VIEW, 0, t);
        e.pace(&mut at, 20).await?;
    }
    e.gfx.surfaces.pop();
    e.gfx.copy(if back { 8 } else { from }, VIEW, 0, (0, 0));
    Ok(())
}
/// A white frame grows out of the middle of an area.
async fn focus(e: &mut Engine, r: Rect) -> R {
    let step = (r.w / 16, r.h / 16);
    for i in 0..16 {
        let (w, h) = (1 + step.0 * i, 1 + step.1 * i);
        let t = rect(
            r.x + r.w / 2 - step.0 / 2 * i,
            r.y + r.h / 2 - step.1 / 2 * i,
            w,
            h,
        );
        let o = &mut e.gfx.overlays[ABOVE];
        o.surface.px.fill(0);
        o.shown = true;
        for side in [
            rect(t.x, t.y, w, 1),
            rect(t.x, t.y + h - 1, w, 1),
            rect(t.x, t.y, 1, h),
            rect(t.x + w - 1, t.y, 1, h),
        ] {
            pages::fill(&mut o.surface, side, pages::LIGHT);
        }
        e.gfx.dirty = true;
        e.delay(20).await?;
    }
    e.gfx.overlays[ABOVE].shown = false;
    e.gfx.dirty = true;
    Ok(())
}
/// The picture falls apart into single pixels and turns white.
async fn fall(e: &mut Engine) -> R {
    let mut noise = 1u16;
    let mut next = |most: u16, least: u16| {
        let v = noise % most;
        noise = noise.wrapping_mul(5723).wrapping_add(1);
        i32::from(if v < least { 0 } else { v })
    };
    let front = e.gfx.surface(1).clone();
    let mut drops: Vec<(i32, i32)> = (0..VIEW.w * VIEW.h)
        .map(|i| (i / VIEW.w, next(43, 17)))
        .collect();
    let mut at = e.now();
    for frame in 0..16 {
        e.gfx.copy(3, VIEW, 0, (0, 0));
        let to = e.gfx.surface(0);
        for (i, (y, fast)) in drops.iter_mut().enumerate() {
            let (x, row) = (i as i32 % VIEW.w, i as i32 / VIEW.w);
            let c = front.at(x, row);
            if *y < VIEW.h && c != MASK {
                to.set(x, *y, c);
                *y += std::mem::replace(fast, next(13 + frame * 2, 7));
            }
        }
        for r in ranges(e, false) {
            for i in r {
                e.gfx.palette[i] = e.gfx.palette[i].map(|c| c.saturating_add(16));
            }
        }
        e.pace(&mut at, 30).await?;
    }
    Ok(())
}
async fn slide(e: &mut Engine, out: bool) -> R {
    for i in 0..6 {
        let x = if out { -68 * i } else { -340 + 68 * i };
        e.gfx.copy(1, rect(0, 56, 408, 312), 0, (0, 56));
        e.gfx.copy_masked(2, rect(0, 0, 408, 312), 0, (x, 56), MASK);
        e.delay(10).await?;
    }
    Ok(())
}

// Names.

/// Two names of up to 16 bytes, which end with 0xff.
fn name(e: &Engine, i: usize) -> Vec<u8> {
    let at = e.p.layout.heap + i * 16;
    let all = e.m.get(at, 16).unwrap_or_default().iter();
    all.copied().take_while(|&b| b != 0xff && b != 0).collect()
}
async fn ask_names(e: &mut Engine) -> R {
    cross(e, None, false).await?;
    for (i, title) in ["名字", "名前"].into_iter().enumerate() {
        let old = e.files.decode(&name(e, i));
        let new = pages::ask(e, title, &old, 10).await?;
        let mut raw = e.codecs.encode_text(e.options.encoding, &new);
        raw.truncate(15);
        raw.push(0xff);
        e.m.put(e.p.layout.heap + i * 16, &raw);
    }
    Ok(())
}
/// A line of the ending: a title, a name, or the names of the player.
async fn credit(e: &mut Engine, which: u32) -> R {
    let own = || {
        format!(
            "{} {}",
            e.files.decode(&name(e, 0)),
            e.files.decode(&name(e, 1))
        )
    };
    let (text, y, size, color) = match which {
        0 => ("企画・シナリオ・ゲームデザイン".to_owned(), 188, 24, 14),
        2 => (own(), 252, 32, 22),
        _ => ("高部 絵里".to_owned(), 292, 32, 18),
    };
    let kept = (e.text.size, e.text.front, e.text.shadow);
    (e.text.size, e.text.front, e.text.shadow) = (size, color, Shadow::None);
    e.shapes(&text, size).await?;
    let mut x = 9;
    for c in text.chars() {
        e.draw_letter(c, x, y, 0);
        x += if c.is_ascii() { size / 2 } else { size };
    }
    (e.text.size, e.text.front, e.text.shadow) = kept;
    Ok(())
}

pub(super) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    if !is_shuusaku(e) {
        return Ok(false);
    }
    // Columns of eight pixels, behind the number and a surface.
    let part = |e: &Engine| {
        let r = area(e, p, 2);
        ((p.u(1), r), (r.x, r.y))
    };
    match no {
        0 | 8 => {
            let (from, to) = part(e);
            dissolve(e, from, to, 20, no == 8).await?;
        }
        1 => return Ok(plan(e, p)),
        2 => window(e, p),
        3 => note_time(e, p),
        5 => {
            let colors = std::mem::take(&mut e.own.aiwin.other_colors);
            if !colors.is_empty() {
                keep(e, &colors, 42..138);
            }
            e.own.aiwin.other_colors = colors;
        }
        6 => slide(e, p.n(1) != 0).await?,
        9 => {
            e.gfx.copy(0, rect(0, 0, 88, 48), PARTS, (0, 368));
            clock(e, p.n(2), p.n(1), (0, 0), p.u(3));
        }
        10 => {
            e.own.aiwin.zoomed = rect(56, 72, 320, 240);
            zoom(e, 1, e.own.aiwin.zoomed, false).await?;
        }
        11 => {
            focus(e, {
                let ((x, y), (w, h)) = (p.at(1), p.at(3));
                rect(x * 8, y, w * 8, h)
            })
            .await?
        }
        12 => {
            let black: Vec<_> = (182..246).map(|i| (i, [0; 3])).collect();
            e.change_colors(&black, 64).await?;
        }
        13 => dissolve(e, (1, VIEW), (0, 0), 600, false).await?,
        17 => zoom(e, 0, e.own.aiwin.zoomed, true).await?,
        18 => ask_names(e).await?,
        19 | 20 => {
            let text = name(e, no as usize - 19);
            draw(e, &text).await?;
        }
        21 => credit(e, p.n(1)).await?,
        22 => {
            for y in (e.gfx.origin.1 + 4..=p.i(1).min(720)).step_by(4) {
                e.gfx.origin.1 = y;
                e.gfx.dirty = true;
                e.delay(20).await?;
            }
        }
        23 => fall(e).await?,
        24 => wait_animation(e, p).await?,
        25 => {
            e.gfx.origin.1 = p.i(1).clamp(0, 720);
            e.gfx.dirty = true;
        }
        26 => quake(e, p.n(1).min(100)).await?,
        27 => creep(e, None).await?,
        29 => dissolve(e, (1, VIEW), (0, 480), 20, false).await?,
        // The list of things and a button of the window.
        7 | 30 => {}
        // The gallery: nobody was chosen.
        14 | 15 => {
            e.missing(format!("Util {no}"));
            e.m.set_long(22, 0);
        }
        _ => return Ok(false),
    }
    Ok(true)
}
