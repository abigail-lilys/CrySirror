//! The town that the player walks through.
//!
//! A map is made of tiles with a ground and a front. People are sprites that
//! follow small scripts of one byte per command: what to do in the high four
//! bits, and how often in the low ones.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use crate::engine::{Engine, Key, R};
use crate::gfx::pack;
use crate::memory::{DATA, MAP};
use crate::profile::Game;

const MOST_TILES: usize = 11655;
const TILE: i32 = 16;
/// Milliseconds between two pictures.
const FRAME_MS: u64 = 54;
const NONE: u16 = 0xffff;

/// The pictures of the tiles: 1280×960 for the ground, 640×192 for people.
const GROUND: (usize, usize) = (1280, 960);
const PEOPLE: (usize, usize) = (640, 192);

// Bits of the state of a sprite.
const SHOWN: u8 = 0x01;
const THING: u8 = 0x04;
const COLLIDES: u8 = 0x10;
const CAMERA: u8 = 0x20;
const PLAYER: u8 = 0x40;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Up,
    Down,
    Left,
    Right,
}
use Way::*;

impl Way {
    fn of(no: u32) -> Option<Self> {
        [Up, Down, Left, Right]
            .into_iter()
            .find(|&w| w as u32 == no)
    }
}

#[derive(Clone, Copy, Default)]
struct Ground {
    back: u16,
    front: u16,
    solid: bool,
}

#[derive(Clone, Copy)]
struct Shown {
    back: u16,
    front: u16,
    people: [u16; 2],
    /// The front comes from the pictures of the people.
    thing: bool,
}

#[derive(Clone, Copy, Default)]
struct Sprite {
    state: u8,
    no: u8,
    w: u8,
    h: u8,
    x: i32,
    y: i32,
    frame: u8,
    script: u8,
    command: u8,
    times: u8,
    ip: u16,
}

/// When a script hears about places.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Places {
    #[default]
    Off,
    On,
    /// Once after each step.
    Once,
    /// Not twice for the same one.
    New,
}

struct Walk {
    who: usize,
    /// What the sprite did before.
    before: (u8, u8, u8),
    /// The way in reverse order.
    steps: Vec<(i32, i32)>,
}

#[derive(Default)]
pub(crate) struct Town {
    /// The later kind: bytes per tile, sprites of 3×3 tiles, own colours.
    pub later: bool,
    cols: i32,
    rows: i32,
    tiles: Vec<Ground>,
    /// Place and size of the part that is seen, and what the camera keeps
    /// between its edge and the player.
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    margin: (i32, i32),
    shown: Vec<Shown>,
    sprites: Vec<Sprite>,
    trail: [(i32, i32, u8); 32],
    trail_at: usize,
    places: Places,
    listens: bool,
    last_place: u16,
    walk: Option<Walk>,
    ground: Vec<u8>,
    people: Vec<u8>,
    ground_colors: Vec<u32>,
    people_colors: Vec<u32>,
    clock: u64,
}

