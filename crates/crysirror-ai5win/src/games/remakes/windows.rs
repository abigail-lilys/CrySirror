//! What the program of a remake draws itself: the text window, the date, and
//! the pages on which the player names, chooses, saves and loads.
//!
//! The window and the entries use the frames of the game. The original's other
//! pages are not described anywhere, so they are plain here.

use super::{BAR, NAME_SIZE, Remakes, WINDOW};
use crate::engine::{Engine, Key, Params, R};
use crate::games::pages::*;
use crate::gfx::{Rect, Surface, over, pack, rect};
use crate::memory::{DATA, DATA_SIZE};
use crate::profile::Game;
use crate::save::file;
use crysirror_system35::io::Encoding;

/// The picture with all frames.
const FRAMES: usize = 4;

// The window and the date.

/// Draw both again, or hide them.
pub(super) fn show(e: &mut Engine) {
    let Remakes {
        window,
        bar,
        bar_row,
        ..
    } = e.own.remakes;
    if bar && e.own.remakes.date.is_none() {
        keep_date(e);
    }
    e.own.remakes.changed = false;
    let face = e.m.flag(4013) == 1;
    let mask = e.gfx.depth.color(e.wide_mask());
    let mut to = std::mem::take(&mut e.gfx.overlays[LOW].surface);
    to.px.fill(0);
    if window {
        let at = (WINDOW.x, WINDOW.y);
        let part = rect(0, 0, WINDOW.w, WINDOW.h);
        put(e.gfx.surface(FRAMES), part, &mut to, at, |n, _| n);
        put(e.gfx.surface(1), part, &mut to, at, over);
        if face {
            put(e.gfx.surface(8), rect(0, 0, 72, 74), &mut to, at, |n, o| {
                if pack(crate::gfx::unpack(n)) == mask {
                    o
                } else {
                    n | 0xff00_0000
                }
            });
        }
    }
    if let (true, Some(date)) = (bar, &e.own.remakes.date) {
        put(date, BAR, &mut to, (0, bar_row), |n, _| n | 0xff00_0000);
    }
    let o = &mut e.gfx.overlays[LOW];
    (o.surface, o.shown) = (to, window || bar);
    e.gfx.dirty = true;
}
/// Make the bar with the day, the time and the money of now.
pub(super) fn keep_date(e: &mut Engine) {
    const DIGITS: i32 = 120;
    const SMALL: i32 = 152;
    let word = |i| i32::from(e.m.word(i));
    let (date, time, week, money) = (word(7), word(19), word(4), word(12));
    let (hour, minute) = (time / 100, time % 100);
    let mut parts = vec![(rect(0, 80, 640, 32), 0, 0)];
    let mut digit = |n: Option<i32>, x: i32| {
        if let Some(n) = n {
            parts.push((rect(n * 24, DIGITS, 24, 32), x, 0));
        }
    };
    let ten = |n: i32| (n >= 10).then_some(n / 10 % 10);
    let day = date % 100;
    digit(ten(day), 104);
    digit(Some(day % 10), 128);
    let clock = (hour + 11) % 12 + 1;
    digit(ten(clock), 288);
    digit(Some(clock % 10), 312);
    digit(Some(minute / 10), 352);
    digit(Some(minute % 10), 376);
    if (0..7).contains(&week) {
        parts.push((rect(248 + week * 24, DIGITS, 24, 32), 176, 0));
    }
    parts.push((
        rect(if hour < 12 { 160 } else { 200 }, SMALL, 40, 32),
        248,
        0,
    ));
    // The money is counted in hundreds.
    let text = if money == 0 {
        "0".into()
    } else {
        format!("{money}00")
    };
    let mut x = 576;
    for (i, c) in text.bytes().rev().enumerate() {
        if i == 3 {
            parts.push((rect(416, SMALL + 20, 8, 12), 536, 20));
            x -= 8;
        }
        parts.push((rect(i32::from(c - b'0') * 16, SMALL, 16, 32), x, 0));
        x -= 16;
    }
    let mut to = Surface::new(BAR.w, BAR.h, 0);
    for (r, x, y) in parts {
        put(e.gfx.surface(FRAMES), r, &mut to, (x, y), |n, _| n);
    }
    e.own.remakes.date = Some(to);
    e.own.remakes.changed = true;
}

