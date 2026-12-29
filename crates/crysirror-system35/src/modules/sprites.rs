//! Sprites of the SACT module: drawing, movement, input and text.
//!
//! Sprites are painted onto the script's surface in the order of their
//! numbers. Only the area that changed is painted again, because scripts
//! change sprites first and ask for the result with a later call.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use crate::engine::{Engine, R};
use crate::input::{CANCELABLE, FOREVER};
use crate::io::{FontKey, Keys, vk};
use crate::raster::{Image, Rect};
use crate::text::Style;
use crate::vars::{advance, find_bytes};

pub(super) const SPRITES: i32 = 21845;
pub(super) const ITEMS: usize = 20;
const TEXT_BYTES: usize = 2570;
const FIRST_SLOT: u16 = 2;
const SLOTS: usize = 20;
pub(super) const REVERSED_SLOT: u16 = 31;

pub(super) mod kind {
    pub const SWITCH: i32 = 1;
    pub const GET_A: i32 = 2;
    pub const GET_B: i32 = 3;
    pub const PUT: i32 = 4;
    pub const ANIME: i32 = 5;
    pub const SWITCH_PUT: i32 = 6;
    pub const TEXT: i32 = 100;
    pub const WALL: i32 = 101;
    pub const NONE: i32 = -1;
}

/// A picture sprites share.
pub(super) struct Cg {
    pub no: i32,
    /// 1 from the archive, 2 made, 3 mirrored, 4 scaled.
    pub origin: u16,
    pub image: Image,
    pub alpha: bool,
}

pub(super) struct TextArea {
    pub canvas: Image,
    pub x: i32,
    pub y: i32,
}

pub(super) struct Sprite {
    pub kind: i32,
    pub sounds: [i32; 3],
    pub w: i32,
    pub h: i32,
    pub cg: [Option<Rc<Cg>>; 3],
    pub shown: Option<Rc<Cg>>,
    pub visible: bool,
    kept_visible: bool,
    pub blend: i32,
    pub frozen: i32,
    /// Resting place, and the place it is drawn at.
    pub home: (i32, i32),
    pub at: (i32, i32),
    focused: bool,
    pressed: bool,
    pub explains: Vec<i32>,
    pub target: (i32, i32),
    pub move_ms: i32,
    pub speed: i32,
    move_start: u64,
    moving: bool,
    pub interval: i32,
    turned_at: u64,
    turns: usize,
    drag_from: (i32, i32),
    pub text: Option<TextArea>,
}

impl Default for Sprite {
    fn default() -> Self {
        Self {
            kind: kind::NONE,
            sounds: [0; 3],
            w: 0,
            h: 0,
            cg: [None, None, None],
            shown: None,
            visible: false,
            kept_visible: false,
            blend: 255,
            frozen: 0,
            home: (0, 0),
            at: (0, 0),
            focused: false,
            pressed: false,
            explains: Vec::new(),
            target: (0, 0),
            move_ms: 0,
            speed: 0,
            move_start: 0,
            moving: false,
            interval: 500,
            turned_at: 0,
            turns: 0,
            drag_from: (0, 0),
            text: None,
        }
    }
}