impl Town {
    fn phase_bits(&self) -> u32 {
        if self.later { 4 } else { 2 }
    }
    fn phase_mask(&self) -> u8 {
        if self.later { 15 } else { 3 }
    }
    fn solid(&self, x: i32, y: i32) -> bool {
        let inside = (0..self.cols).contains(&x) && (0..self.rows).contains(&y);
        !inside || self.tiles[(y * self.cols + x) as usize].solid
    }
    /// Whether the feet of a person fit on a place.
    fn fits(&self, x: i32, y: i32) -> bool {
        let (w, h) = if self.later { (3, 2) } else { (2, 1) };
        (0..h).all(|dy| (0..w).all(|dx| !self.solid(x + dx, y + 1 + dy)))
    }
    fn face(&self, s: &mut Sprite, way: Way, step: bool) {
        let phase = s.frame & self.phase_mask();
        let phase = match (step, self.later) {
            (false, _) => phase,
            (true, false) => (phase + 1) & 3,
            // The first of twelve is for standing.
            (true, true) => {
                if phase >= 11 {
                    1
                } else {
                    phase + 1
                }
            }
        };
        s.frame = phase | (way as u8) << self.phase_bits();
    }
    /// The tiles that a sprite would step on, from the left or from above.
    fn ahead(&self, s: &Sprite, way: Way) -> Vec<bool> {
        let (w, h) = (i32::from(s.w), i32::from(s.h));
        let wall = |n: i32| vec![true; n.max(1) as usize];
        match way {
            Up | Down => {
                let y = if way == Up { s.y } else { s.y + h };
                let edge = if way == Up { s.y == 0 } else { y >= self.rows };
                if edge || !(1..=3).contains(&w) {
                    return wall(w);
                }
                (0..w).map(|i| self.solid(s.x + i, y)).collect()
            }
            Left | Right => {
                let x = if way == Left { s.x - 1 } else { s.x + w };
                let edge = if way == Left {
                    s.x == 0
                } else {
                    x >= self.cols
                };
                if edge || !(2..=3).contains(&h) {
                    return wall(2);
                }
                let mut v: Vec<_> = (1..h).map(|i| self.solid(x, s.y + i)).collect();
                v.resize(2, true);
                v
            }
        }
    }
    fn free(&self, s: &Sprite, way: Way) -> bool {
        if s.h == 2 && matches!(way, Left | Right) {
            return !self.ahead(s, way)[0];
        }
        !self.ahead(s, way).contains(&true)
    }
    /// Move by one tile. The camera follows.
    fn step(&mut self, s: &mut Sprite, way: Way) {
        let camera = s.state & CAMERA != 0;
        match way {
            Up if s.y > 0 => {
                s.y -= 1;
                if camera && s.y < self.margin.1 + self.y && self.y > 0 {
                    self.y -= 1;
                }
            }
            Down if s.y + i32::from(s.h) < self.rows => {
                s.y += 1;
                if camera && s.y > self.margin.1 + self.y && self.y < self.rows - self.h {
                    self.y += 1;
                }
            }
            Left if s.x > 0 => {
                s.x -= 1;
                if camera && s.x < self.margin.0 + self.x && self.x > 0 {
                    self.x -= 1;
                }
            }
            Right if s.x + i32::from(s.w) < self.cols => {
                s.x += 1;
                if camera && s.x > self.margin.0 + self.x && self.x < self.cols - self.w {
                    self.x += 1;
                }
            }
            _ => {}
        }
    }
    /// Move, or go around a corner. `slide` lets a person walk along a wall
    /// that has no corner near.
    fn go(&mut self, s: &mut Sprite, mut way: Way, slide: bool) {
        self.face(s, way, true);
        for turns in 0..4 {
            if s.state & COLLIDES == 0 || self.free(s, way) {
                self.face(s, way, false);
                return self.step(s, way);
            }
            let ahead = self.ahead(s, way);
            let slide = slide && turns == 0;
            way = match way {
                Up | Down if !ahead[0] => Left,
                Up | Down if !ahead[ahead.len() - 1] || slide => Right,
                Left | Right if !ahead[1] => Down,
                Left | Right if !ahead[0] || slide => Up,
                _ => return,
            };
        }
    }
    fn go_across(&mut self, s: &mut Sprite, up: Way, side: Way) {
        self.face(s, up, true);
        for way in [up, side] {
            if s.state & COLLIDES == 0 || self.free(s, way) {
                self.step(s, way);
            }
        }
    }
    fn go_to(&mut self, s: &mut Sprite, dx: i32, dy: i32, slide: bool) {
        let up = if dy < 0 { Up } else { Down };
        let side = if dx < 0 { Left } else { Right };
        match (dx, dy) {
            (0, 0) => {}
            (0, _) => self.go(s, up, slide),
            (_, 0) => self.go(s, side, slide),
            _ => self.go_across(s, up, side),
        }
    }
    fn remember(&mut self, s: &Sprite) {
        self.trail[self.trail_at] = (s.x, s.y, s.frame);
        self.trail_at = (self.trail_at + 1) % self.trail.len();
    }
    /// Take the place that the player had some steps ago.
    fn follow(&self, s: &mut Sprite, steps: u32) {
        let count = self.trail.len() as i64;
        let i = (self.trail_at as i64 - 1 - i64::from(steps) * 2).rem_euclid(count);
        (s.x, s.y, s.frame) = self.trail[i as usize];
    }
    fn end_walk(&mut self) {
        if let Some(w) = self.walk.take() {
            if let Some(s) = self.sprites.get_mut(w.who) {
                (s.state, s.command, s.times) = w.before;
            }
            self.listens |= self.places != Places::Off;
        }
    }
    /// The shortest way for a person, without its first place, reversed.
    fn find_way(&self, from: (i32, i32), to: (i32, i32)) -> Option<Vec<(i32, i32)>> {
        let far = |(x, y): (i32, i32)| (x - to.0).abs() + (y - to.1).abs();
        let mut cost = HashMap::from([(from, (0, from))]);
        let mut open = BinaryHeap::from([Reverse((far(from), 0, from))]);
        let mut count = 0;
        while let Some(Reverse((_, _, at))) = open.pop() {
            if at == to {
                let mut way = Vec::new();
                let mut at = to;
                while at != from {
                    way.push(at);
                    at = cost[&at].1;
                }
                return Some(way);
            }
            let old = cost[&at].0;
            const NEAR: [(i32, i32); 8] = [
                (0, -1),
                (0, 1),
                (-1, 0),
                (1, 0),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ];
            for (dx, dy) in NEAR {
                let next = (at.0 + dx, at.1 + dy);
                if next.0 < 0 || next.1 < 0 || !self.fits(next.0, next.1) {
                    continue;
                }
                let new = old + dx.abs() + dy.abs();
                if cost.get(&next).is_none_or(|c| new < c.0) {
                    cost.insert(next, (new, at));
                    count += 1;
                    open.push(Reverse((new + far(next), count, next)));
                }
            }
        }
        None
    }
}