/// Let the player take one of the entries of group 100, four on a page.
pub(super) async fn choose_entry(e: &mut Engine) -> R {
    const GROUP: usize = 100;
    const ENTRY: (i32, i32) = (496, 52);
    let entries = e.own.remakes.groups.get(GROUP).cloned().unwrap_or_default();
    if entries.is_empty() {
        e.m.set_word(13, 0);
        return Ok(());
    }
    // The code of an entry writes its name. Nothing else of it counts yet.
    let kept = e.m.raw[..e.p.layout.size].to_vec();
    let mut names = Vec::new();
    for &(base, ip, _) in &entries {
        e.own.remakes.label = Some(Vec::new());
        e.call_place(Some((base, ip))).await?;
        let name = e.own.remakes.label.take().unwrap_or_default();
        names.push(e.files.decode(&name));
    }
    e.m.put(0, &kept);
    all_up(e).await?;
    let x = (e.gfx.view.0 - ENTRY.0) / 2;
    let pages = entries.len().div_ceil(4);
    let mut no = 0;
    let taken = 'pages: loop {
        let first = no * 4;
        let shown = first..entries.len().min(first + 4);
        // An arrow back, the entries, an arrow on.
        let mut areas = Vec::new();
        let ends = (no > 0, no + 1 < pages);
        let high = shown.len() as i32 * ENTRY.1 + (i32::from(ends.0) + i32::from(ends.1)) * 36;
        let mut y = ((380 - high) / 2).max(16);
        if ends.0 {
            areas.push(rect(x, y, ENTRY.0, 32));
            y += 36;
        }
        for _ in shown.clone() {
            areas.push(rect(x, y, ENTRY.0, ENTRY.1));
            y += ENTRY.1;
        }
        if ends.1 {
            areas.push(rect(x, y, ENTRY.0, 32));
        }
        let head = usize::from(ends.0);
        let mut page = Page::open(e, false);
        let mut aim = Aim::new(e, areas.clone(), Some(head));
        loop {
            page.to.px.fill(0);
            for (i, r) in areas.iter().enumerate() {
                let on = aim.at == Some(i);
                let entry = i.checked_sub(head).filter(|&n| n < shown.len());
                let row = match (entry, on) {
                    (None, _) => 704,
                    (_, false) => 392,
                    (_, true) => 444,
                };
                put(
                    e.gfx.surface(FRAMES),
                    rect(0, row, r.w, r.h),
                    &mut page.to,
                    (r.x, r.y),
                    |n, _| n,
                );
                let c = if on { BRIGHT } else { LIGHT };
                match entry {
                    Some(n) => {
                        page.label(e, &names[first + n], r.x + 24, r.y + 18, c)
                            .await?
                    }
                    None => {
                        page.centred(e, if i < head { "▲" } else { "▼" }, *r, c)
                            .await?
                    }
                }
            }
            page.show(e);
            match aim.next(e).await? {
                Act::Take => {
                    let Some(i) = aim.at else { continue };
                    if i < head {
                        no -= 1;
                    } else if i - head < shown.len() {
                        page.close(e);
                        break 'pages entries[first + i - head].2 + 1;
                    } else {
                        no += 1;
                    }
                    break;
                }
                Act::Back if e.m.flag(101) == 1 => {
                    page.close(e);
                    break 'pages 0;
                }
                _ => {}
            }
        }
    };
    e.m.set_word(13, taken);
    Ok(())
}