impl Sprite {
    pub fn start_clock(&mut self, now: u64) {
        (self.turned_at, self.turns, self.interval) = (now, 0, 500);
    }
    fn area(&self) -> Rect {
        Rect::new(self.at.0, self.at.1, self.w, self.h)
    }
    fn reacts(&self) -> bool {
        matches!(
            self.kind,
            kind::SWITCH | kind::GET_A | kind::GET_B | kind::PUT | kind::SWITCH_PUT
        )
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Numeral {
    pub cg: [i32; 10],
    pub at: (i32, i32),
    pub span: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Wait {
    #[default]
    None,
    Simple,
    Message,
    Sprite,
    Menu,
    Log,
}

enum Event {
    Motion,
    Press(usize),
    Release(usize),
    Wheel(bool),
}

/// The list of answers drawn over one sprite.
struct Menu {
    sprite: i32,
    words: Image,
    margin: i32,
    row: i32,
    /// Row under the pointer, counted from one.
    current: i32,
    answer: Option<i32>,
}

pub(super) struct Sact {
    pub version: i32,
    pub origin: (i32, i32),
    pub sprites: BTreeMap<i32, Sprite>,
    pub numerals: HashMap<i32, Numeral>,
    pub store: HashMap<i32, Rc<Cg>>,
    pub hide: Vec<i32>,
    pub quake: Vec<i32>,
    pub moves: Vec<i32>,
    dirty: Rect,
    pub replace: Vec<(Vec<u8>, Vec<u8>)>,
    pub text: Vec<u8>,
    line: Vec<u8>,
    pub items: Vec<Vec<u8>>,
    menu: Option<Menu>,
    wait: Wait,
    key: Option<i32>,
    held: Keys,
    held_at: (i32, i32),
    /// Pictures that can take the pointer, bottom first.
    targets: Vec<(i32, Rc<Cg>, (i32, i32))>,
    dragged: Option<i32>,
    dropped: bool,
    results: [i32; 3],
    pub outside_sound: i32,
    hiding: bool,
    hid_at: u64,
    hid_by_press: bool,
    pub logging: bool,
    pub log: Vec<String>,
    log_from_end: usize,
    log_changed: bool,
    pub stack: Vec<Vec<u8>>,
    pub timers: Vec<u64>,
    pub title: Vec<u8>,
    pub entries: Vec<(i32, Vec<u8>)>,
    slots: [i32; SLOTS],
    next_slot: usize,
    pub masks: Option<Arc<[u8]>>,
    pub last_peek: i32,
}

impl Default for Sact {
    fn default() -> Self {
        Self {
            version: 0,
            origin: (0, 0),
            sprites: BTreeMap::new(),
            numerals: HashMap::new(),
            store: HashMap::new(),
            hide: Vec::new(),
            quake: Vec::new(),
            moves: Vec::new(),
            dirty: Rect::default(),
            replace: Vec::new(),
            text: Vec::new(),
            line: Vec::new(),
            items: vec![Vec::new(); ITEMS],
            menu: None,
            wait: Wait::None,
            key: None,
            held: Keys::default(),
            held_at: (0, 0),
            targets: Vec::new(),
            dragged: None,
            dropped: false,
            results: [0; 3],
            outside_sound: 0,
            hiding: false,
            hid_at: 0,
            hid_by_press: false,
            logging: false,
            log: Vec::new(),
            log_from_end: 0,
            log_changed: false,
            stack: Vec::new(),
            timers: vec![0; 128],
            title: Vec::new(),
            entries: vec![(0, Vec::new()); ITEMS],
            slots: [0; SLOTS],
            next_slot: 0,
            masks: None,
            last_peek: 256,
        }
    }
}

impl Sact {
    pub fn get(&mut self, no: i32) -> Option<&mut Sprite> {
        self.sprites.get_mut(&no)
    }
    /// A sprite number that may be used before the sprite exists.
    pub fn slot(&mut self, no: i32) -> Option<&mut Sprite> {
        (0..SPRITES)
            .contains(&no)
            .then(|| self.sprites.entry(no).or_default())
    }
    pub fn known(&self, no: i32) -> Option<&Sprite> {
        self.sprites.get(&no).filter(|s| s.kind != kind::NONE)
    }
    pub fn with(&mut self, no: i32, f: impl FnOnce(&mut Sprite)) {
        if let Some(s) = self.sprites.get_mut(&no) {
            f(s);
        }
    }
    /// Remove everything but the wall paper.
    pub fn clear(&mut self) {
        self.moves.clear();
        self.sprites.retain(|&n, _| n == 0);
        self.dragged = None;
    }
    pub fn numeral(&self, no: i32) -> Numeral {
        self.numerals.get(&no).copied().unwrap_or_default()
    }
    /// Lines of the text that was not shown yet.
    pub fn peek_lines(&self) -> Vec<Vec<u8>> {
        let (mut out, mut rest) = (Vec::new(), &self.text[..]);
        while !rest.is_empty() {
            let n = rest.iter().position(|&c| c == b'\n').unwrap_or(rest.len());
            out.push(rest[..n].to_vec());
            rest = rest.get(n + 2..).unwrap_or(&[]);
        }
        out
    }
    pub fn exists(&self, no: i32) -> bool {
        self.sprites.get(&no).is_some_and(|s| s.kind != kind::NONE)
    }
    fn mark(&mut self, no: i32) {
        if let Some(s) = self.sprites.get(&no) {
            self.mark_area(s.area());
        }
    }
    fn mark_area(&mut self, r: Rect) {
        if !r.is_empty() {
            self.dirty = if self.dirty.is_empty() {
                r
            } else {
                self.dirty.union(r)
            };
        }
    }
    pub fn delete(&mut self, no: i32) {
        self.moves.retain(|&n| n != no);
        self.sprites.remove(&no);
        if self.dragged == Some(no) {
            self.dragged = None;
        }
    }
    fn show_all(&mut self, list: &[i32], show: Option<bool>) {
        for &no in list {
            let Some(s) = self.sprites.get_mut(&no) else {
                continue;
            };
            let old = s.visible;
            s.visible = show.unwrap_or(s.kept_visible);
            if show == Some(false) && old {
                s.kept_visible = true;
            }
            if s.visible != old {
                self.mark(no);
            }
        }
    }
    fn hit(&self, x: i32, y: i32) -> Option<i32> {
        self.targets
            .iter()
            .rev()
            .find(|(_, cg, at)| {
                let (x, y) = (x - at.0, y - at.1);
                cg.image.bounds().contains(x, y) && cg.image.get(x, y) >> 24 != 0
            })
            .map(|t| t.0)
    }
}

/// One output unit of message text.
enum Unit {
    Newline(i32),
    Ruby(Vec<u8>, Vec<u8>),
    Char(Vec<u8>),
}

impl Engine {
    pub(super) fn sact(&mut self) -> &mut Sact {
        self.dll.sact.get_or_insert_default()
    }
    fn world(&self) -> Rect {
        self.gfx.surface.raw.bounds()
    }

    // Drawing.

    fn sact_paint(&mut self, clip: Rect) {
        let Some(sact) = &self.dll.sact else { return };
        let gfx = &mut self.gfx;
        let mut paint = |no: i32, s: &Sprite| {
            if let Some(cg) = &s.shown {
                gfx.blend_inside(&cg.image, s.at.0, s.at.1, s.blend as u32, clip);
            } else if s.kind == kind::WALL {
                gfx.fill_rgb(clip, 0);
            }
            if let Some(t) = &s.text {
                gfx.blend_inside(&t.canvas, s.at.0, s.at.1, s.blend as u32, clip);
            }
            if let Some(m) = sact.menu.as_ref().filter(|m| m.sprite == no) {
                if m.current > 0 {
                    let (x, y) = (
                        s.at.0 + m.margin,
                        s.at.1 + m.margin + (m.current - 1) * m.row,
                    );
                    let r = Rect::new(x, y, m.words.w - 2 * m.margin, m.row);
                    gfx.fill_rgb(r.clip(clip), 0xff_ffff);
                    gfx.fill_rgb(Rect::new(r.x + 1, r.y + 1, r.w - 2, r.h - 2).clip(clip), 0);
                }
                gfx.blend_inside(&m.words, s.at.0, s.at.1, 255, clip);
            }
        };
        for (&no, s) in &sact.sprites {
            if s.visible && s.kind != kind::NONE && sact.dragged != Some(no) {
                paint(no, s);
            }
        }
        if let Some((no, s)) = sact.dragged.and_then(|n| Some((n, sact.sprites.get(&n)?))) {
            paint(no, s);
        }
    }
    /// Paint and show the areas marked since the last time.
    pub(super) fn sact_flush(&mut self) {
        let area = std::mem::take(&mut self.sact().dirty).clip(self.world());
        if !area.is_empty() {
            self.sact_paint(area);
            self.gfx.update(area);
        }
    }
    /// Paint everything, then play the movements that were ordered.
    pub(super) async fn sact_draw(&mut self, show: bool) -> R {
        let now = self.now();
        let sact = self.sact();
        for no in std::mem::take(&mut sact.moves) {
            sact.start_move(no, now);
        }
        sact.dirty = Rect::default();
        self.sact_paint(self.world());
        if show {
            self.gfx.update_all();
        }
        while self.sact().sprites.values().any(|s| s.visible && s.moving) {
            self.frame().await?;
            self.background();
        }
        Ok(())
    }

    /// Work that follows the clock: movements and animated sprites.
    pub(crate) fn sact_tick(&mut self) {
        let now = self.now();
        let Some(sact) = &mut self.dll.sact else {
            return;
        };
        let mut changed = Vec::new();
        for (&no, s) in &mut sact.sprites {
            if !s.visible {
                continue;
            }
            let before = s.area();
            if s.moving {
                let t = (now - s.move_start) as i64;
                let total = i64::from(s.move_ms);
                if t >= total {
                    s.at = s.target;
                    s.home = s.target;
                    s.moving = false;
                    if s.speed > 0 {
                        s.move_ms = 0;
                    }
                } else {
                    let at = |a: i32, b: i32| a + (t * i64::from(b - a) / total) as i32;
                    s.at = (at(s.home.0, s.target.0), at(s.home.1, s.target.1));
                }
            }
            let mut turned = false;
            if s.kind == kind::ANIME && now - s.turned_at >= s.interval.max(0) as u64 {
                let count = s.cg.iter().flatten().count();
                if count > 0 {
                    s.turned_at = now;
                    s.shown = s.cg[s.turns % count].clone();
                    s.turns += 1;
                    turned = true;
                }
            }
            if turned || s.area() != before {
                changed.push(before);
                changed.push(s.area());
            }
            let _ = no;
        }
        for r in changed {
            sact.mark_area(r);
        }
        if !sact.dirty.is_empty() && !matches!(sact.wait, Wait::Log) {
            self.sact_flush();
        }
    }
}

impl Sact {
    fn start_move(&mut self, no: i32, now: u64) {
        let Some(s) = self.sprites.get_mut(&no) else {
            return;
        };
        if !s.visible {
            s.at = s.target;
            s.home = s.target;
            return;
        }
        s.move_start = now;
        s.moving = true;
        if s.speed > 0 {
            let (dx, dy) = (
                (s.target.0 - s.home.0) as f32,
                (s.target.1 - s.home.1) as f32,
            );
            s.move_ms = (dx * dx + dy * dy).sqrt() as i32 * 100 / s.speed;
        }
    }
}

impl Engine {
    // Input.

    fn sact_begin(&mut self, wait: Wait) {
        let (keys, at) = {
            let io = self.io.borrow();
            (io.keys.clone(), io.pointer)
        };
        let s = self.sact();
        s.wait = wait;
        s.key = None;
        s.held = keys;
        s.held_at = at;
    }
    /// One host step of a wait, with its events.
    async fn sact_step(&mut self) -> R {
        self.frame().await?;
        self.background();
        let (keys, at, up, down) = {
            let mut io = self.io.borrow_mut();
            let wheel = (
                std::mem::take(&mut io.wheel_up),
                std::mem::take(&mut io.wheel_down),
            );
            (io.keys.clone(), io.pointer, wheel.0, wheel.1)
        };
        let s = self.sact();
        let old = std::mem::replace(&mut s.held, keys.clone());
        let mut events = Vec::new();
        if std::mem::replace(&mut s.held_at, at) != at {
            events.push(Event::Motion);
        }
        for (code, (&was, &is)) in old.0.iter().zip(&keys.0).enumerate() {
            match (was, is) {
                (false, true) => events.push(Event::Press(code)),
                (true, false) => events.push(Event::Release(code)),
                _ => {}
            }
        }
        events.extend((0..up).map(|_| Event::Wheel(true)));
        events.extend((0..down).map(|_| Event::Wheel(false)));
        for e in events {
            self.sact_event(&e);
        }
        if std::mem::take(&mut self.sact().log_changed) {
            self.draw_log().await?;
        }
        Ok(())
    }
    /// Control skips waits as long as it is held.
    pub(super) fn sact_hurry(&self) -> bool {
        self.is_down(vk::CTRL) || self.is_skipping()
    }

    fn sact_event(&mut self, e: &Event) {
        let wait = self.sact().wait;
        if wait != Wait::Log && matches!(e, Event::Press(vk::CTRL) | Event::Release(vk::CTRL)) {
            self.sact().key = Some(vk::CTRL as i32);
            return;
        }
        match wait {
            Wait::None => {}
            Wait::Simple | Wait::Message => self.simple_event(e, wait == Wait::Message),
            Wait::Sprite => self.sprite_event(e),
            Wait::Menu => self.menu_event(e),
            Wait::Log => self.log_event(e),
        }
        self.sact_flush();
    }

    fn simple_event(&mut self, e: &Event, message: bool) {
        let now = self.now();
        let s = self.sact();
        let open_log = |s: &mut Sact| {
            if message && s.version >= 120 {
                s.wait = Wait::Log;
                s.log_from_end = LOG_HELP.len();
                s.log_changed = true;
            }
        };
        match *e {
            Event::Press(vk::KEY_Z) => {
                if s.hiding {
                    s.hid_by_press = false;
                } else {
                    let list = s.hide.clone();
                    s.show_all(&list, Some(false));
                    (s.hiding, s.hid_by_press, s.hid_at) = (true, true, now);
                }
            }
            Event::Release(vk::KEY_Z) => {
                // A short press keeps the sprites hidden until the next one.
                if now - s.hid_at > 500 || !s.hid_by_press {
                    s.unhide();
                }
            }
            Event::Release(vk::PAGE_UP | vk::PAGE_DOWN) | Event::Wheel(_) => open_log(s),
            Event::Release(code) => {
                let button = match code {
                    vk::MOUSE_LEFT => Some(0),
                    vk::MOUSE_MIDDLE => Some(1),
                    vk::MOUSE_RIGHT => Some(2),
                    _ => None,
                };
                if button.is_some() {
                    s.unhide();
                }
                s.key = Some(button.unwrap_or(code as i32));
            }
            _ => {}
        }
    }

    fn sprite_event(&mut self, e: &Event) {
        let button = match e {
            Event::Motion => None,
            Event::Press(c @ (vk::MOUSE_LEFT | vk::MOUSE_RIGHT | vk::MOUSE_MIDDLE)) => {
                Some((true, *c))
            }
            Event::Release(c @ (vk::MOUSE_LEFT | vk::MOUSE_RIGHT | vk::MOUSE_MIDDLE)) => {
                Some((false, *c))
            }
            _ => return,
        };
        let at = self.sact().held_at;
        let mut sounds = Vec::new();
        let sact = self.sact();
        if let Some(no) = sact.dragged {
            sact.react(no, button, at, &mut sounds);
        } else if button == Some((false, vk::MOUSE_RIGHT)) {
            sact.key = Some(0);
            return;
        }
        let over = sact.hit(at.0, at.1);
        let (mut focused, mut lost) = (None, None);
        let list: Vec<i32> = sact
            .sprites
            .iter()
            .filter(|(_, s)| s.reacts() && s.visible && s.frozen == 0)
            .map(|(&n, _)| n)
            .collect();
        for no in list {
            if sact.dragged == Some(no) {
                continue;
            }
            if over == Some(no) {
                sact.focus(no, &mut sounds);
                focused = Some(no);
            } else if sact.unfocus(no) {
                lost = Some(no);
            }
        }
        match (button, focused) {
            (Some(_), Some(no)) => sact.react(no, button, at, &mut sounds),
            (Some(_), None) if sact.outside_sound != 0 => sounds.push(sact.outside_sound),
            _ => {}
        }
        if sact.dragged.is_none() && button.is_none() {
            for (no, show) in [(lost, false), (focused, true)] {
                if let Some(list) = no
                    .and_then(|n| sact.sprites.get(&n))
                    .map(|s| s.explains.clone())
                {
                    sact.show_explanations(&list, show);
                }
            }
        }
        for no in sounds {
            self.sact_play(no);
        }
    }

    fn menu_event(&mut self, e: &Event) {
        let sact = self.sact();
        let (x, y) = sact.held_at;
        let Some(menu) = &mut sact.menu else { return };
        let Some(s) = sact.sprites.get(&menu.sprite) else {
            return;
        };
        let inner = Rect::new(
            s.at.0 + menu.margin,
            s.at.1 + menu.margin,
            menu.words.w - 2 * menu.margin,
            menu.words.h - 2 * menu.margin,
        );
        let row = if inner.contains(x, y) {
            (y - inner.y) / menu.row.max(1) + 1
        } else {
            0
        };
        let known = usize::try_from(row)
            .ok()
            .and_then(|r| sact.items.get(r))
            .is_some_and(|t| !t.is_empty());
        let row = if known { row } else { 0 };
        match e {
            Event::Motion if menu.current != row => {
                menu.current = row;
                let no = menu.sprite;
                sact.mark(no);
            }
            Event::Release(vk::MOUSE_LEFT) if row > 0 => menu.answer = Some(row),
            Event::Release(vk::MOUSE_RIGHT) => menu.answer = Some(0),
            _ => {}
        }
    }

    fn log_event(&mut self, e: &Event) {
        let rows = (self.gfx.view.h / LOG_ROW).max(2) as usize;
        let s = self.sact();
        let total = s.log.len() + LOG_HELP.len();
        let at = s.log_from_end;
        let to = match e {
            Event::Release(vk::ESCAPE | vk::MOUSE_RIGHT) => {
                s.wait = Wait::Message;
                self.overlay = None;
                self.gfx.dirty = true;
                return;
            }
            Event::Release(vk::PAGE_UP) => at + rows - 1,
            Event::Release(vk::PAGE_DOWN) => at.saturating_sub(rows - 1),
            Event::Release(vk::UP) | Event::Wheel(true) => at + 1,
            Event::Release(vk::DOWN) | Event::Wheel(false) => at.saturating_sub(1),
            _ => return,
        };
        s.log_from_end = to.clamp(1, total);
        s.log_changed = true;
    }
    async fn draw_log(&mut self) -> R {
        if self.sact().wait != Wait::Log {
            return Ok(());
        }
        let mut out = self.gfx.screen.clone();
        for c in &mut out.px {
            *c = 0xff00_0000 | *c >> 1 & 0x7f_7f7f;
        }
        let rows = (out.h / LOG_ROW).max(2) as usize;
        let s = self.sact();
        let total = s.log.len() + LOG_HELP.len();
        let start = total - s.log_from_end.min(total);
        let place = format!("{}/{total}", s.log_from_end);
        let lines: Vec<String> = s
            .log
            .iter()
            .map(String::as_str)
            .chain(LOG_HELP)
            .skip(start)
            .take(rows)
            .map(Into::into)
            .collect();
        let style = |size| Style {
            font: FontKey {
                mincho: false,
                size,
            },
            bold: false,
            antialias: true,
        };
        for (i, line) in lines.iter().enumerate() {
            let y = i as i32 * LOG_ROW;
            if line == "\n" {
                out.fill(Rect::new(0, y + LOG_ROW / 2, out.w, 2), 0xff80_8080);
            } else {
                let image = self
                    .text_image(line, [255; 3], style(LOG_ROW as u16))
                    .await?;
                out.blend(&image, image.bounds(), 0, y, 255);
            }
        }
        let image = self.text_image(&place, [255; 3], style(10)).await?;
        out.blend(&image, image.bounds(), out.w - image.w, 0, 255);
        self.overlay = Some(out);
        self.gfx.dirty = true;
        Ok(())
    }
}

const LOG_ROW: i32 = 20;
const LOG_HELP: [&str; 5] = [
    "\n",
    "［Esc］／右クリック：ゲームに戻る",
    "［PageUp］［PageDown］：ページ単位",
    "［↑］［↓］／ホイール：一行ずつ",
    "\n",
];

impl Sact {
    fn unhide(&mut self) {
        if std::mem::take(&mut self.hiding) {
            let list = self.hide.clone();
            self.show_all(&list, None);
        }
    }
    fn show_explanations(&mut self, list: &[i32], show: bool) {
        for &no in list {
            if let Some(s) = self.sprites.get_mut(&no).filter(|s| s.visible != show) {
                s.visible = show;
                self.mark(no);
            }
        }
    }
    fn focus(&mut self, no: i32, sounds: &mut Vec<i32>) {
        let dragging = self.dragged.is_some();
        let Some(s) = self.sprites.get_mut(&no) else {
            return;
        };
        let takes = if dragging {
            matches!(s.kind, kind::PUT | kind::SWITCH_PUT)
        } else {
            s.kind != kind::PUT
        };
        if !takes || std::mem::replace(&mut s.focused, true) {
            return;
        }
        if s.cg[1].is_some() {
            s.shown = s.cg[1].clone();
        }
        if s.sounds[0] != 0 {
            sounds.push(s.sounds[0]);
        }
        self.mark(no);
    }
    fn unfocus(&mut self, no: i32) -> bool {
        let Some(s) = self.sprites.get_mut(&no) else {
            return false;
        };
        if !std::mem::take(&mut s.focused) {
            return false;
        }
        s.shown = s.cg[0].clone();
        self.mark(no);
        true
    }
    /// What a sprite does with a button, or with the pointer while dragged.
    fn react(
        &mut self,
        no: i32,
        button: Option<(bool, usize)>,
        at: (i32, i32),
        sounds: &mut Vec<i32>,
    ) {
        let (dragged, dropped) = (self.dragged.is_some(), self.dropped);
        let Some(s) = self.sprites.get_mut(&no) else {
            return;
        };
        let left = matches!(button, Some((_, vk::MOUSE_LEFT)));
        let mut picked = false;
        match (s.kind, button) {
            (kind::GET_A | kind::GET_B, Some((true, _))) if left && !dragged => {
                s.drag_from = at;
                if s.cg[2].is_some() {
                    s.shown = s.cg[2].clone();
                }
                sounds.push(s.sounds[1]);
                let list = s.explains.clone();
                self.dragged = Some(no);
                self.dropped = false;
                self.show_explanations(&list, false);
            }
            (kind::GET_A | kind::GET_B, Some((false, _))) if dragged => self.dropped = true,
            (kind::GET_A | kind::GET_B, None) => {
                let old = s.area();
                s.at = (
                    s.home.0 + at.0 - s.drag_from.0,
                    s.home.1 + at.1 - s.drag_from.1,
                );
                self.mark_area(old);
            }
            (kind::SWITCH | kind::PUT | kind::SWITCH_PUT, Some((true, _))) if left => {
                if s.cg[2].is_some() {
                    s.shown = s.cg[2].clone();
                }
                s.pressed = true;
            }
            (kind::SWITCH, Some((false, _))) if left => {
                if s.cg[1].is_some() {
                    s.shown = s.cg[1].clone();
                }
                if std::mem::take(&mut s.pressed) {
                    sounds.push(s.sounds[1]);
                    picked = true;
                }
            }
            (kind::PUT | kind::SWITCH_PUT, Some((false, _))) => {
                if s.kind == kind::PUT && !dragged {
                    return;
                }
                if dropped {
                    sounds.push(s.sounds[2]);
                    picked = true;
                } else {
                    if s.cg[1].is_some() {
                        s.shown = s.cg[1].clone();
                    }
                    if std::mem::take(&mut s.pressed) {
                        sounds.push(s.sounds[1]);
                        picked = true;
                    }
                }
            }
            _ => return,
        }
        if picked {
            self.results[0] = no;
            self.key = Some(no);
        }
        self.mark(no);
    }
}

impl Engine {
    // Waits.

    /// Any key. None after `ms`.
    pub(super) async fn sact_wait_key(&mut self, ms: Option<i32>) -> R<Option<i32>> {
        self.sact_begin(Wait::Simple);
        let end = ms.map(|ms| self.now() + ms.max(0) as u64);
        while self.sact().key.is_none() && end.is_none_or(|e| self.now() < e) {
            self.sact_step().await?;
        }
        self.sact().wait = Wait::None;
        Ok(self.sact().key)
    }
    /// Any key, or the end of a sound.
    pub(super) async fn sact_wait_sound(&mut self, slot: u16) -> R<Option<i32>> {
        self.sact_begin(Wait::Simple);
        while self.sact().key.is_none() && self.wave_playing(slot) {
            self.sact_step().await?;
        }
        self.sact().wait = Wait::None;
        Ok(self.sact().key)
    }

    /// The end of a message, with two sprites as the blinking sign.
    pub(super) async fn sact_wait_message(&mut self, first: i32, second: i32) -> R {
        if self.sact_hurry() {
            self.held_keys();
            return self.frame().await;
        }
        let mut signs = Vec::new();
        if first != 0 && second != 0 {
            for no in [first, second] {
                if let Some(s) = self.sact().sprites.get(&no) {
                    signs.extend(s.cg.iter().flatten().map(|cg| (no, cg.clone(), s.interval)));
                }
            }
        }
        self.sact_begin(Wait::Message);
        let (mut turn, mut due) = (0, self.now());
        while self.sact().key.is_none() {
            let now = self.now();
            let free = !self.sact().hiding && self.sact().wait == Wait::Message;
            if !signs.is_empty() && free && now >= due {
                let (no, cg, ms) = signs[turn % signs.len()].clone();
                turn += 1;
                due = now + ms.max(16) as u64;
                let Some(s) = self.sact().get(no) else { break };
                let kept = (std::mem::replace(&mut s.visible, true), s.shown.replace(cg));
                self.sact().mark(no);
                self.sact_flush();
                if let Some(s) = self.sact().get(no) {
                    (s.visible, s.shown) = kept;
                }
            }
            self.sact_step().await?;
        }
        self.sact().wait = Wait::None;
        Ok(())
    }

    /// Wait for a switch, a drop or a right click. Gives whether it was not
    /// cancelled, the switch, the dragged sprite, its target, and a time-out.
    pub(super) async fn sact_wait_sprite(&mut self, ms: Option<i32>) -> R<[i32; 5]> {
        self.sact_draw(true).await?;
        let sact = self.sact();
        sact.targets = sact
            .sprites
            .iter()
            .filter(|(_, s)| s.visible && s.kind != kind::NONE)
            .filter_map(|(&no, s)| Some((no, s.shown.clone()?, s.at)))
            .collect();
        (sact.results, sact.dragged, sact.dropped) = ([0; 3], None, false);
        self.sact_begin(Wait::Sprite);
        self.sact_event(&Event::Motion);
        let end = ms.map(|ms| self.now() + ms.max(0) as u64);
        loop {
            if end.is_some_and(|e| self.now() >= e) {
                break;
            }
            if std::mem::take(&mut self.sact().dropped) && self.finish_drag().await? {
                break;
            }
            if self.sact().key.is_some() {
                break;
            }
            self.sact_step().await?;
        }
        let s = self.sact();
        s.wait = Wait::None;
        s.dragged = None;
        let [switch, get, put] = s.results;
        Ok([
            i32::from(s.key != Some(0)),
            switch,
            get,
            put,
            s.key.is_none().into(),
        ])
    }
    /// True when the sprite was dropped on a target.
    async fn finish_drag(&mut self) -> R<bool> {
        let Some(no) = self.sact().dragged else {
            return Ok(false);
        };
        if let Some(target) = self.sact().key {
            for level in (0..=255).rev().step_by(32) {
                if let Some(s) = self.sact().get(no) {
                    s.blend = level;
                }
                self.sact().mark(no);
                self.sact_flush();
                self.frame().await?;
            }
            let s = self.sact();
            s.mark(no);
            s.delete(no);
            (s.results[1], s.results[2]) = (no, target);
            self.sact_flush();
            return Ok(true);
        }
        let now = self.now();
        let sact = self.sact();
        sact.dragged = None;
        let Some(s) = sact.get(no) else {
            return Ok(false);
        };
        let sound = s.sounds[2];
        if s.kind == kind::GET_A {
            // It glides back to where it came from.
            (s.target, s.home) = (s.home, s.at);
            (s.speed, s.move_ms) = (150, 0);
            sact.start_move(no, now);
            while self.sact().sprites.get(&no).is_some_and(|s| s.moving) {
                self.frame().await?;
                self.background();
            }
        } else {
            s.home = s.at;
        }
        self.sact_play(sound);
        Ok(false)
    }

    /// Open the answers over sprite `no`. Zero is a right click.
    pub(super) async fn sact_menu(
        &mut self,
        no: i32,
        size: i32,
        margin: i32,
        gap: i32,
        preset: i32,
    ) -> R<i32> {
        let Some(cg) = self
            .sact()
            .get(no)
            .filter(|s| s.kind == 0)
            .and_then(|s| s.cg[0].clone())
        else {
            return Ok(0);
        };
        let row = size + gap;
        let mut words = Image::new(cg.image.w, cg.image.h, 0);
        let style = self.sact_style(false, size);
        for i in 1..ITEMS {
            let item = self.sact().items[i].clone();
            if !item.is_empty() {
                let text = self.utf8(&item);
                let line = self.text_image(&text, [255; 3], style).await?;
                words.copy(&line, line.bounds(), margin, margin + (i as i32 - 1) * row);
            }
        }
        let sact = self.sact();
        let Some(s) = sact.sprites.get_mut(&no) else {
            return Ok(0);
        };
        let was = std::mem::replace(&mut s.visible, true);
        let at = s.at;
        sact.menu = Some(Menu {
            sprite: no,
            words,
            margin,
            row,
            current: 0,
            answer: None,
        });
        sact.mark(no);
        self.sact_flush();
        if preset > 0 {
            self.move_pointer(
                at.0 + margin + 2,
                at.1 + margin + 2 + row * (preset - 1),
                true,
                true,
            )
            .await?;
        }
        self.sact_begin(Wait::Menu);
        self.sact_event(&Event::Motion);
        let answer = loop {
            self.sact_step().await?;
            match &self.sact().menu {
                Some(Menu {
                    answer: Some(n), ..
                }) => break *n,
                Some(_) => {}
                None => break 0,
            }
        };
        let sact = self.sact();
        sact.wait = Wait::None;
        sact.menu = None;
        if let Some(s) = sact.get(no) {
            s.visible = was;
        }
        sact.mark(no);
        self.sact_flush();
        Ok(answer)
    }

    // Shaking.

    fn shake(&mut self, turn: i32, by: (i32, i32)) -> (i32, i32) {
        let x = (self.misc.random.unit() * f64::from(by.0) / 2.) as i32;
        let y = (self.misc.random.unit() * f64::from(by.1) / 2.) as i32;
        if turn % 2 == 0 { (x, -y) } else { (-x, y) }
    }
    pub(super) async fn sact_shake_sprites(
        &mut self,
        each: bool,
        by: (i32, i32),
        ms: i32,
        cancel: bool,
    ) -> R {
        let end = self.now() + ms.max(0) as u64;
        let list = self.sact().quake.clone();
        let mut turn = 0;
        while self.now() < end {
            let mut d = self.shake(turn, by);
            for &no in &list {
                if each {
                    d = self.shake(turn, by);
                }
                self.sact().displace(no, d);
            }
            self.sact_flush();
            turn += 1;
            if self
                .key_wait(10, if cancel { CANCELABLE } else { 0 })
                .await?
                != 0
                && cancel
            {
                break;
            }
        }
        for no in list {
            self.sact().displace(no, (0, 0));
        }
        self.sact_flush();
        Ok(())
    }
    pub(super) async fn sact_shake_screen(
        &mut self,
        circle: bool,
        a: i32,
        b: i32,
        ms: i32,
        cancel: bool,
    ) -> R {
        let start = self.now();
        let view = self.gfx.view;
        let mut turn = 0;
        while self.now() < start + ms.max(0) as u64 {
            let t = (self.now() - start) as f32 / ms as f32;
            let (x, y) = if circle {
                let r = (1. - t) * a as f32 / 2.;
                let angle = t * std::f32::consts::TAU * b as f32;
                ((r * angle.cos()) as i32, (r * angle.sin()) as i32)
            } else {
                self.shake(turn, (a, b))
            };
            turn += 1;
            let all = self.gfx.screen.bounds();
            self.gfx.screen.fill(all, 0xff00_0000);
            self.gfx
                .show(Rect::new(view.x + x, view.y + y, view.w, view.h), 0, 0);
            if self
                .key_wait(10, if cancel { CANCELABLE } else { 0 })
                .await?
                != 0
                && cancel
            {
                break;
            }
        }
        self.gfx.update_all();
        Ok(())
    }

    // Text.

    pub(super) fn sact_style(&self, mincho: bool, size: i32) -> Style {
        Style {
            font: FontKey {
                mincho,
                size: size.clamp(1, 512) as u16,
            },
            bold: true,
            antialias: true,
        }
    }
    /// Message text of the script goes here while the module is active.
    pub(crate) fn sact_message(&mut self, text: &[u8]) {
        let s = self.sact();
        let room = TEXT_BYTES.saturating_sub(s.text.len());
        s.text.extend_from_slice(&text[..text.len().min(room)]);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn sact_output(
        &mut self,
        no: i32,
        size: i32,
        color: [u8; 3],
        mincho: bool,
        speed: i32,
        gap: i32,
        align: i32,
        ruby: [i32; 3],
    ) -> R {
        if self.sact().text.is_empty() || self.sact().get(no).is_none_or(|s| s.text.is_none()) {
            return Ok(());
        }
        let encoding = self.v.encoding;
        let sact = self.sact();
        let mut text = std::mem::take(&mut sact.text);
        for (from, to) in &sact.replace {
            text = replace(&text, from, to);
        }
        let [ruby_size, ruby_mincho, ruby_gap] = ruby;
        let above = ruby_size + ruby_gap;
        let mut speed = if self.sact_hurry() { 0 } else { speed };
        let (style, small) = (
            self.sact_style(mincho, size),
            self.sact_style(ruby_mincho == 1, ruby_size),
        );
        let flush_rest = speed > 0;
        self.align_line(no, &text, size, align);
        let mut rest = &text[..];
        let mut waiting = false;
        while !rest.is_empty() {
            let started = self.now();
            let (unit, used) = next_unit(rest, encoding);
            rest = &rest[used..];
            let (body, over) = match unit {
                Unit::Newline(row) => {
                    if let Some(t) = self.sact().get(no).and_then(|s| s.text.as_mut()) {
                        t.x = 0;
                        t.y += row + gap + above;
                    }
                    self.align_line(no, rest, size, align);
                    self.end_log_line();
                    continue;
                }
                Unit::Ruby(body, over) => (body, over),
                Unit::Char(c) => (c, Vec::new()),
            };
            let over_image = if over.is_empty() {
                None
            } else {
                let s = self.utf8(&over);
                Some(self.text_image(&s, color, small).await?)
            };
            let s = self.utf8(&body);
            let image = self.text_image(&s, color, style).await?;
            let Some(t) = self.sact().get(no).and_then(|s| s.text.as_mut()) else {
                return Ok(());
            };
            if let Some(o) = over_image {
                let shift = ((body.len() as i32 * size - over.len() as i32 * ruby_size) / 4).max(0);
                t.canvas.copy(&o, o.bounds(), t.x + shift, t.y);
            }
            t.canvas.copy(&image, image.bounds(), t.x, t.y + above);
            let drawn = Rect::new(t.x, t.y, image.w, size + above);
            t.x += image.w;
            if self.sact().logging {
                self.sact().line.extend_from_slice(&body);
            }
            let sact = self.sact();
            let at = sact.get(no).map_or((0, 0), |s| s.at);
            sact.mark_area(Rect::new(at.0 + drawn.x, at.1 + drawn.y, drawn.w, drawn.h));
            waiting = speed <= 0;
            if !waiting {
                self.sact_flush();
                let left = started as i64 + i64::from(speed) - self.now() as i64;
                if left > 0 && self.key_wait(left as i32, 0).await? != 0 {
                    speed = 0;
                }
            }
        }
        self.end_log_line();
        if waiting && flush_rest {
            self.sact_flush();
        }
        Ok(())
    }
    fn align_line(&mut self, no: i32, text: &[u8], size: i32, align: i32) {
        let Some(s) = self.sact().get(no) else { return };
        let w = s.w;
        let Some(t) = s.text.as_mut().filter(|t| t.x == 0) else {
            return;
        };
        let room = w - line_bytes(text) as i32 * size / 2;
        t.x = match align {
            1 => (room / 2).max(0),
            2 => room.max(0),
            _ => 0,
        };
    }
    fn end_log_line(&mut self) {
        let line = std::mem::take(&mut self.sact().line);
        if !line.is_empty() {
            let line = self.utf8(&line);
            let log = &mut self.sact().log;
            log.push(line);
            if log.len() > 4096 {
                log.drain(..1024);
            }
        }
    }
    pub(super) fn sact_clear_text(&mut self, no: i32) {
        let sact = self.sact();
        let Some(t) = sact.get(no).and_then(|s| s.text.as_mut()) else {
            return;
        };
        t.canvas.px.fill(0);
        (t.x, t.y) = (0, 0);
        sact.mark(no);
        sact.text.clear();
        sact.line.clear();
        if sact.logging {
            sact.log.push("\n".into());
        }
    }

    // Sound slots.

    fn sact_slot(&mut self, no: i32) -> Option<u16> {
        self.sact()
            .slots
            .iter()
            .position(|&n| n == no && n != 0)
            .map(|i| i as u16 + FIRST_SLOT)
    }
    pub(super) fn sact_prepare(&mut self, no: i32) -> Option<u16> {
        if no <= 0 {
            return None;
        }
        if let Some(slot) = self.sact_slot(no) {
            return Some(slot);
        }
        let s = self.sact();
        let i = s.next_slot;
        s.next_slot = (i + 1) % SLOTS;
        s.slots[i] = no;
        let slot = i as u16 + FIRST_SLOT;
        self.load_wave(slot, no);
        Some(slot)
    }
    pub(super) fn sact_play(&mut self, no: i32) {
        if let Some(slot) = self.sact_prepare(no) {
            self.set_volume(crate::io::Voice::Wave(slot), 100, 0, false);
            self.play_wave(slot, 1);
        }
    }
    pub(super) fn sact_stop(&mut self, no: Option<i32>, ms: i32) {
        for i in 0..SLOTS {
            let held = self.sact().slots[i];
            if held != 0 && no.is_none_or(|n| n == held) {
                self.sact().slots[i] = 0;
                self.set_volume(crate::io::Voice::Wave(i as u16 + FIRST_SLOT), 0, ms, true);
            }
        }
    }
    pub(super) async fn sact_wait_slot(&mut self, no: i32) -> R {
        if let Some(slot) = self.sact_slot(no) {
            self.wait_wave(slot).await?;
        }
        Ok(())
    }
    pub(super) fn sact_find_slot(&mut self, no: i32) -> Option<u16> {
        self.sact_slot(no)
    }
    pub(super) fn sact_linked(&mut self, channel: i32) -> i32 {
        self.sact()
            .slots
            .get((channel as usize).wrapping_sub(1))
            .copied()
            .unwrap_or(0)
    }
    /// Keep the pointer still for a moment, whatever is held.
    pub(super) async fn sact_pause(&mut self, ms: i32) -> R {
        self.key_wait(
            ms.min(FOREVER - 1),
            crate::input::CTRL_CANCELABLE | crate::input::SKIPPABLE,
        )
        .await
        .map(drop)
    }
}

impl Sact {
    fn displace(&mut self, no: i32, d: (i32, i32)) {
        self.mark(no);
        if let Some(s) = self.sprites.get_mut(&no) {
            s.at = (s.home.0 + d.0, s.home.1 + d.1);
        }
        self.mark(no);
    }
}

fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let (mut out, mut rest) = (Vec::new(), text);
    if !from.is_empty() {
        while let Some(at) = find_bytes(rest, from) {
            out.extend_from_slice(&rest[..at]);
            out.extend_from_slice(to);
            rest = &rest[at + from.len()..];
        }
    }
    out.extend_from_slice(rest);
    out
}

const RUBY: &[u8] = b"|RB|";

/// Split `|RB|text|reading|` after its mark. Gives the bytes it took.
fn ruby(s: &[u8]) -> Option<(&[u8], &[u8], usize)> {
    let s = s.strip_prefix(RUBY)?;
    let a = s.iter().position(|&c| c == b'|')?;
    let b = s[a + 1..].iter().position(|&c| c == b'|')?;
    Some((&s[..a], &s[a + 1..][..b], RUBY.len() + a + b + 2))
}

fn next_unit(s: &[u8], encoding: crate::io::Encoding) -> (Unit, usize) {
    if s[0] == b'\n' {
        return (
            Unit::Newline(s.get(1).copied().unwrap_or(0).into()),
            s.len().min(2),
        );
    }
    if let Some((a, b, n)) = ruby(s) {
        return (Unit::Ruby(a.to_vec(), b.to_vec()), n);
    }
    let n = advance(s, 1, encoding).max(1);
    (Unit::Char(s[..n].to_vec()), n)
}

fn line_bytes(mut s: &[u8]) -> usize {
    let mut n = 0;
    while let Some(&c) = s.first() {
        if c == b'\n' {
            break;
        }
        match ruby(s) {
            Some((a, _, used)) => {
                n += a.len();
                s = &s[used..];
            }
            None => {
                n += 1;
                s = &s[1..];
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruby_marks_and_line_width() {
        let s = b"ab|RB|cdef|xy|gh\n\x18next";
        assert_eq!(line_bytes(s), 8);
        let (u, n) = next_unit(&s[2..], crate::io::Encoding::Sjis);
        assert!(matches!(u, Unit::Ruby(a, b) if a == b"cdef" && b == b"xy"));
        assert_eq!(n, 12);
        assert!(matches!(
            next_unit(b"\n\x18n", crate::io::Encoding::Sjis),
            (Unit::Newline(24), 2)
        ));
        // A mark that never closes is plain text.
        assert!(
            matches!(next_unit(b"|RB|x", crate::io::Encoding::Sjis), (Unit::Char(c), 1) if c == b"|")
        );
        assert_eq!(replace(b"a-b-", b"-", b"++"), b"a++b++");
    }
}