impl Engine {
    // Addresses. The remakes have one place for all, the others three.

    fn town_data(&self, var: usize, remake: usize) -> usize {
        if self.game().is_remake() {
            self.sl(4) as usize + remake
        } else {
            DATA + self.sl(var) as usize
        }
    }
    fn people_data(&self) -> usize {
        self.town_data(self.p.longs.sprites, 64_000)
    }

    /// A part of the pictures of the tiles.
    pub(crate) fn town_picture(&mut self, name: &[u8], col: usize, row: usize, kind: u32) {
        let Some(d) = self.files.data(name) else {
            return self.note(format!("{} is missing", self.files.decode(name)));
        };
        let t = &mut self.own.town;
        t.ground.resize(GROUND.0 * GROUND.1, 0);
        t.people.resize(PEOPLE.0 * PEOPLE.1, 0);
        let (to, at) = match kind {
            0 => (&mut t.ground, row * GROUND.0 + col),
            1 => (&mut t.people, 0xf000 + row * PEOPLE.0 + col),
            3 => (&mut t.people, 0),
            _ => (&mut t.people, 0x7800 + col),
        };
        for (t, &c) in to.iter_mut().skip(at).zip(d.iter()) {
            *t = c;
        }
    }
    pub(crate) fn town_colors(&mut self, name: &[u8], people: bool) {
        let Some(d) = self.files.data(name) else {
            return self.note(format!("{} is missing", self.files.decode(name)));
        };
        let color = |c: &[u8]| {
            let c = u16::from_le_bytes([c[0], c[1]]);
            self.gfx.depth.color(c.into())
        };
        let mut list: Vec<u32> = d.chunks_exact(2).take(256).map(color).collect();
        list.resize(256, pack([0; 3]));
        let t = &mut self.own.town;
        *(if people {
            &mut t.people_colors
        } else {
            &mut t.ground_colors
        }) = list;
    }
    pub(crate) fn load_town(&mut self) -> R {
        let at = self.town_data(self.p.longs.map, 0);
        let long = |i: usize| self.m.u32(MAP + i * 4) as i32;
        let (cols, rows) = (i32::from(self.m.u16(at)), i32::from(self.m.u16(at + 2)));
        let count = (cols * rows) as usize;
        if count > MOST_TILES {
            return self.fault("a map has too many tiles");
        }
        let later = self.own.town.later;
        let tile = |i: usize| {
            if later {
                let at = at + 4 + i * 5;
                return Ground {
                    back: self.m.u16(at),
                    front: self.m.u16(at + 2),
                    solid: self.m.u8(at + 4) != 0,
                };
            }
            let at = at + 4 + i * 3;
            let v = u32::from(self.m.u16(at)) | u32::from(self.m.u8(at + 2)) << 16;
            let no = |v: u32| {
                if v & 0x3ff == 0x3ff {
                    NONE
                } else {
                    (v & 0x3ff) as u16
                }
            };
            Ground {
                back: no(v),
                front: no(v >> 10),
                solid: v >> 23 != 0,
            }
        };
        let tiles = (0..count).map(tile).collect();
        let seen = if self.game().is_remake() {
            (0, 0, 40, 30, (20, 12))
        } else {
            (long(1), long(2), long(7), long(8), (long(9), long(10)))
        };
        let t = &mut self.own.town;
        (t.x, t.y, t.w, t.h, t.margin) = seen;
        (t.w, t.h) = (t.w.clamp(0, 640), t.h.clamp(0, 480));
        (t.cols, t.rows, t.tiles) = (cols, rows, tiles);
        (t.places, t.listens, t.last_place) = (Places::Off, false, NONE);
        Ok(())
    }
    /// Look at the tiles under the camera again, without people.
    pub(crate) fn clear_town(&mut self) {
        let t = &mut self.own.town;
        let mut shown = Vec::with_capacity((t.w * t.h) as usize);
        for y in t.y..t.y + t.h {
            for x in t.x..t.x + t.w {
                let inside = (0..t.cols).contains(&x) && (0..t.rows).contains(&y);
                let g = if inside {
                    t.tiles[(y * t.cols + x) as usize]
                } else {
                    Ground {
                        back: NONE,
                        front: NONE,
                        solid: true,
                    }
                };
                shown.push(Shown {
                    back: g.back,
                    front: g.front,
                    people: [NONE; 2],
                    thing: false,
                });
            }
        }
        t.shown = shown;
    }