/// Areas of the scene: number, left, top, right and bottom.
fn areas(e: &Engine) -> Vec<(u16, Rect)> {
    let first = (e.sl(3) as usize).max(DATA);
    let mut out = Vec::new();
    for at in (first..DATA + DATA_SIZE - 10).step_by(10) {
        let v = |i: usize| e.m.u16(at + i * 2);
        if v(0) == 0xffff || out.len() >= 1024 {
            break;
        }
        let [x, y, r, b] = [1, 2, 3, 4].map(|i| i32::from(v(i)));
        out.push((v(0), Rect::corners(x, y, r, b)));
    }
    out
}
/// The middle of each area.
pub(super) fn spots(e: &Engine) -> Vec<(u16, i32, i32)> {
    let middle = |r: Rect| (r.x + (r.w - 1) / 2, r.y + (r.h - 1) / 2);
    let all = areas(e).into_iter();
    all.map(|(no, r)| (no, middle(r).0, middle(r).1)).collect()
}
/// Let the player point at a part of the scene. The high byte of its number
/// says what happens there.
pub(super) async fn choose_place(e: &mut Engine) -> R {
    const ACTS: [&str; 5] = ["見る・調べる", "話す", "叩く", "選ぶ", "開ける"];
    let all = areas(e);
    all_up(e).await?;
    e.show_cursor(true);
    let mut page = Page::open(e, false);
    let mut aim = Aim::new(e, all.iter().map(|a| a.1).collect(), None);
    aim.at = aim.under(aim.pointer);
    let taken = loop {
        // The pointer can also leave an area, so look at each step.
        let under = aim.under(e.pointer()).map(|i| all[i].0);
        page.to.px.fill(0);
        let text = under.map_or("気になる所を選んでください", |no| {
            ACTS.get(usize::from(no >> 8)).copied().unwrap_or(ACTS[3])
        });
        let w = if under.is_some() { 144 } else { 240 };
        let mut r = rect((e.gfx.view.0 - w) / 2, 438, w, 34);
        if r.has(e.pointer().0, e.pointer().1) {
            r.y -= 34;
        }
        boxed(&mut page.to, r, DARK, LINE);
        page.centred(e, text, r, LIGHT).await?;
        page.show(e);
        let before = aim.under(e.pointer());
        let act = loop {
            e.peek().await?;
            let turn = [
                (Key::Down, 1),
                (Key::Right, 1),
                (Key::Up, all.len()),
                (Key::Left, all.len()),
            ];
            if let (Some((key, on)), false) =
                (turn.into_iter().find(|t| e.held(t.0)), all.is_empty())
            {
                // Areas of one number count as one.
                let old = aim.at.map(|i| all[i].0);
                let step = if on == 1 { 1 } else { all.len() - 1 };
                let mut i = aim.at.map_or(if on == 1 { 0 } else { all.len() - 1 }, |i| {
                    (i + step) % all.len()
                });
                for _ in 0..all.len() {
                    if Some(all[i].0) != old {
                        break;
                    }
                    i = (i + step) % all.len();
                }
                aim.at = Some(i);
                let (_, x, y) = spots(e)[i];
                e.move_pointer(x, y);
                e.wait_up(key).await?;
                break Act::Move;
            }
            if e.held(Key::Enter) {
                e.wait_up(Key::Enter).await?;
                break Act::Take;
            }
            if e.held(Key::Cancel) {
                e.wait_up(Key::Cancel).await?;
                break Act::Back;
            }
            if aim.under(e.pointer()) != before {
                break Act::Move;
            }
        };
        match (act, aim.under(e.pointer())) {
            (Act::Take, Some(i)) => break u32::from(all[i].0) + 0x100,
            (Act::Back, _) => break 0,
            _ => {}
        }
    };
    page.close(e);
    e.use_cursor(0, &[500, 500]);
    e.m.set_word(21, taken >> 8);
    e.m.set_word(13, taken & 0xff);
    Ok(())
}

/// The name of the player, which all saves share.
pub(super) async fn ask_name(e: &mut Engine) -> R {
    let at = e.p.layout.heap;
    let old = e.files.decode(e.m.text(at));
    let name = ask(
        e,
        "主人公の名前",
        old.trim_end_matches('\u{3000}'),
        NAME_SIZE - 1,
    )
    .await?;
    write_name(e, at, NAME_SIZE, &name);
    let raw = e.m.raw[at..at + NAME_SIZE].to_vec();
    e.write_part(&file(0), at, &raw);
    Ok(())
}
fn write_name(e: &mut Engine, at: usize, size: usize, name: &str) {
    let mut raw = e.codecs.encode_text(e.options.encoding, name);
    raw.truncate(size - 1);
    raw.resize(size, 0);
    e.m.put(at, &raw);
}
/// The page of 下級生 2 for the family name and the given name.
pub(super) async fn ask_names(e: &mut Engine, p: &Params) -> R {
    if e.p.family != Game::Kakyuusei2 {
        e.note("a name was asked for in a way that is not known");
    }
    let names = if e.options.encoding == Encoding::Gbk {
        ["织屋", "隆行"]
    } else {
        ["織屋", "隆行"]
    };
    match p.or(1, 0) {
        0 => {
            let from = p.or(2, 10) as usize;
            let (w, h) = e.gfx.view;
            e.gfx.copy(from, rect(0, 0, w, h), 0, (0, 0));
        }
        1 => {
            let first = ask(e, "主人公の名字", names[0], 13).await?;
            let second = ask(e, "主人公の名前", names[1], 13).await?;
            e.own.remakes.names = Some([first, second]);
        }
        3 => {
            let names = e
                .own
                .remakes
                .names
                .take()
                .unwrap_or(names.map(str::to_owned));
            for (i, name) in names.iter().enumerate().take(p.len().saturating_sub(2)) {
                write_name(e, p.u(i + 2), 14, name);
            }
        }
        _ => {}
    }
    Ok(())
}

