//! リフレインブルー. Its letters come from fonts of its own, lines that can be
//! read again hold voices, small letters and colours, and most changes of the
//! picture are system calls.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use super::shared;
use crate::audio::Channel;
use crate::cursor::Program;
use crate::engine::{Engine, Key, Params, R};
use crate::files::Kind;
use crate::formats::u32_at;
use crate::gfx::{Rect, pack, rect, unpack};
use crate::memory::{BACKLOG, BACKLOG_LINE, BACKLOG_LINES, DATA, DATA_SIZE};
use crate::save::file;

const MUSIC: Channel = Channel::Music;
const VOICE: Channel = Channel::Voice(0);
const SILENT: i32 = -5000;
const FADE: u32 = 1700;
const VIEW: Rect = rect(0, 0, 640, 480);
/// One step of most changes.
const FRAME: u64 = 15;

// System words behind the usual ones.
const LETTER: usize = 100;
const STEP: usize = 102;
const SMALL: usize = 104;
const COLORS: usize = 108;
const DELAY: usize = 109;
const SPEED: usize = 119;
const OWN_DELAY: usize = 145;
const OWN_SPEED: usize = 146;
const READ: usize = 187;

// Flags that the program itself reads or writes.
const BROKEN: usize = 1802;
const SKIP: usize = 2009;
const FACE: usize = 2011;
const PRESSED: usize = 2016;
const ROWS: usize = 2020;

/// Lines on a page of what was said, and voices in a line.
const LINES: usize = 16;
const VOICES: usize = 6;

/// A font: the number of each letter, and the shapes.
#[derive(Clone)]
struct Face {
    numbers: Rc<HashMap<u16, u16>>,
    shapes: Arc<[u8]>,
}

pub(crate) struct Refrain {
    /// Fonts of a translated program: one for all, or one for each kind.
    all: Option<Face>,
    program: [Option<Face>; 3],
    game: [Option<Face>; 3],
    ready: bool,
    /// Rows of the line that is written, and its voice.
    rows: u8,
    part: usize,
    voices: [[Vec<u8>; VOICES]; LINES],
    replay: bool,
    /// Areas of the lines, with their numbers.
    areas: Vec<(u32, [i32; 4])>,
    waves: Vec<i16>,
    wave_most: usize,
    /// The last animation that was stopped belongs to the first group.
    first_group: bool,
    film: Option<Vec<u8>>,
}

impl Default for Refrain {
    fn default() -> Self {
        Self {
            all: None,
            program: Default::default(),
            game: Default::default(),
            ready: false,
            rows: 0,
            part: 0,
            voices: Default::default(),
            replay: false,
            areas: Vec::new(),
            waves: vec![0; WAVES],
            wave_most: 0,
            first_group: false,
            film: None,
        }
    }
}

pub(crate) fn prepare(e: &mut Engine) {
    let w = e.p.words;
    e.set_sw(w.flags, 0xf);
    (e.text.back, e.text.front) = (0, 0xff_ffff);
    for (i, v) in [24, 34, 24, 34, 12, 16].into_iter().enumerate() {
        e.set_sw(LETTER + i, v);
    }
    settings(e);
}
pub(crate) fn restore(e: &mut Engine) {
    e.turn(e.p.flags.animation, true);
    e.set_sl(e.p.longs.map_data, 0);
}
/// What its settings window would write: the fourth of five speeds.
fn settings(e: &mut Engine) {
    for (i, v) in [(DELAY, 2), (SPEED, 32), (OWN_DELAY, 2), (OWN_SPEED, 32)] {
        e.set_sw(i, v);
    }
    e.m.set_flag(2013, 0);
}

/// Whether texts run past without a key.
fn skips(e: &Engine) -> bool {
    e.held(Key::Ctrl)
        || match e.m.flag(SKIP) {
            2 => true,
            3 => e.m.flag(100 + usize::from(e.sw(READ))) == 1,
            _ => false,
        }
}
/// Whether a change of the picture ends at once.
fn hurries(e: &Engine) -> bool {
    e.held(Key::Shift) || skips(e)
}

pub(crate) async fn system(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    match no {
        0 => e.use_font(),
        1 => number(e, p).await?,
        2 => match p.n(0) {
            0 => e.show_cursor(true),
            1 => e.show_cursor(false),
            2 => e.keep_pointer(),
            3 => e.move_pointer(p.i(1), p.i(2)),
            4 => match p.n(1) {
                0 => e.plain_cursor(),
                1 => e.use_cursor(0, &[200, 200, 200, 500]),
                2 => e.use_cursor(4, &[500, 500]),
                _ => return Ok(false),
            },
            _ => return Ok(false),
        },
        3 => {
            if p.n(0) == 2 {
                e.own.refrain.first_group = p.n(1) == 0;
            }
            return if p.n(0) < 8 {
                shared::animation(e, p).await
            } else {
                Ok(false)
            };
        }
        4 => return save(e, p),
        5 => return sound(e, p).await,
        6 if !e.is(e.p.flags.voice) => {}
        6 => match p.n(0) {
            0 => say(e, p.s(1), false).await?,
            1 => e.stop_sound(VOICE),
            2 => say(e, p.s(1), true).await?,
            3 => listen(e).await?,
            _ => return Ok(false),
        },
        7 => e.data_call(p, 0),
        8 => e.picture_call(p),
        9 => {
            e.anim.halt_all();
            match p.n(0) {
                0 => shared::hide(e, p),
                1 => shared::fade(e, p, 135).await?,
                _ => return Ok(false),
            }
        }
        10 => return pictures(e, p).await,
        11 => wait(e, p).await?,
        12 => (e.text.back, e.text.front) = (p.n(0), p.n(1)),
        13 => e.exec_at(p.u(0)).await?,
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
            5 if is_logged(e) => {
                e.push_log(0xee);
                e.push_log(p.n(1) as u8);
            }
            5 => {}
            _ => return Ok(false),
        },
        21 => {
            let (x, y) = p.at(1);
            if is_logged(e) && e.m.flag(2034) == 0 {
                e.push_log(0xef);
                let place = [x, y].map(|v| (v as u16).to_be_bytes()).concat();
                for b in place.into_iter().chain(p.s(0).iter().copied()).chain([0]) {
                    e.push_log(b);
                }
            }
            small_letters(e, p.s(0), x, y);
        }
        17 | 20 => {}
        _ => return Ok(false),
    }
    Ok(true)
}