    // People.

    pub(crate) fn load_people(&mut self) {
        let at = self.people_data();
        let (list, scripts) = (self.m.u16(at), self.m.u16(at + 2));
        let mut people = Vec::new();
        for i in 0..256 {
            let from = at + usize::from(list) + i * 14;
            // The scripts may begin right behind the last one.
            if list < scripts && from + 14 > at + usize::from(scripts) {
                break;
            }
            let b = |i: usize| self.m.u8(from + i);
            if b(0) == 0xff {
                break;
            }
            let ip = self
                .m
                .u16(at + usize::from(scripts) + usize::from(b(9)) * 2);
            let first = self.m.u8(at + usize::from(ip));
            people.push(Sprite {
                state: b(0),
                no: b(1),
                w: b(2),
                h: b(3),
                x: self.m.u16(from + 4).into(),
                y: self.m.u16(from + 6).into(),
                frame: b(8),
                script: b(9),
                command: first >> 4,
                times: (first & 15) + 1,
                ip: ip.wrapping_add(1),
            });
        }
        let t = &mut self.own.town;
        (t.walk, t.sprites) = (None, people);
    }
    pub(crate) fn set_person_script(&mut self, no: usize, script: u8) {
        let at = self.people_data();
        let ip = self
            .m
            .u16(at + usize::from(self.m.u16(at + 2)) + usize::from(script) * 2);
        let first = self.m.u8(at + usize::from(ip));
        if let Some(s) = self.own.town.sprites.get_mut(no) {
            (s.script, s.ip) = (script, ip.wrapping_add(1));
            (s.command, s.times) = (first >> 4, (first & 15) + 1);
        }
    }
    pub(crate) fn set_person_state(&mut self, no: usize, state: u8) {
        if let Some(s) = self.own.town.sprites.get_mut(no) {
            s.state = state;
        }
    }
    pub(crate) fn turn_person(&mut self, no: usize, way: u32) {
        let bits = self.own.town.phase_bits();
        if let Some(s) = self.own.town.sprites.get_mut(no) {
            s.frame = (way as u8) << bits;
        }
    }
    /// Put a person and the camera on one of the listed places.
    pub(crate) fn enter_town(&mut self, place: usize, no: usize, way: u32) {
        let at = self.people_data();
        let from = at + usize::from(self.m.u16(at + 4)) + place * 4;
        let v = |i: usize| i32::from(self.m.u8(from + i));
        let (x, y, px, py) = (v(0), v(1), v(2), v(3));
        let t = &mut self.own.town;
        if no >= t.sprites.len() {
            return;
        }
        t.x = if x + t.w >= t.cols {
            (t.cols - t.w).max(0)
        } else {
            x
        };
        t.y = if y + t.h >= t.rows {
            (t.rows - t.h).max(0)
        } else {
            y
        };
        let bits = t.phase_bits();
        let s = &mut t.sprites[no];
        (s.x, s.y, s.frame) = (px, py, (way as u8) << bits);
        (t.trail, t.trail_at) = ([(px, py, s.frame); 32], 0);
    }
    pub(crate) fn follow_person(&mut self, no: usize, steps: u32) {
        let t = &mut self.own.town;
        if let Some(mut s) = t.sprites.get(no).copied() {
            t.follow(&mut s, steps);
            t.sprites[no] = s;
        }
    }
    pub(crate) fn move_person(&mut self, no: usize, way: u32) {
        let t = &mut self.own.town;
        if let (Some(mut s), Some(way)) = (t.sprites.get(no).copied(), Way::of(way)) {
            t.go(&mut s, way, false);
            t.sprites[no] = s;
            t.remember(&s);
            self.answer_word(0);
        }
    }
    pub(crate) fn place_people(&mut self) {
        let at = self.people_data();
        let sheets = at + usize::from(self.m.u16(at + 6));
        let later = self.own.town.later;
        let (tiles, frames) = if later { (9, 12) } else { (4, 4) };
        let people = self.own.town.sprites.clone();
        let first = people.first().map_or(0, |s| s.y);
        for s in people.iter().filter(|s| s.state & SHOWN != 0) {
            let bits = self.own.town.phase_bits();
            let turn = usize::from(s.frame >> bits);
            let phase = usize::from(s.frame & self.own.town.phase_mask());
            let cell = (usize::from(s.no) * 4 + turn) * frames + phase;
            for i in 0..usize::from(s.w) * usize::from(s.h) {
                let no = self.m.u16(sheets + (cell * tiles + i) * 2);
                let t = &mut self.own.town;
                let x = s.x - t.x + (i % usize::from(s.w)) as i32;
                let y = s.y - t.y + (i / usize::from(s.w)) as i32;
                if !(0..t.w).contains(&x) || !(0..t.h).contains(&y) {
                    continue;
                }
                let Some(p) = t.shown.get_mut((y * t.w + x) as usize) else {
                    continue;
                };
                match p.people {
                    _ if s.state & THING != 0 => (p.front, p.thing) = (no, true),
                    [NONE, _] => p.people[0] = no,
                    [old, NONE] => p.people = if first < s.y { [old, no] } else { [no, old] },
                    _ => {}
                }
            }
        }
    }
    pub(crate) async fn draw_town(&mut self) -> R {
        let (w, shown) = (self.own.town.w.max(1), self.own.town.shown.clone());
        for (i, p) in shown.iter().enumerate() {
            let at = (i as i32 % w * TILE, i as i32 / w * TILE);
            if self.own.town.later {
                self.draw_later(p, at);
            } else {
                self.draw_indexed(p, at);
            }
        }
        self.gfx.dirty = true;
        if self.p.family == Game::Doukyuusei2 && !self.p.generic {
            return Ok(());
        }
        // Shift makes everybody twice as fast.
        let ms = if self.held(Key::Shift) {
            FRAME_MS / 2
        } else {
            FRAME_MS
        };
        let last = self.own.town.clock;
        self.own.town.clock = self.keep_pace(last, ms).await?;
        Ok(())
    }
    fn draw_later(&mut self, p: &Shown, (x, y): (i32, i32)) {
        let front = p.front != NONE;
        let layers = [
            (p.back, false, true),
            (p.people[0], true, false),
            (p.people[1], true, false),
            (if front { p.front } else { NONE }, p.thing, false),
        ];
        let t = &self.own.town;
        if t.ground.is_empty() {
            return;
        }
        let s = &mut self.gfx.surfaces[0];
        if x + TILE > s.w || y + TILE > s.h {
            return;
        }
        for (no, people, whole) in layers.into_iter().filter(|l| l.0 != NONE) {
            let ((w, h), px, colors) = match people {
                true => (PEOPLE, &t.people, &t.people_colors),
                false => (GROUND, &t.ground, &t.ground_colors),
            };
            let (tx, ty) = (
                usize::from(no) % (w / 16) * 16,
                usize::from(no) / (w / 16) * 16,
            );
            if ty + 16 > h || colors.is_empty() {
                continue;
            }
            for i in 0..256 {
                // The rows are written from below.
                let c = px[(h - 1 - ty - i / 16) * w + tx + i % 16];
                if whole || c != 0 {
                    s.set(
                        x + (i % 16) as i32,
                        y + (i / 16) as i32,
                        colors[usize::from(c)],
                    );
                }
            }
        }
    }
    /// The earlier titles keep tiles and people on two surfaces.
    fn draw_indexed(&mut self, p: &Shown, at: (i32, i32)) {
        const LAND: usize = 2;
        const FOLK: usize = 3;
        let layers = [
            (p.back, LAND, true),
            (p.people[0], FOLK, false),
            (p.people[1], FOLK, false),
            (p.front, if p.thing { FOLK } else { LAND }, false),
        ];
        let mask = self.mask();
        for (no, from, whole) in layers.into_iter().filter(|l| l.0 != NONE) {
            let cols = (self.gfx.surface(from).w / TILE).max(1);
            let no = i32::from(no);
            let r = crate::gfx::rect(no % cols * TILE, no / cols * TILE, TILE, TILE);
            if whole {
                self.gfx.copy(from, r, 0, at);
            } else {
                self.gfx.copy_masked(from, r, 0, at, mask);
            }
        }
    }

