//! System 0x26 (0x403a70). The script builds the first 40 bytes of the
//! field header. The C5 file supplies the remaining offsets and actor data.
//! Positions, movement cursors and visibility remain in script memory.
use super::*;
use std::collections::VecDeque;

const BASE: usize = BASES[1];
const NONE: u16 = u16::MAX;
const DIR: [(i32, i32); 4] = [(0, -1), (0, 1), (-1, 0), (1, 0)];
type Point = (i32, i32);

#[derive(Default)]
pub(super) struct Field {
    tiles: Vec<[u16; 4]>,
    shown: Vec<[u16; 4]>,
    history: [(Point, u8); 10],
    last: [u16; 3],
    route: VecDeque<usize>,
    random: u8,
}
#[derive(Clone, Copy)]
struct Layout {
    h: usize,
    map: usize,
    actors: usize,
    size: Point,
    scroll: Point,
    view: Point,
    origin: Point,
}

impl Vm<'_> {
    fn pair(&self, p: usize) -> Point {
        (self.word(p).into(), self.word(p + 2).into())
    }
    fn pair_set(&mut self, p: usize, (x, y): Point) {
        self.put(p, x as u16);
        self.put(p + 2, y as u16);
    }
    fn field_ptr(&self, p: usize) -> usize {
        BASE + self.word(p) as usize
    }
    fn layout(&self) -> Layout {
        let h = BASE + self.sys(5) as usize;
        let (x, y) = self.pair(h + 10);
        Layout {
            h,
            map: self.field_ptr(h),
            actors: self.field_ptr(h + 46),
            size: self.pair(h + 30),
            scroll: self.pair(h + 26),
            view: self.pair(h + 14),
            origin: (16 * x, y),
        }
    }
    fn actor_end(&self, l: Layout) -> R<usize> {
        (l.actors..BASE + 65536)
            .step_by(16)
            .find(|&p| self.m[p] == 255)
            .ok_or_else(|| bad("unterminated field actor list"))
    }
    fn field_tiles(&mut self, l: Layout) -> R {
        let (w, h) = l.view;
        if w <= 0 || h <= 0 || w > 40 || h > 25 {
            return Err(bad("invalid field viewport"));
        }
        self.field.tiles.clear();
        for y in 0..h {
            for x in 0..w {
                let id = l
                    .tile((x + l.scroll.0, y + l.scroll.1))
                    .map_or(0, |p| self.word(p));
                self.field.tiles.push([id, 0, 0, 0]);
            }
        }
        Ok(())
    }
    fn overlays(&mut self, l: Layout) -> R {
        l.check(&self.field.tiles)?;
        for a in (l.actors..self.actor_end(l)?).step_by(16) {
            if self.m[a] & 0x82 != 2 {
                continue;
            }
            let (x, y) = self.pair(a + 1);
            let frames = self.field_ptr(l.h + 42) + 8 * self.m[a + 6] as usize;
            let pose = self.m[frames + self.m[a + 10] as usize];
            let sprite = self.field_ptr(self.field_ptr(l.h + 40) + 2 * pose as usize);
            let (w, h) = self.pair(sprite);
            if w > 40 || h > 25 {
                return Err(bad("invalid actor dimensions"));
            }
            self.m[a + 11] = w as u8;
            self.m[a + 12] = h as u8;
            for j in 0..h {
                for i in 0..w {
                    let (tx, ty) = (x + i - l.scroll.0, y + j - l.scroll.1);
                    if (0..l.view.0).contains(&tx) && (0..l.view.1).contains(&ty) {
                        let tile = self
                            .word(sprite + 4 + 2 * (j * w + i) as usize)
                            .wrapping_add(1);
                        let layers = &mut self.field.tiles[(ty * l.view.0 + tx) as usize];
                        if let Some(slot) = layers[1..].iter_mut().find(|s| **s == 0) {
                            *slot = tile;
                        }
                    }
                }
            }
        }
        Ok(())
    }
    // 0x403eff. Background bit 3 marks foreground scenery. On the sprite
    // sheet the same bit passes through the underlying pixel.
    fn draw_field(&mut self, l: Layout, full: bool) -> R {
        l.check(&self.field.tiles)?;
        let gfx = &mut self.e.gfx;
        let (screens, sheets) = gfx.surfaces.split_at_mut(2);
        let screen = &mut screens[0];
        let base = &sheets[0];
        let actors = &sheets[1];
        let (w, h) = l.view;
        if l.origin.0 + 16 * w > screen.w || l.origin.1 + 16 * h > screen.h {
            return Err(bad("field outside screen"));
        }
        for (k, &layers) in self.field.tiles.iter().enumerate() {
            if !full && self.field.shown.get(k) == Some(&layers) {
                continue;
            }
            let x = l.origin.0 + (k as i32 % w) * 16;
            let y = l.origin.1 + (k as i32 / w) * 16;
            let sample = |id: u16| {
                let i = i32::from(id & 0xfff);
                ((i % 40) * 16, (i / 40) * 16)
            };
            let (bx, by) = sample(layers[0]);
            for j in 0..16 {
                for i in 0..16 {
                    let p = &mut screen.px[((y + j) * screen.w + x + i) as usize];
                    let bg = base.at(bx + i, by + j);
                    let mut color = bg & 7;
                    if layers[1] == 0 {
                        if !full {
                            color |= *p & 8
                        }
                    } else if bg & 8 == 0 {
                        for &id in &layers[1..] {
                            if id == 0 {
                                break;
                            }
                            let (sx, sy) = sample(id - 1);
                            let s = actors.at(sx + i, sy + j);
                            color = (if s & 8 != 0 { color } else { 0 }) | (s & 7);
                        }
                    }
                    *p = color;
                }
            }
            gfx.dirty = true;
        }
        self.field.shown.clone_from(&self.field.tiles);
        Ok(())
    }

    fn trigger(&self, l: Layout, a: usize) -> R<u16> {
        let (x, y) = self.pair(a + 1);
        for p in (self.field_ptr(l.h + 48)..BASE + 65536).step_by(10) {
            if self.word(p) == NONE {
                return Ok(NONE);
            }
            let (left, top) = self.pair(p);
            let (right, bottom) = self.pair(p + 4);
            if (left..=right).contains(&x) && (top..=bottom).contains(&y) {
                return Ok(self.word(p + 8));
            }
        }
        Err(bad("unterminated map triggers"))
    }
    fn facing(&self, l: Layout, a: usize) -> R<u16> {
        if self.m[a] & 16 != 0 {
            return Ok(NONE);
        }
        let (mut x, mut y) = self.pair(a + 1);
        let (mut w, mut h) = self.actor_size(a);
        match self.m[a + 10] >> 1 {
            0 => {
                y -= 1;
                h = 1
            }
            1 => {
                y += h;
                h = 1
            }
            2 => {
                x -= 1;
                w = 1
            }
            _ => {
                x += w;
                w = 1
            }
        }
        for (id, b) in (l.actors..self.actor_end(l)?).step_by(16).enumerate() {
            if b == a || id == 1 || id == 2 || self.m[b] & 0xa2 != 2 {
                continue;
            }
            let (u, v) = self.pair(b + 1);
            let (bw, bh) = self.actor_size(b);
            if u < x + w && x < u + bw && v < y + h && y < v + bh {
                return Ok(id as u16);
            }
        }
        Ok(NONE)
    }
    fn actor_size(&self, a: usize) -> Point {
        (self.m[a + 11].max(1).into(), self.m[a + 12].max(1).into())
    }
    fn events(&mut self, l: Layout) -> R<u16> {
        let actor = self.facing(l, l.actors)?;
        let zone = self.trigger(l, l.actors)?;
        let dir = u16::from(self.m[l.actors + 10] >> 1);
        let [old_dir, old_actor, old_zone] = self.field.last;
        self.field.last[0] = dir;
        self.field.last[1] = actor;
        if actor != NONE && actor != old_actor {
            return Ok(actor);
        }
        self.field.last[2] = zone;
        if zone != NONE && (zone != old_zone || dir != old_dir) {
            return Ok(zone.wrapping_add(50));
        }
        Ok(NONE)
    }
    fn walkable(&self, l: Layout, (x, y): Point, (w, h): Point, ignore: bool) -> bool {
        if x < 0 || y < 0 || x + w > l.size.0 || y + h > l.size.1 {
            return false;
        }
        ignore
            || (0..w).all(|i| {
                l.tile((x + i, y + h - 1))
                    .is_some_and(|p| self.word(p) & 0x8000 == 0)
            })
    }
    fn step_actor(&mut self, l: Layout, a: usize, dir: usize) -> R<bool> {
        let (x, y) = self.pair(a + 1);
        let (dx, dy) = DIR[dir];
        let (w, h) = self.actor_size(a);
        self.m[a + 10] = (dir as u8 * 2) | (self.m[a + 10] & 1);
        if self.facing(l, a)? != NONE {
            return Ok(false);
        }
        let (nx, ny) = (x + dx, y + dy);
        if !self.walkable(l, (nx, ny), (w, h), self.m[a] & 8 != 0) {
            return Ok(false);
        }
        self.pair_set(a + 1, (nx, ny));
        if self.m[a] & 4 != 0 {
            let (mut sx, mut sy) = self.pair(l.h + 26);
            let (left, top) = self.pair(l.h + 2);
            let (right, bottom) = self.pair(l.h + 6);
            let (mx, my) = self.pair(l.h + 18);
            let (rx, ry) = self.pair(l.h + 22);
            if dx < 0 && nx - sx < mx && sx > left {
                sx -= 1
            }
            if dy < 0 && ny - sy < my && sy > top {
                sy -= 1
            }
            if dx > 0 && nx + w - sx + rx > l.view.0 && sx + l.view.0 <= right {
                sx += 1
            }
            if dy > 0 && ny + h - sy + ry > l.view.1 && sy + l.view.1 <= bottom {
                sy += 1
            }
            self.pair_set(l.h + 26, (sx, sy));
        }
        Ok(true)
    }
    // Build the route from walkable feet cells. Replanning is explicit so a
    // new destination or a manual step can cancel the previous route.
    fn route(&mut self, l: Layout, a: usize, target: Point) -> bool {
        self.field.route.clear();
        let start = self.pair(a + 1);
        let size = self.actor_size(a);
        if l.tile(start).is_none() || !self.walkable(l, target, size, false) {
            return false;
        }
        let mut prev = vec![usize::MAX; (l.size.0 * l.size.1) as usize];
        let index = |(x, y): Point| (x + y * l.size.0) as usize;
        let mut q = VecDeque::from([start]);
        prev[index(start)] = 4;
        while let Some(p) = q.pop_front() {
            if p == target {
                let mut now = p;
                while now != start {
                    let dir = prev[index(now)];
                    self.field.route.push_front(dir);
                    now = (now.0 - DIR[dir].0, now.1 - DIR[dir].1);
                }
                return true;
            }
            for (dir, (dx, dy)) in DIR.into_iter().enumerate() {
                let n = (p.0 + dx, p.1 + dy);
                if self.walkable(l, n, size, false) && prev[index(n)] == usize::MAX {
                    prev[index(n)] = dir;
                    q.push_back(n)
                }
            }
        }
        false
    }
    fn manual(&mut self, l: Layout, a: usize) -> R {
        let before = (self.pair(a + 1), self.m[a + 10]);
        let (x, y) = self.e.pointer();
        let [left, right] = self.e.buttons();
        let (px, py) = (
            l.origin.0 + 16 * (before.0.0 - l.scroll.0),
            l.origin.1 + 16 * (before.0.1 - l.scroll.1),
        );
        let mut moves = Vec::new();
        if left {
            if (px - 48..=px + 80).contains(&x) && y < py {
                moves.push(0)
            } else if (px - 48..=px + 80).contains(&x) && y > py + 32 {
                moves.push(1)
            } else if (py - 48..=py + 80).contains(&y) && x < px {
                moves.push(2)
            } else if (py - 48..=py + 80).contains(&y) && x > px + 32 {
                moves.push(3)
            }
        } else {
            for (key, id) in [
                (Key::Left, 2),
                (Key::Right, 3),
                (Key::Up, 0),
                (Key::Down, 1),
            ] {
                if self.e.held(key) {
                    moves.push(id)
                }
            }
        }
        if !moves.is_empty() {
            self.field.route.clear()
        } else {
            if right && self.field.route.is_empty() && x >= l.origin.0 && y >= l.origin.1 {
                let tx = (x - l.origin.0) / 16;
                let ty = (y - l.origin.1) / 16;
                if tx < l.view.0 && ty < l.view.1 {
                    self.route(l, a, (tx + l.scroll.0, ty + l.scroll.1));
                }
            }
            if let Some(dir) = self.field.route.pop_front() {
                moves.push(dir)
            }
        }
        let mut moved = false;
        for dir in moves {
            if self.step_actor(l, a, dir)? {
                moved = true
            } else if !self.field.route.is_empty() {
                self.field.route.clear()
            } else {
                // 0x4047f7 and 0x404b55 slide along the open side of a corner.
                let (x, y) = self.pair(a + 1);
                let (dx, dy) = DIR[dir];
                for side in if dir < 2 { [2, 3] } else { [0, 1] } {
                    let (sx, sy) = DIR[side];
                    if self.walkable(l, (x + dx + sx, y + dy + sy), self.actor_size(a), false)
                        && self.step_actor(l, a, side)?
                    {
                        moved = true;
                        break;
                    }
                }
            }
        }
        if moved {
            self.m[a + 10] ^= 1;
            self.field.history.copy_within(0..9, 1);
            self.field.history[0] = before;
        }
        Ok(())
    }
    fn advance_actors(&mut self, l: Layout) -> R {
        for a in (l.actors..self.actor_end(l)?).step_by(16) {
            if self.m[a] & 0x81 != 1 {
                continue;
            }
            if self.m[a + 14] == 0 {
                let list = self.field_ptr(l.h + 44);
                let start = self.field_ptr(list + 2 * self.m[a + 7] as usize);
                if self.m[start + self.m[a + 8] as usize] == 255 {
                    self.m[a + 8] = 0
                }
                let op = self.m[start + self.m[a + 8] as usize];
                self.m[a + 8] = self.m[a + 8].wrapping_add(1);
                let (mut code, n) = (op >> 4, op & 15);
                match code {
                    15 => {
                        match n {
                            0..=7 => self.m[a + 10] = n,
                            8 => self.m[a] |= 2,
                            9 => self.m[a] &= !2,
                            _ => {}
                        }
                        continue;
                    }
                    12 => {
                        let &(p, frame) = self
                            .field
                            .history
                            .get(n as usize)
                            .ok_or_else(|| bad("invalid follower delay"))?;
                        self.pair_set(a + 1, p);
                        self.m[a + 10] = frame;
                        continue;
                    }
                    14 => {
                        let r = self.field.random;
                        self.field.random = ((r << 2) | (r >> 7)).wrapping_add(r).wrapping_add(1);
                        code = 1 + (self.field.random & 3)
                    }
                    _ => {}
                }
                self.m[a + 13] = code;
                self.m[a + 14] = n.max(1);
            }
            if self.m[a + 14] != 15 {
                self.m[a + 14] -= 1
            }
            let code = self.m[a + 13];
            match code {
                1..=4 => {
                    self.step_actor(l, a, usize::from(code - 1))?;
                }
                5 => {}
                6 => {
                    self.manual(l, a)?;
                    continue;
                }
                7 => continue,
                8..=11 => {
                    self.step_actor(l, a, 2 + usize::from(code & 1))?;
                    self.step_actor(l, a, usize::from((code - 8) >> 1))?;
                }
                13 => {
                    if self.field.route.is_empty() {
                        self.route(l, a, (self.m[a + 5].into(), self.m[a + 15].into()));
                    }
                    if let Some(dir) = self.field.route.pop_front() {
                        self.step_actor(l, a, dir)?;
                    }
                }
                _ => return Err(bad(&format!("movement {code}"))),
            }
            self.m[a + 10] ^= 1;
        }
        Ok(())
    }
    pub(super) async fn field_call(&mut self, args: [u16; 16]) -> R<u16> {
        let [mode, id, n, x2, y2, dx, dy, ..] = args;
        let l = self.layout();
        let h = l.h;
        let a = BASE + ((l.actors - BASE + 16 * id as usize) & 65535);
        if matches!(mode, 4 | 5) {
            self.tracks = Default::default()
        }
        let mut result = 0;
        match mode {
            0 => {
                let size = self.pair(l.map);
                let end = l.map + 4 + 2 * size.0 as usize * size.1 as usize;
                if size.0 == 0 || size.1 == 0 || end > BASE + 65536 {
                    return Err(bad("invalid map dimensions"));
                }
                self.pair_set(h + 30, size);
                result = (end - BASE) as u16;
                self.field = Field {
                    last: [NONE; 3],
                    ..Default::default()
                };
            }
            1 => {
                let p = self.field_ptr(self.field_ptr(h + 44));
                self.m[p + 2] = 0xc1;
                self.m[p + 4] = 0xc3;
                self.field.last = [NONE; 3];
            }
            2 => self.field_tiles(l)?,
            3 => self.overlays(l)?,
            4 | 5 | 6 | 12 => {
                if mode == 12 {
                    self.advance_actors(l)?;
                }
                let l = self.layout();
                if mode == 6 || mode == 12 {
                    self.field_tiles(l)?;
                    self.overlays(l)?;
                }
                self.draw_field(l, mode == 5)?;
                if mode == 5 || mode == 12 {
                    let (x, y) = self.e.pointer();
                    result = if mode == 12
                        && self.e.buttons()[0]
                        && (248..392).contains(&x)
                        && (288..320).contains(&y)
                    {
                        0xfffe
                    } else {
                        self.events(l)?
                    };
                    if result != NONE {
                        self.e.wait_up(Key::Enter).await?
                    }
                }
            }
            7 => self.advance_actors(l)?,
            8 => result = self.trigger(l, a)?,
            9 => result = self.facing(l, a)?,
            10 | 11 => {
                let p = self.field_ptr(h + 50) + 18 * id as usize;
                if p + 18 > BASE + 65536 {
                    return Err(bad("invalid field entrance"));
                }
                if mode == 10 {
                    self.pair_set(h + 26, self.pair(p));
                    self.pair_set(l.actors + 1, self.pair(p + 4));
                    self.m[l.actors + 10] = self.m[p + 8];
                    self.field.route.clear();
                }
                let pos = self.pair(l.actors + 1);
                let pose = self.m[l.actors + 10];
                for b in [l.actors + 16, l.actors + 32] {
                    self.pair_set(b + 1, pos);
                    self.m[b + 10] = pose;
                }
                self.field.history.fill((pos, pose));
                self.m.copy_within(p + 10..p + 18, h + 2);
            }
            13 => {
                self.put(a + 7, n & 255);
                self.put(a + 13, 0);
                result = n
            }
            14 => {
                if n == 0 {
                    self.m[a] &= !128
                } else {
                    self.m[a] |= 128
                }
                result = n
            }
            15 => {
                let mut p = BASE + id as usize;
                let (w, h) = self.pair(p);
                p += 4;
                let total = w as usize * h as usize;
                if total == 0 || l.map + 4 + total * 2 > BASE + 65536 {
                    return Err(bad("invalid packed map size"));
                }
                self.pair_set(l.map, (w, h));
                let mut i = 0;
                while i < total {
                    let tile = self.word(p);
                    p += 2;
                    let len = if tile & 0x4000 != 0 {
                        p += 1;
                        self.m[p - 1] as usize
                    } else {
                        1
                    };
                    if len == 0 || i + len > total {
                        return Err(bad("invalid map run"));
                    }
                    result = tile & !0x4000;
                    for _ in 0..len {
                        self.put(l.map + 4 + i * 2, result);
                        i += 1;
                    }
                }
            }
            16 => {
                if x2 < id || y2 < n || x2 >= l.size.0 as u16 || y2 >= l.size.1 as u16 {
                    return Err(bad("invalid map copy"));
                }
                for y in n..=y2 {
                    for x in id..=x2 {
                        let src = l
                            .tile((x.into(), y.into()))
                            .ok_or_else(|| bad("invalid map source"))?;
                        let dst = l
                            .tile((
                                i32::from(dx) + i32::from(x - id),
                                i32::from(dy) + i32::from(y - n),
                            ))
                            .ok_or_else(|| bad("invalid map destination"))?;
                        result = self.word(src);
                        self.put(dst, result);
                    }
                }
            }
            30 => {
                if !self.route(l, a, (self.m[a + 5].into(), self.m[a + 15].into())) {
                    result = NONE
                }
            }
            32 => self.field.route.clear(),
            _ => return Err(bad(&format!("field command {mode}"))),
        }
        Ok(result)
    }
}
impl Layout {
    fn check(self, tiles: &[[u16; 4]]) -> R {
        if !(1..=40).contains(&self.view.0)
            || !(1..=25).contains(&self.view.1)
            || tiles.len() != (self.view.0 * self.view.1) as usize
        {
            return Err(bad("invalid field tile list"));
        }
        Ok(())
    }
    fn tile(self, (x, y): Point) -> Option<usize> {
        let (w, h) = self.size;
        if x < 0 || y < 0 || x >= w || y >= h || w as usize * h as usize > 32768 {
            return None;
        }
        let p = self.map + 4 + 2 * (x + y * w) as usize;
        (p + 2 <= BASE + 65536).then_some(p)
    }
}