// Letters.

fn numbers(table: &[u8]) -> HashMap<u16, u16> {
    let mut out = HashMap::new();
    let codes = table
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]));
    for (i, code) in codes.take_while(|&c| c != 0).enumerate().take(0xffff) {
        out.entry(code).or_insert(i as u16);
    }
    out
}
fn face(table: &[u8], shapes: &[u8]) -> Option<Face> {
    let numbers = numbers(table);
    (!numbers.is_empty()).then(|| Face {
        numbers: Rc::new(numbers),
        shapes: shapes.into(),
    })
}
/// Where translated programs name their tables and their shapes: the number
/// in an instruction at these addresses.
const TABLES_AT: [u32; 3] = [0x4_958d, 0x4_959f, 0x4_95b1];
const SHAPES_AT: [u32; 3] = [0x4_9ef8, 0x4_9f0a, 0x4_9f1c];
/// In another kind of translation both are in a section of their own.
const SECTION: &[u8; 8] = b".chs\0\0\0\0";

fn program_faces(data: &[u8]) -> Option<(Option<Face>, [Option<Face>; 3])> {
    let p = Program::read(data)?;
    if let Some(s) = p.section(SECTION) {
        let table = s.get(0x3000..0x2_3000)?;
        let numbers = table.chunks_exact(2).enumerate();
        let numbers = numbers.map(|(code, n)| (code as u16, u16::from_le_bytes([n[0], n[1]])));
        let all = Face {
            numbers: Rc::new(numbers.filter(|n| n.1 != 0xffff).collect()),
            shapes: s.get(0x2_3000..)?.into(),
        };
        return Some((Some(all), Default::default()));
    }
    let base = p.base;
    let named = |at: u32, code: u8| {
        let d = p.at(at)?;
        let to = u32_at(d, 1).filter(|_| d[0] == code)?;
        p.at(to.checked_sub(base)?)
    };
    let one = |i: usize| face(named(TABLES_AT[i], 0xb8)?, named(SHAPES_AT[i], 0xbe)?);
    Some((None, [one(0), one(1), one(2)]))
}
fn load_faces(e: &mut Engine) {
    let own = e.options.program.clone();
    let names = ["AI5WIN_CHS.EXE", "AI5WIN_CN.EXE"]
        .map(str::to_owned)
        .into_iter()
        .chain(own);
    for name in names {
        let found = e.files.loose(&name).and_then(|d| program_faces(&d));
        if let Some((all, faces)) = found
            && (all.is_some() || faces.iter().any(Option::is_some))
        {
            (e.own.refrain.all, e.own.refrain.program) = (all, faces);
            break;
        }
    }
    for (i, name) in ["FONT", "KYOU", "MARU"].into_iter().enumerate() {
        let part = |end: &str| e.files.data(format!("{name}.{end}").as_bytes());
        e.own.refrain.game[i] = part("TBL").zip(part("FNT")).and_then(|(t, s)| face(&t, &s));
    }
    e.own.refrain.ready = true;
}
/// The shape of a letter, and its size.
fn shape(e: &mut Engine, code: u16) -> Option<(Arc<[u8]>, usize, i32, i32)> {
    if !e.own.refrain.ready {
        load_faces(e);
    }
    let or = |v: u16, other: i32| if v == 0 { other } else { v.into() };
    let (w, h) = (or(e.sw(LETTER), 24), or(e.sw(LETTER + 1), 34));
    let kind = Some(usize::from(e.m.flag(FACE)))
        .filter(|&i| i < 3)
        .unwrap_or(0);
    let own = &e.own.refrain;
    let faces = [
        own.all.as_ref(),
        own.program[kind].as_ref(),
        own.game[kind].as_ref(),
    ];
    let size = ((w + 1) / 2 * h) as usize;
    faces.into_iter().flatten().find_map(|f| {
        let at = usize::from(*f.numbers.get(&code)?) * size;
        (at + size <= f.shapes.len()).then(|| (f.shapes.clone(), at, w, h))
    })
}
/// The 16 colours of the letters, blue first in the file.
fn colors(e: &Engine, at: Option<usize>) -> [u32; 16] {
    let at = at
        .map(|at| at + usize::from(e.sw(COLORS)) * 48)
        .filter(|at| at + 48 <= DATA_SIZE);
    std::array::from_fn(|i| match at {
        Some(at) => pack([2, 1, 0].map(|k| e.m.u8(DATA + at + i * 3 + k))),
        None => pack([i as u8 * 17; 3]),
    })
}
/// Four bits per pixel, of which zero leaves the picture as it is.
fn stamp(
    e: &mut Engine,
    shape: &[u8],
    (w, h): (i32, i32),
    (to, x, y): (usize, i32, i32),
    colors: &[u32; 16],
) {
    let row = (w + 1) / 2;
    let s = e.gfx.surface(to);
    for dy in 0..h {
        for dx in 0..w {
            let b = shape[(dy * row + dx / 2) as usize];
            let c = if dx % 2 == 0 { b >> 4 } else { b & 15 };
            if c != 0 {
                s.set(x + dx, y + dy, colors[usize::from(c)]);
            }
        }
    }
}
fn small_letters(e: &mut Engine, text: &[u8], x: i32, y: i32) {
    let or = |v: u16, other: i32| if v == 0 { other } else { v.into() };
    let (w, h) = (or(e.sw(SMALL), 12), or(e.sw(SMALL + 1), 16));
    let place = |i: usize| Some(e.m.long(i) as usize).filter(|&at| at < DATA_SIZE);
    let (Some(table), Some(shapes)) = (place(1), place(3)) else {
        return;
    };
    let colors = colors(e, place(2).filter(|&at| at > 0));
    let size = ((w + 1) / 2 * h) as usize;
    let to = e.target();
    for (n, pair) in text.chunks_exact(2).enumerate() {
        let code = u16::from_be_bytes([pair[0], pair[1]]);
        let codes = (0..0x1_0000usize).map(|i| e.m.u16(DATA + table + i * 2));
        let Some(i) = codes.take_while(|&c| c != 0).position(|c| c == code) else {
            continue;
        };
        if let Some(d) = e.m.get(DATA + shapes + i * size, size).map(<[u8]>::to_vec) {
            stamp(e, &d, (w, h), (to, x + n as i32 * w, y), &colors);
        }
    }
}