    // What people do.

    fn steer(&self, s: &Sprite) -> Option<(i32, i32)> {
        let t = &self.own.town;
        let to = if self.held(Key::Enter) {
            let (x, y) = self.pointer();
            let (sx, sy) = ((s.x - t.x) * TILE, (s.y + 1 - t.y) * TILE);
            let side =
                |v: i32, from: i32, size: i32| i32::from(v > from + size) - i32::from(v < from);
            (side(x, sx, 48), side(y, sy, 32))
        } else {
            let on = |k: Key| i32::from(self.held(k));
            let to = (on(Key::Right) - on(Key::Left), on(Key::Down) - on(Key::Up));
            if to == (0, 0)
                && self.held(Key::Cancel)
                && !self.any_held(&[Key::Up, Key::Down, Key::Left, Key::Right])
            {
                return None;
            }
            to
        };
        Some(to)
    }
    fn walk_on(&mut self, s: &mut Sprite) {
        let next = self.own.town.walk.as_mut().and_then(|w| w.steps.pop());
        let Some((x, y)) = next else {
            return self.stop_walk(s);
        };
        if self.p.family == Game::Doukyuusei && self.held(Key::Cancel) && self.m.flag(4067) != 0 {
            self.answer(1);
            return self.stop_walk(s);
        }
        let t = &mut self.own.town;
        t.go_to(s, x - s.x, y - s.y, false);
        (s.x, s.y) = (x, y);
        let way = s.frame >> t.phase_bits();
        t.remember(s);
        self.m.set_word(3, way.into());
    }
    fn stop_walk(&mut self, s: &mut Sprite) {
        let t = &mut self.own.town;
        if let Some(w) = &t.walk {
            (s.state, s.command, s.times) = w.before;
        }
        t.end_walk();
    }
    /// One command of a sprite. Gives what the script may look at.
    fn run_person(&mut self, no: usize) -> R<u16> {
        let mut s = self.own.town.sprites[no];
        let out = self.command(&mut s);
        self.own.town.sprites[no] = s;
        out
    }
    fn command(&mut self, s: &mut Sprite) -> R<u16> {
        if s.times == 0 {
            let at = self.people_data();
            if self.m.u8(at + usize::from(s.ip)) == 0 {
                let list = at + usize::from(self.m.u16(at + 2));
                s.ip = self.m.u16(list + usize::from(s.script) * 2);
            }
            let b = self.m.u8(at + usize::from(s.ip));
            s.ip = s.ip.wrapping_add(1);
            s.command = b >> 4;
            s.times = (b & 15) + u8::from(!self.own.town.later);
        }
        let t = &mut self.own.town;
        match s.command {
            0 => return Ok(0),
            n @ 2..=5 => {
                let way = [Up, Down, Left, Right][usize::from(n) - 2];
                t.go(s, way, false);
            }
            6 => t.follow(s, s.times.into()),
            8 => (s.frame, s.times) = (s.times.wrapping_sub(1), 1),
            9 => s.times = s.times / 2 + 1,
            13 => self.walk_on(s),
            14 => {
                let old = (s.x, s.y);
                match self.steer(s) {
                    None => return Ok(0xfffe),
                    Some((0, 0)) => return Ok(0),
                    Some((dx, dy)) => self.own.town.go_to(s, dx, dy, true),
                }
                if (s.x, s.y) != old {
                    self.own.town.remember(s);
                }
            }
            15 => {
                while self
                    .own
                    .town
                    .walk
                    .as_ref()
                    .is_some_and(|w| w.steps.len() > 20)
                {
                    self.walk_on(s);
                }
                if self.own.town.walk.is_some() {
                    s.command = 13;
                }
                self.walk_on(s);
            }
            n => return self.fault(format!("a person has the unknown command {n}")),
        }
        if s.times != 0xff {
            s.times = s.times.wrapping_sub(1);
        }
        let t = &mut self.own.town;
        t.listens |= t.places == Places::Once && s.state & PLAYER != 0;
        Ok(0xffff)
    }
    fn run_all(&mut self) -> R<u16> {
        let mut out = 0xffff;
        for i in 0..self.own.town.sprites.len() {
            let state = self.own.town.sprites[i].state;
            if state != 0 {
                let v = self.run_person(i)?;
                if i == 0 && self.own.town.sprites[i].state & PLAYER != 0 {
                    out = v;
                }
            }
        }
        Ok(out)
    }
    /// One command of everybody, with the picture when something moved.
    pub(crate) async fn run_people(&mut self, draw: bool) -> R {
        if draw && self.own.town.sprites.is_empty() {
            self.answer_word(0xffff);
            return Ok(());
        }
        let out = self.run_all()?;
        if draw && out != 0 {
            self.clear_town();
            self.place_people();
            self.draw_town().await?;
            let t = &self.own.town;
            let way = t.sprites[0].frame >> t.phase_bits();
            self.m.set_word(3, way.into());
        }
        self.answer_word(out.into());
        Ok(())
    }