/// Eight places for saves, with the date, the time and the money of each. The
/// script saves or loads what the player takes.
pub(super) async fn choose_save(e: &mut Engine, load: bool) -> R {
    let words = e.p.layout.words;
    let there: Vec<Option<String>> = (1..9)
        .map(|i| {
            let d = e
                .read_save(&file(i))
                .filter(|d| d.first().is_some_and(|&b| b != 0))?;
            let v = |i: usize| {
                d.get(words + i * 2..words + i * 2 + 2)
                    .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
            };
            let (date, time, money) = (v(7), v(19), u32::from(v(12)) * 100);
            Some(format!(
                "日記 {i}　{}月{}日　{}:{:02}　{money}円",
                date / 100,
                date % 100,
                time / 100,
                time % 100
            ))
        })
        .collect();
    all_up(e).await?;
    let mut page = Page::open(e, true);
    let ground = if load {
        "saveload02_b.mmo"
    } else {
        "saveload01_b.mmo"
    };
    let ground = e.read_picture(ground.as_bytes());
    let mut places: Vec<Rect> = (0..8).map(|i| rect(92, 22 + i * 52, 456, 48)).collect();
    places.push(rect(264, 448, 112, 28));
    let mut aim = Aim::new(e, places.clone(), Some(0));
    let taken = loop {
        page.to.px.fill(0xff18_1c2c);
        if let Some(crate::formats::picture::Picture {
            w,
            pixels: crate::formats::picture::Pixels::Direct(px),
            ..
        }) = &ground
        {
            for (i, &c) in px.iter().enumerate() {
                page.to.set((i % w) as i32, (i / w) as i32, c | 0xff00_0000);
            }
        }
        for (i, r) in places.iter().enumerate() {
            let on = aim.at == Some(i);
            boxed(&mut page.to, *r, if on { CHOSEN } else { DARK }, LINE);
            match there.get(i) {
                Some(Some(text)) => page.label(e, text, r.x + 20, r.y + 16, LIGHT).await?,
                Some(None) => {
                    page.label(
                        e,
                        &format!("日記 {}　――――", i + 1),
                        r.x + 20,
                        r.y + 16,
                        GREY,
                    )
                    .await?
                }
                None => page.centred(e, "戻る", *r, LIGHT).await?,
            }
        }
        page.show(e);
        match (aim.next(e).await?, aim.at) {
            (Act::Take, Some(8)) | (Act::Back, _) => break 0,
            (Act::Take, Some(i)) if !load || there[i].is_some() => break i as u32 + 1,
            _ => {}
        }
    };
    page.close(e);
    e.m.set_word(13, taken);
    Ok(())
}

/// The lines that were kept, five at a time.
pub(super) async fn read_again(e: &mut Engine) -> R {
    const SHOWN: usize = 5;
    const LETTERS: usize = 34;
    let lines: Vec<Vec<char>> = e
        .own
        .remakes
        .lines
        .iter()
        .map(|l| e.files.decode(l).chars().collect())
        .collect();
    if lines.is_empty() {
        return Ok(());
    }
    e.wait_up(Key::PageUp).await?;
    e.take_wheel();
    let mut page = Page::open(e, true);
    let last = lines.len().saturating_sub(SHOWN);
    let mut top = last;
    let mut fresh = true;
    loop {
        if std::mem::take(&mut fresh) {
            page.to.px.fill(0xe60a_0e18);
            for (i, line) in lines.iter().skip(top).take(SHOWN).enumerate() {
                let y = 30 + i as i32 * 86;
                boxed(&mut page.to, rect(26, y, 588, 78), DARK, LINE);
                for (row, part) in line.chunks(LETTERS).take(3).enumerate() {
                    let part: String = part.iter().collect();
                    page.label(e, &part, 38, y + 9 + row as i32 * 21, LIGHT)
                        .await?;
                }
            }
            page.show(e);
        }
        e.peek().await?;
        let turned = e.take_wheel();
        let to = if turned > 0 || e.any_held(&[Key::Up, Key::PageUp]) {
            top.saturating_sub(1)
        } else if turned < 0 || e.any_held(&[Key::Down, Key::PageDown]) {
            (top + 1).min(last)
        } else if e.any_held(&[Key::Enter, Key::Cancel]) {
            all_up(e).await?;
            break;
        } else {
            continue;
        };
        fresh = to != top;
        top = to;
        e.delay(100).await?;
    }
    page.close(e);
    Ok(())
}