fn is_logged(e: &Engine) -> bool {
    e.is(e.p.flags.log_on) && e.is(e.p.flags.log_text)
}
/// The box of the text, from its system words.
struct Pen {
    x: i32,
    y: i32,
    area: [i32; 4],
    step: (i32, i32),
}
impl Pen {
    fn new(e: &Engine, step: (i32, i32)) -> Self {
        let w = e.p.words;
        Self {
            x: e.sw(w.pen).into(),
            y: e.sw(w.pen + 1).into(),
            area: std::array::from_fn(|i| e.sw(w.text + i).into()),
            step,
        }
    }
    /// Move on. True when a new line begins.
    fn go(&mut self, by: i32) -> bool {
        self.x += by;
        let full = self.x + self.step.0 > self.area[2];
        if full {
            (self.x, self.y) = (self.area[0], self.y + self.step.1);
        }
        // Behind the last line the box is full, and text goes on at its top.
        if self.y + self.step.1 > self.area[3] {
            (self.x, self.y) = (self.area[0], self.area[1]);
        }
        full
    }
    fn keep(&self, e: &mut Engine) {
        let w = e.p.words;
        e.set_sw(w.pen, self.x as u32);
        e.set_sw(w.pen + 1, self.y as u32);
    }
}
fn letter_step(e: &Engine) -> (i32, i32) {
    let first = |a: u16, b: u16, c: i32| [a, b].into_iter().find(|&v| v > 0).map_or(c, i32::from);
    (
        first(e.sw(STEP), e.sw(LETTER), 24),
        first(e.sw(STEP + 1), e.sw(LETTER + 1), 34),
    )
}
fn half_step(e: &Engine) -> (i32, i32) {
    let w = e.p.words;
    let or = |v: u16| if v == 0 { 16 } else { v.into() };
    (or(e.sw(w.char_space)), or(e.sw(w.line_space)))
}

/// Text of the script. `byte` is its statement when it has one.
pub(crate) async fn text(e: &mut Engine, byte: Option<u8>, wide: bool) -> R {
    if e.is(e.p.flags.measure) {
        let mut count = e.m.long(18);
        loop {
            match e.byte()? {
                0 => break,
                b if wide && e.is_wide(b) => {
                    for _ in 1..e.char_size(b) {
                        e.byte()?;
                    }
                    count += 2;
                }
                _ => count += 1,
            }
        }
        e.answer(count);
        return Ok(());
    }
    let logged = is_logged(e);
    if logged {
        e.begin_line();
        e.turn(e.p.flags.log, true);
        // Wide text always keeps its statement.
        if let Some(b) = byte.or(wide.then_some(1)) {
            e.push_log(b);
        }
    }
    let mut text = Vec::new();
    loop {
        match e.byte()? {
            0 => break,
            b => text.push(b),
        }
    }
    if logged {
        e.turn(e.p.flags.log, false);
    }
    if !wide {
        return half(e, &text).await;
    }
    let to = e.target();
    let mut pen = Pen::new(e, letter_step(e));
    let palette = e.sl(e.p.longs.areas) as usize;
    let mut broken = false;
    let mut at = 0;
    while at < text.len() {
        if std::mem::take(&mut broken) && !e.is(e.p.flags.log_on) {
            e.own.refrain.rows += 1;
        }
        let size = e.char_size(text[at]).min(text.len() - at);
        let letter = &text[at..at + size];
        at += size;
        let full = size > 1;
        let own = if size == 2 {
            shape(e, u16::from_be_bytes([letter[0], letter[1]]))
        } else {
            None
        };
        if let Some((shapes, from, w, h)) = own {
            let colors = colors(e, (palette > 0).then_some(palette + 0x100));
            stamp(e, &shapes[from..], (w, h), (to, pen.x, pen.y), &colors);
        } else if let Some(c) = e.files.decode(letter).chars().next() {
            e.shapes(&c.to_string(), e.text.size).await?;
            e.draw_letter(c, pen.x, pen.y, to);
        }
        broken = pen.go(if full {
            pen.step.0
        } else {
            (pen.step.0 / 2).max(1)
        });
    }
    pen.keep(e);
    if broken {
        e.m.set_flag(2032, 1);
        e.m.set_flag(BROKEN, 1);
    }
    e.m.set_flag(2004, 0);
    if byte.is_some() && !e.is(e.p.flags.log_on) {
        // How many rows this line of the page takes.
        let i = ROWS + usize::from(e.m.word(20));
        e.m.set_flag(i, e.own.refrain.rows.wrapping_add(1));
        e.m.set_flag(i + 1, 0xff);
    }
    Ok(())
}
async fn half(e: &mut Engine, text: &[u8]) -> R {
    let letters: String = text.iter().map(|&b| char::from(b)).collect();
    e.shapes(&letters, e.text.size).await?;
    let to = e.target();
    let mut pen = Pen::new(e, half_step(e));
    for c in letters.chars() {
        e.draw_letter(c, pen.x, pen.y, to);
        pen.go(pen.step.0 / 2);
    }
    pen.keep(e);
    Ok(())
}
async fn number(e: &mut Engine, p: &Params) -> R {
    let flags = e.sw(e.p.words.number);
    let half = flags & 0x100 != 0;
    let v = (p.n(0) % 100_000).to_string();
    let count = match flags & 0xff {
        0 => v.len(),
        n => usize::from(n).min(5),
    };
    let v = &format!("{v:0>5}")[5 - count..];
    if e.is(e.p.flags.measure) {
        let more = v.len() as u32 * if half { 1 } else { 2 };
        e.answer(e.m.long(18) + more);
        return Ok(());
    }
    let wide = |c: char| char::from_u32(c as u32 + 0xfee0).unwrap_or(c);
    let v: String = if half {
        v.into()
    } else {
        v.chars().map(wide).collect()
    };
    e.shapes(&v, e.text.size).await?;
    let to = e.target();
    let mut pen = Pen::new(e, half_step(e));
    for c in v.chars() {
        e.draw_letter(c, pen.x, pen.y, to);
        pen.go(if half { pen.step.0 / 2 } else { pen.step.0 });
    }
    pen.keep(e);
    Ok(())
}