    // Places.

    pub(crate) fn listen_places(&mut self, mode: u32) {
        let t = &mut self.own.town;
        t.places = match mode {
            0 => Places::Off,
            2 => Places::Once,
            3 => Places::New,
            _ => Places::On,
        };
        (t.listens, t.last_place) = (mode != 0, NONE);
    }
    fn place_of(&self, s: &Sprite) -> u16 {
        let at = self.town_data(self.p.longs.events, 81_000);
        let way = s.frame >> self.own.town.phase_bits();
        for i in 0..4096 {
            let at = at + i * 12;
            let v = |i: usize| i32::from(self.m.u16(at + i * 2));
            let no = self.m.u16(at);
            if no == NONE {
                break;
            }
            let (w, h) = (i32::from(s.w), i32::from(s.h));
            let across = s.x + w > v(1) && s.x <= v(3);
            let down = s.y + h > v(2) && s.y < v(4);
            if w > 0 && across && down && self.m.u8(at + 10) >> way & 1 != 0 {
                return no;
            }
        }
        NONE
    }
    /// The number of the place that the player stands on.
    pub(crate) fn ask_place(&mut self) {
        let t = &self.own.town;
        let player = t
            .sprites
            .iter()
            .find(|s| s.state & PLAYER != 0)
            .filter(|_| t.listens);
        let mut no = player.map_or(NONE, |s| self.place_of(s));
        if player.is_some() {
            let t = &mut self.own.town;
            match t.places {
                Places::Once => t.listens = false,
                Places::New if no == t.last_place => no = NONE,
                Places::New => t.last_place = no,
                _ => {}
            }
        }
        self.answer_word(no.into());
    }

    // Walks to a point.

    pub(crate) fn walk_to(&mut self, no: usize, x: i32, y: i32) {
        let t = &mut self.own.town;
        let Some(&s) = t.sprites.get(no) else {
            return;
        };
        // The point is where the middle of a person goes.
        let to = (x, y - 1);
        let inside = x + 2 < t.cols && y >= 1 && y + 1 < t.rows;
        if !inside || t.solid(x, y) || !t.fits(to.0, to.1) || to == (s.x, s.y) {
            return;
        }
        let Some(steps) = t.find_way((s.x, s.y), to) else {
            return;
        };
        t.walk = Some(Walk {
            who: no,
            before: (s.state, s.command, s.times),
            steps,
        });
        let s = &mut t.sprites[no];
        s.state = s.state & CAMERA | PLAYER | SHOWN;
        (s.command, s.times) = (13, 0xff);
    }
    pub(crate) fn end_walk(&mut self) {
        self.own.town.end_walk();
    }
    pub(crate) fn walks(&self) -> bool {
        self.own.town.walk.is_some()
    }
    pub(crate) fn hurry_walk(&mut self, no: usize) {
        if let Some(s) = self.own.town.sprites.get_mut(no) {
            s.command = 15;
        }
    }
}