/// A new line of the page begins.
fn next_entry(e: &mut Engine) {
    let i = e.m.word(20);
    e.m.set_word(20, u32::from(i) + 1);
    (e.own.refrain.part, e.own.refrain.rows) = (0, 0);
    e.m.set_flag(BROKEN, 0);
}
pub(crate) fn line(e: &mut Engine) -> R {
    let logged = is_logged(e);
    if logged {
        e.turn(e.p.flags.log, true);
        e.push_log(0x11);
    }
    let what = e.byte()?;
    if logged {
        e.turn(e.p.flags.log, false);
    }
    if what == 0 {
        let w = e.p.words;
        let y = u32::from(e.sw(w.pen + 1)) + letter_step(e).1 as u32;
        e.set_sw(w.pen, e.sw(w.text).into());
        e.set_sw(w.pen + 1, y);
    }
    next_entry(e);
    Ok(())
}
/// Bytes without a statement: text, or in a line that is shown again its
/// voices, colours and small letters.
pub(crate) async fn bare(e: &mut Engine, byte: u8) -> R {
    let again = (BACKLOG..BACKLOG + BACKLOG_LINE * BACKLOG_LINES).contains(&e.sc.base);
    if !again || !matches!(byte, 0xcd..=0xcf | 0xdd | 0xdf | 0xee | 0xef) {
        return text(e, None, e.is_wide(byte)).await;
    }
    e.byte()?;
    let rest = |e: &mut Engine| -> R<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            match e.byte()? {
                0 => return Ok(out),
                b => out.push(b),
            }
        }
    };
    match byte {
        0xcd => {
            e.byte()?;
            next_entry(e);
        }
        0xce | 0xcf => {
            e.own.refrain.rows += u8::from(byte == 0xce);
            e.own.refrain.part += 1;
            e.m.set_flag(BROKEN, 0);
        }
        0xdd => {
            let kind = e.byte()?;
            e.m.set_flag(FACE, kind);
            let colors = e.byte()?;
            e.set_sw(COLORS, colors.into());
        }
        0xee => {
            let colors = e.byte()?;
            e.set_sw(COLORS, colors.into());
        }
        0xdf => {
            let name = rest(e)?;
            let (i, part) = (usize::from(e.m.word(20)), e.own.refrain.part);
            if i < LINES && part < VOICES {
                e.own.refrain.voices[i][part] = name;
            }
        }
        _ => {
            if e.m.flag(BROKEN) == 1 {
                e.own.refrain.rows += 1;
                e.m.set_flag(BROKEN, 0);
            }
            let mut place = [0; 4];
            for b in &mut place {
                *b = e.byte()?;
            }
            let v = |i: usize| i32::from(u16::from_be_bytes([place[i], place[i + 1]]));
            let name = rest(e)?;
            small_letters(e, &name, v(0), v(2));
        }
    }
    Ok(())
}

// Saves, sounds and time.

/// Flags that last beyond one game.
const KEPT: [std::ops::RangeInclusive<usize>; 9] = [
    2050..=4089,
    1500..=1621,
    1100..=1180,
    1050..=1050,
    1056..=1056,
    1060..=1060,
    1063..=1063,
    1066..=1066,
    1068..=1068,
];
fn save(e: &mut Engine, p: &Params) -> R<bool> {
    let name = file(p.or(1, 0));
    let l = e.p.layout;
    let parts = [(l.system_longs + 48, 200), (l.longs + 28, 4)];
    match p.n(0) {
        0 => {
            let kept = e.read_save(&file(p.or(2, 0)));
            let kept =
                kept.and_then(|d| d.get(l.flags..l.flags + l.flag_count).map(<[u8]>::to_vec));
            let kept = kept.unwrap_or_else(|| (0..l.flag_count).map(|i| e.m.flag(i)).collect());
            if e.resume(&name)? {
                for i in KEPT.into_iter().flatten() {
                    e.m.set_flag(i, e.m.flag(i) | kept[i]);
                }
                e.m.set_flag(1798, 1);
                e.m.set_flag(1850, 1);
                settings(e);
            }
        }
        1 | 2 => return e.common_save(p),
        3 => {
            let mut d = e.save_or_empty(&name);
            d.resize(d.len().max(l.size), 0);
            for i in 2050..4090 {
                d[l.flags + i] |= e.m.flag(i);
            }
            e.write_save(&name, &d);
        }
        n @ (4 | 7) => {
            let (at, size) = parts[usize::from(n == 7)];
            if let Some(d) = e.read_part(&name, at, size) {
                e.m.put(at, &d);
            }
        }
        n @ (5 | 6) => {
            let (at, size) = parts[usize::from(n == 6)];
            e.write_part(&name, at, &e.m.raw[at..at + size]);
        }
        8 => e.m.fill(l.flags, l.flag_count, 0),
        _ => return Ok(false),
    }
    Ok(true)
}

/// Music by the number of its track.
fn track(e: &mut Engine, no: u32) {
    e.stop_sound(MUSIC);
    e.play(
        MUSIC,
        Kind::Music,
        format!("music/{no:02}.wav").as_bytes(),
        false,
    );
}
async fn sound(e: &mut Engine, p: &Params) -> R<bool> {
    let effect = |i: usize| Channel::Effect(p.u(i).min(2));
    match p.n(0) {
        0 => {
            e.stop_sound(MUSIC);
            e.play(MUSIC, Kind::Music, p.s(1), false);
        }
        1 | 10 => e.stop_sound(MUSIC),
        n @ (2 | 3 | 11 | 12) => {
            e.fade(MUSIC, SILENT, FADE, true, matches!(n, 3 | 12))
                .await?
        }
        4 => e.play(effect(2), Kind::Effect, p.s(1), false),
        5 => e.stop_sound(effect(1)),
        n @ (6 | 7) => e.fade(effect(1), SILENT, FADE, true, n == 7).await?,
        8 => e.set_volume(MUSIC, p.i(1).clamp(SILENT, 0)),
        9 => track(e, p.n(1)),
        13 => {
            e.play(effect(2), Kind::Effect, p.s(1), false);
            while e.playing(effect(2)) {
                e.peek().await?;
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}
async fn say(e: &mut Engine, name: &[u8], wait: bool) -> R {
    if !e.is(e.p.flags.voice) || name.is_empty() {
        return Ok(());
    }
    let again = e.own.refrain.replay;
    if e.is(e.p.flags.log_on) && !again {
        for b in [&[0xdf], name, &[0]].concat() {
            e.push_log(b);
        }
    }
    if !wait && !again {
        if skips(e) {
            e.stop_sound(VOICE);
            return Ok(());
        }
        e.wait_up(Key::Enter).await?;
    }
    e.play_voice(name, 0);
    while wait && e.playing(VOICE) {
        e.peek().await?;
    }
    Ok(())
}
/// Wait for the voice. A key ends it, unless the script forbids that.
async fn listen(e: &mut Engine) -> R {
    e.m.set_flag(1746, 0);
    while e.playing(VOICE) {
        e.m.set_flag(1746, 1);
        if e.m.flag(2036) == 0 && e.any_held(&[Key::Enter, Key::Ctrl]) {
            e.stop_sound(VOICE);
            break;
        }
        e.peek().await?;
    }
    Ok(())
}
async fn wait(e: &mut Engine, p: &Params) -> R {
    if !p.is_empty() {
        return match p.n(0) / 4 {
            0 => e.peek().await,
            n => e.delay(u64::from(n) * 15).await,
        };
    }
    while !e.any_held(&[Key::Ctrl, Key::Enter]) {
        e.peek().await?;
    }
    e.stop_sound(VOICE);
    if e.held(Key::Ctrl) {
        return e.delay(16).await;
    }
    while e.held(Key::Enter) && !e.held(Key::Ctrl) {
        e.peek().await?;
    }
    Ok(())
}

// Pictures.

type At = (usize, i32, i32);
/// Mix a first picture over a second one into a third place, which is on
/// another surface than the first.
fn mix(e: &mut Engine, a: (usize, Rect), b: At, to: At, rate: u32) {
    let (w, h) = (a.1.w, a.1.h);
    if b != to {
        e.gfx.copy(b.0, rect(b.1, b.2, w, h), to.0, (to.1, to.2));
    }
    e.gfx.blend(a.0, a.1, to.0, (to.1, to.2), rate.min(255));
}
fn third(p: &Params) -> At {
    let (x, y) = p.at(9);
    (p.u(11), x, y)
}
/// Copy with each part of the colour as bright as `level` of 255.
fn dim(e: &mut Engine, from: usize, r: Rect, to: At, level: i32) {
    let level = level.clamp(0, 255) as u32;
    e.gfx.combine(from, r, to.0, (to.1, to.2), |c, _| {
        pack(unpack(c).map(|v| (u32::from(v) * level / 255) as u8))
    });
}

async fn pictures(e: &mut Engine, p: &Params) -> R<bool> {
    let mask = e.wide_mask();
    let r = p.corners(1);
    let start = e.now();
    let mut at = start;
    match p.n(0) {
        0 => e.copy_call(p),
        1 => e.masked_call(p, mask),
        2 => e.fill_text(r),
        3 => e.swap_call(p),
        4 => e.swap_text(r),
        5 => {
            let (from, to) = shared::ways(p);
            e.dissolve(from, to, None, 30, false).await?;
        }
        6 => e.compose_call(p, mask),
        7 => {
            let (a, b) = shared::ways(p);
            mix(e, a, b, third(p), p.n(12).min(255));
        }
        8 => fade_by_table(e, p),
        9 => scroll(e, p).await?,
        10 => wave(e, p.u(1), p.u(2), p.u(3)),
        11 => make_waves(e, p),
        12 => whiten(e, p.u(5), r).await?,
        13 => {
            // The size is written here, not the corner.
            let r = rect(p.i(1), p.i(2), p.i(3), p.i(4));
            let (from, to) = (p.u(5), (p.u(8), p.i(6), p.i(7)));
            for by in FINE {
                if hurries(e) {
                    break;
                }
                e.dots((from, r), to, None, by, 4);
                e.pace(&mut at, FRAME).await?;
            }
            e.gfx.copy(from, r, to.0, (to.1, to.2));
        }
        14 => {
            let (a, b) = shared::ways(p);
            let step = p.u(12).max(1);
            for rate in (0..255).step_by(step) {
                if hurries(e) {
                    break;
                }
                mix(e, a, b, third(p), rate);
                e.pace(&mut at, FRAME).await?;
            }
            e.gfx.copy(a.0, r, p.u(11), p.at(9));
        }
        15 => {
            let ((from, r), to) = shared::ways(p);
            dim(e, from, r, to, p.i(9));
        }
        16 => {
            let mut level = 255;
            while level > 0 && e.now() - start < u64::from(p.n(6)) && !hurries(e) {
                dim(e, p.u(5), r, (0, 0, 0), level);
                level -= 24;
                e.pace(&mut at, FRAME).await?;
            }
            dim(e, p.u(5), r, (0, 0, 0), 0);
        }
        17 => {
            // Four pictures, each out of the one before.
            const WAY: [(At, At); 4] = [
                ((1, 0, 0), (3, 0, 0)),
                ((1, 0, 480), (1, 0, 0)),
                ((1, 0, 960), (1, 0, 480)),
                ((2, 0, 0), (1, 0, 960)),
            ];
            'all: for (new, old) in WAY {
                for step in 0..16 {
                    if hurries(e) {
                        break 'all;
                    }
                    mix(
                        e,
                        (new.0, Rect { y: new.2, ..VIEW }),
                        old,
                        (0, 0, 0),
                        step * 17,
                    );
                    e.pace(&mut at, 30).await?;
                }
            }
            e.gfx.copy(2, VIEW, 0, (0, 0));
        }
        _ => return Ok(false),
    }
    // Fewer values than the corners of an area belong to some calls.
    if matches!(p.n(0), 10 | 17) {
        p.lack.set(false);
    }
    Ok(true)
}
/// Order of the pixels in a block of four by four.
const FINE: [(i32, i32); 16] = [
    (0, 0),
    (2, 2),
    (0, 2),
    (2, 0),
    (1, 1),
    (3, 3),
    (1, 3),
    (3, 1),
    (0, 1),
    (2, 3),
    (0, 3),
    (2, 1),
    (1, 0),
    (3, 2),
    (1, 2),
    (3, 0),
];

/// Copy where a table in the data allows it: 0 is all, 255 nothing.
fn fade_by_table(e: &mut Engine, p: &Params) {
    let ((from, r), to) = shared::ways(p);
    let at = DATA + e.m.long(4) as usize;
    let (w, h) = (i32::from(e.m.u16(at)), i32::from(e.m.u16(at + 2)));
    let Some(table) = e.m.get(at + 4, (w * h) as usize).map(<[u8]>::to_vec) else {
        return e.note("a mixing table is outside of the data");
    };
    let Some(source) = e.gfx.surfaces.get(from).cloned() else {
        return;
    };
    let s = e.gfx.surface(to.0);
    for y in 0..r.h.min(h) {
        for x in 0..r.w.min(w) {
            let (tx, ty) = (to.1 + x, to.2 + y);
            let (sx, sy) = (r.x + x, r.y + y);
            let inside = (0..source.w).contains(&sx) && (0..source.h).contains(&sy);
            if inside && (0..s.w).contains(&tx) && (0..s.h).contains(&ty) {
                let a = u32::from(table[(y * w + x) as usize]);
                let (n, o) = (unpack(source.at(sx, sy)), unpack(s.at(tx, ty)));
                let c = std::array::from_fn(|k| {
                    ((u32::from(n[k]) * (255 - a) + u32::from(o[k]) * a) / 255) as u8
                });
                s.set(tx, ty, pack(c));
            }
        }
    }
}
/// Move a view over a large picture.
async fn scroll(e: &mut Engine, p: &Params) -> R {
    let (mut x, mut y) = p.at(2);
    let (to_x, to_y) = p.at(4);
    let (from, speed) = (p.u(6), if p.i(7) > 0 { p.i(7) } else { 4 });
    let mut at = e.now();
    loop {
        let by = if hurries(e) { 64 } else { speed };
        let toward = |v: i32, to: i32| {
            if v < to {
                (v + by).min(to)
            } else {
                (v - by).max(to)
            }
        };
        let done = if p.n(1) == 0 {
            y = toward(y, to_y);
            y == to_y
        } else {
            x = toward(x, to_x);
            x == to_x
        };
        e.gfx.copy(from, rect(x, y, 640, 480), 0, (0, 0));
        if done {
            return e.peek().await;
        }
        e.pace(&mut at, FRAME).await?;
    }
}

/// Rows that waves move aside, in tables of the height of the screen.
const WAVE_ROWS: usize = 480;
const WAVES: usize = WAVE_ROWS * 16;

fn make_waves(e: &mut Engine, p: &Params) {
    let (period, high) = (p.i(1), p.i(3));
    e.own.refrain.wave_most = high.max(1) as usize;
    if period <= 0 {
        return;
    }
    let half = f64::from((period / 2).max(1));
    let first = p.i(2).min(16) * WAVE_ROWS as i32 + p.i(6);
    for (i, a) in (p.i(4)..p.i(5)).enumerate().take(WAVES) {
        let by = (f64::from(a) * std::f64::consts::PI / half).sin() * f64::from(high);
        if let Some(t) = e.own.refrain.waves.get_mut((first + i as i32) as usize) {
            *t = by as i16;
        }
    }
}
fn wave(e: &mut Engine, from: usize, to: usize, phase: usize) {
    let phase = phase.min((e.own.refrain.wave_most.max(1) - 1) * WAVE_ROWS);
    let phase = if phase >= WAVES { 0 } else { phase };
    let Some(source) = e.gfx.surfaces.get(from).cloned() else {
        return;
    };
    let waves = std::mem::take(&mut e.own.refrain.waves);
    let s = e.gfx.surface(to);
    let (w, h) = (640.min(source.w).min(s.w), 480.min(source.h).min(s.h));
    for y in 0..h {
        let by = i32::from(waves.get(phase + y as usize).copied().unwrap_or(0));
        for x in 0..w {
            let c = if (0..w).contains(&(x - by)) {
                source.at(x - by, y)
            } else {
                pack([0; 3])
            };
            s.set(x, y, c);
        }
    }
    e.own.refrain.waves = waves;
}
async fn whiten(e: &mut Engine, i: usize, r: Rect) -> R {
    const LATER: [i32; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let mut at = e.now();
    for frame in 0..72 {
        if hurries(e) {
            break;
        }
        let more = if frame < 56 { 32 } else { 64 };
        let s = e.gfx.surface(i);
        if let Some(r) = r.clip(s.w, s.h) {
            for y in 0..r.h {
                for x in 0..r.w {
                    if LATER[((y & 3) * 4 + (x & 3)) as usize] <= frame % 16 {
                        let c = unpack(s.at(r.x + x, r.y + y));
                        s.set(r.x + x, r.y + y, pack(c.map(|v| v.saturating_add(more))));
                    }
                }
            }
        }
        e.pace(&mut at, FRAME).await?;
    }
    e.gfx.fill(i, r, 0xff_ffff);
    Ok(())
}

// Utility calls.

/// Music that has a track of its own, from the second one on.
const TRACKS: [&str; 28] = [
    "tinatu",
    "nao",
    "yuori",
    "tugumi",
    "shizuku",
    "still",
    "orihime",
    "morning",
    "room",
    "comical",
    "everyday",
    "everynight",
    "refresh",
    "outside",
    "stillnight",
    "mikage",
    "past",
    "serious",
    "sad",
    "coll",
    "soft",
    "lovelove",
    "kame",
    "end1",
    "end2",
    "last",
    "rb_master",
    "rb_ok",
];
/// Voices for lines that several people say at once. Which one is used
/// depends on whose voices are there: men, girls, others.
const TOGETHER: [[&str; 8]; 7] = [
    [
        "", "i0544", "c0058", "c0058m", "", "i0544", "c0058", "c0058m",
    ],
    [
        "", "i4862", "a0375", "a0375m", "", "i4862", "a0375", "a0375m",
    ],
    [
        "", "", "a0626", "a0626", "zo0194", "zo0194", "a0626m", "a0626m",
    ],
    [
        "", "i2648", "c0440", "c0440m", "", "i2648", "c0440", "c0440m",
    ],
    [
        "", "i2944", "c0778", "c0778m", "zp0117", "i2944m", "zp0117m", "c0778m2",
    ],
    [
        "", "i3775", "e0575", "e0575m", "", "i3775", "e0575", "e0575m",
    ],
    [
        "", "i4157", "g0485", "g0485m", "", "i4157", "g0485", "g0485m",
    ],
];
/// Show a part of the picture on the first surface.
fn show(e: &mut Engine, from: usize, r: Rect, at: (i32, i32)) {
    e.gfx.copy(from, r, 0, at);
}

pub(crate) async fn util(e: &mut Engine, no: u32, p: &Params) -> R<bool> {
    let mut at = e.now();
    match no {
        0 => {
            // The screen shows a part of a tall picture until it is drawn again.
            let high = e.gfx.surface(1).h;
            let y = (p.i(2) + 480).min(high - 480).max(0);
            let kept = (e.gfx.screen, e.gfx.origin);
            (e.gfx.screen, e.gfx.origin, e.gfx.dirty) = (1, (0, y), true);
            e.peek().await?;
            (e.gfx.screen, e.gfx.origin) = kept;
        }
        1 => {
            let r = rect(p.i(1), p.i(2), p.i(3), p.i(4));
            let (x, y) = p.at(6);
            for rate in (0..255).step_by(24) {
                if hurries(e) {
                    break;
                }
                e.gfx.blend(p.u(5), r, 0, (x, y), rate);
                e.pace(&mut at, 8).await?;
            }
            show(e, p.u(5), r, (x, y));
        }
        2 => e.answer(e.now() as u32),
        3 => {
            while (e.now() as u32).wrapping_sub(p.n(1)) < p.n(2) {
                e.peek().await?;
            }
        }
        5 => e.gfx.dirty = true,
        6 if e.m.flag(2018) == 1 => {}
        6 => {
            let mode = p.n(1) as u8;
            if mode == 4 {
                // The mode that waits for each voice needs all of them.
                if e.files.archives(Kind::Voice).len() < 3 {
                    return Ok(true);
                }
            } else {
                own_speed(e);
            }
            e.m.set_flag(SKIP, mode);
        }
        8 => settings(e),
        9 => e.m.set_long(7, e.sc.ip as u32),
        10 => {
            let to = e.m.long(7) as usize + 1;
            if to < DATA_SIZE {
                e.sc.ip = to;
            }
        }
        11 => {
            for i in 1..16 {
                if hurries(e) {
                    break;
                }
                let r = rect(26 * i, 9 * i, 640 - 40 * i, 480 - 30 * i);
                e.scale(1, r, 0, VIEW);
                e.pace(&mut at, FRAME).await?;
            }
            show(e, 3, VIEW, (0, 0));
        }
        12 => slide(e, p).await?,
        13 => slide_corners(e, p).await?,
        14 => {
            const KEYS: [(usize, u8); 4] = [(5, 0), (6, 2), (7, 3), (8, 4)];
            let down = |k: usize| e.io.borrow().keys.0[crysirror_system35::io::vk::F1 + k];
            let v = match KEYS.into_iter().find(|&(k, _)| down(k)) {
                Some((_, v)) => {
                    own_speed(e);
                    v
                }
                None if e.held(Key::Enter) => 5,
                None if e.held(Key::Cancel) => 6,
                None => 0xff,
            };
            e.m.set_flag(PRESSED, v);
        }
        16 => line_areas(e),
        17 => {
            let (x, y) = e.pointer();
            let has = |a: &[i32; 4]| (a[0]..=a[2]).contains(&x) && (a[1]..=a[3]).contains(&y);
            let found = e.own.refrain.areas.iter().find(|a| has(&a.1));
            e.answer_word(found.map_or(0xffff, |a| a.0));
        }
        21 => {
            let name = e.files.decode(p.s(1));
            if let Some(i) = TRACKS.iter().position(|t| t.eq_ignore_ascii_case(&name)) {
                e.m.set_word(14, i as u32 + 2);
            }
        }
        23 => {
            e.own.refrain.replay = true;
            hear_line(e, p.u(1)).await?;
            e.own.refrain.replay = false;
        }
        24 => {
            e.own.refrain.rows = 0;
            e.own.refrain.voices = Default::default();
            e.wait_up(Key::Enter).await?;
        }
        25 => {
            if e.m.flag(2006) == 1 {
                e.stop_animation(if e.own.refrain.first_group { 0 } else { 10 });
            }
        }
        26 => {
            let time = Some(p.n(1)).filter(|n| (1..100).contains(n));
            let time = time.and_then(|n| e.store.modified(&file(n)));
            let v = time.map_or([99; 4], |t| {
                [t.month, t.day, t.hour, t.minute].map(u32::from)
            });
            for (i, v) in v.into_iter().enumerate() {
                e.m.set_word(i, v);
            }
        }
        27 => {
            e.m.set_long(18, 9);
            e.m.set_long(19, p.n(1));
            let f = e.p.flags;
            let on = e.is(f.log_text);
            e.turn(f.log_text, false);
            if e.sc.procedures[70].is_some() {
                e.call(70).await?;
            }
            e.turn(f.log_text, on);
            e.m.set_flag(2000, 1);
            e.turn(f.menu_return, true);
        }
        28 => {
            let all = e.files.archives(Kind::Voice).len().min(3);
            let name = TOGETHER.get(p.u(1)).map_or("", |t| t[(1 << all) - 1]);
            if !name.is_empty() {
                say(e, format!("{name}.wav").as_bytes(), false).await?;
            }
        }
        29 => track(e, p.n(1)),
        42 if is_logged(e) => {
            for b in [0xdd, e.m.flag(FACE), e.sw(COLORS) as u8] {
                e.push_log(b);
            }
        }
        51 => e.keep_choice(),
        52 => e.bring_choice_back(),
        100 => {
            show(e, 3, VIEW, (0, 0));
            let start = e.now();
            while e.now() - start < 165_000 && !e.any_held(&[Key::Cancel, Key::Ctrl]) {
                if !e.playing(MUSIC) && e.now() - start > 3000 {
                    break;
                }
                e.peek().await?;
            }
            e.wait_up(Key::Cancel).await?;
        }
        300 => e.own.refrain.film = p.text(4).map(<[u8]>::to_vec),
        301 => {
            if let Some(name) = e.own.refrain.film.take() {
                e.note(format!("the film {} is left out", e.files.decode(&name)));
            }
        }
        7 | 42 | 53 => {}
        _ => return Ok(false),
    }
    Ok(true)
}
fn own_speed(e: &mut Engine) {
    e.set_sw(DELAY, e.sw(OWN_DELAY).into());
    e.set_sw(SPEED, e.sw(OWN_SPEED).into());
}

/// The source, the place on the screen and the surface of a slide. Without
/// values it is the whole picture on the second surface.
fn slide_way(p: &Params) -> (Rect, (i32, i32), usize) {
    if p.len() < 2 {
        return (VIEW, (0, 0), 2);
    }
    let (x, y) = p.at(5);
    (rect(p.i(1), p.i(2), p.i(3) - x, p.i(4) - y), (x, y), p.u(7))
}
/// The picture comes from the left and from the right at once.
async fn slide(e: &mut Engine, p: &Params) -> R {
    let (r, (x, y), from) = slide_way(p);
    if r.w <= 0 || r.h <= 0 {
        return Ok(());
    }
    let mut at = e.now();
    let step = (r.w / 10).max(1);
    for (i, w) in (step..=r.w).step_by(step as usize).enumerate() {
        if hurries(e) {
            break;
        }
        let rate = (12 * (i as u32 + 1)).min(255);
        let aside = r.w - w;
        e.gfx
            .blend(from, rect(r.x + aside, r.y, w, r.h), 0, (x, y), rate);
        e.gfx
            .blend(from, rect(r.x, r.y, w, r.h), 0, (x + aside, y), rate);
        e.pace(&mut at, FRAME).await?;
    }
    show(e, from, r, (x, y));
    Ok(())
}
/// It comes from the corners that a number names. Then a key is awaited.
async fn slide_corners(e: &mut Engine, p: &Params) -> R {
    let (r, (x, y), from) = slide_way(p);
    let corners = p.or(8, 0xffff);
    let steps = Some(p.or(9, 8) as i32).filter(|&n| n > 0).unwrap_or(8);
    if r.w <= 0 || r.h <= 0 {
        return Ok(());
    }
    let mut at = e.now();
    let (step, more) = ((r.w / steps).max(1), (128 / steps).max(1));
    let mut rate = more;
    for w in (step..=r.w).step_by(step as usize) {
        if hurries(e) {
            break;
        }
        let (dx, dy) = (r.w - w, (r.w - w) * r.h / r.w);
        let h = r.h - dy;
        let ways = [
            (0xf000, (dx, dy), (0, 0)),
            (0x0f00, (0, dy), (dx, 0)),
            (0x00f0, (dx, 0), (0, dy)),
            (0x000f, (0, 0), (dx, dy)),
        ];
        for (_, a, b) in ways.into_iter().filter(|w| corners & w.0 != 0) {
            let part = rect(r.x + a.0, r.y + a.1, w, h);
            e.gfx
                .blend(from, part, 0, (x + b.0, y + b.1), rate.min(255) as u32);
        }
        e.pace(&mut at, FRAME).await?;
        rate += more;
    }
    while rate + more <= 255 && !hurries(e) {
        rate += more;
        e.gfx.blend(from, r, 0, (x, y), rate as u32);
        e.pace(&mut at, FRAME).await?;
    }
    show(e, from, r, (x, y));
    while !e.any_held(&[Key::Enter, Key::Ctrl]) {
        e.peek().await?;
    }
    while e.held(Key::Enter) && !e.held(Key::Ctrl) {
        e.peek().await?;
    }
    Ok(())
}

/// Areas of the lines on the page: the two arrows, then each line that has a
/// voice.
fn line_areas(e: &mut Engine) {
    const HIGH: i32 = 34;
    let mut areas = vec![(100, [304, 2, 336, 34]), (101, [304, 448, 336, 480])];
    let mut y = 0;
    for i in 0..12 {
        let rows = e.m.flag(ROWS + i);
        if rows == 0xff {
            break;
        }
        let h = i32::from(rows) * HIGH;
        let (top, end) = (y + 27, y + h + 26);
        if e.own.refrain.voices[i].iter().any(|v| !v.is_empty()) {
            areas.push((i as u32 + 1, [0, top, 640, end]));
            e.set_sw(120 + 2 * i, top as u32);
            e.set_sw(121 + 2 * i, end as u32);
        } else {
            e.set_sl(22 + i, 0);
        }
        y += h;
    }
    e.own.refrain.areas = areas;
}
/// Play the voices of a line of the page, one after the other.
async fn hear_line(e: &mut Engine, no: usize) -> R {
    let voices = no
        .checked_sub(1)
        .and_then(|i| e.own.refrain.voices.get(i))
        .cloned();
    for (i, name) in voices
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|v| !v.1.is_empty())
    {
        if i > 0 {
            listen(e).await?;
            if !rest(e).await? {
                return Ok(());
            }
        }
        say(e, &name, false).await?;
        if i == 0 && !rest(e).await? {
            return Ok(());
        }
    }
    Ok(())
}
/// A second of waiting. False when a key ends it.
async fn rest(e: &mut Engine) -> R<bool> {
    let end = e.now() + 1000;
    while e.now() < end {
        if e.any_held(&[Key::Enter, Key::Cancel]) {
            return Ok(false);
        }
        e.peek().await?;
    }
    Ok(true)
}
