//! The random dungeons of Pastel Chime Continue: rooms grow from the entrance
//! until the floor is complex enough. The kinds of rooms, their chances and
//! their pictures are the original's; the order of draws is not, since every
//! dungeon is drawn from the clock anyway.
use super::grid::{Cell, EAST, Grid, NORTH, SOUTH, WEST, beside};
use anyhow::{Result, ensure};
use crysirror_resource::legacy_stream::Mt19937_1998;

/// What may be put into a cell.
pub(crate) const ITEM: u8 = 1;
pub(crate) const ENEMY: u8 = 2;
pub(crate) const TRAP: u8 = 4;
pub(crate) const NO_TREASURE: u8 = 8;
pub(crate) const NO_MONSTER: u8 = 16;
pub(crate) const NO_TRAP: u8 = 32;
const TREASURE_ROOM: u8 = 64;

/// Pictures of walls.
const OUTER: i32 = 2;
const LEFT_OF_STAIRS: i32 = 4;
const RIGHT_OF_STAIRS: i32 = 5;
const ROUND_STAIRS_DOWN: i32 = 6;
const TREASURY: i32 = 9;
const BEHIND_STAIRS: i32 = 11;
const NEAR_EXIT: i32 = 12;

const SIDES: [usize; 4] = [NORTH, WEST, SOUTH, EAST];
fn opposite(side: usize) -> usize {
    (side + 2) % 4
}

#[derive(Clone, Debug)]
pub(crate) struct Order {
    /// The storey that is laid out; its exit leads down to the next one.
    pub(crate) floor: i32,
    pub(crate) complexity: i32,
    pub(crate) walls: i32,
    pub(crate) floors: i32,
    pub(crate) size: [i32; 2],
    /// In percent.
    pub(crate) locked: i32,
    pub(crate) seed: u32,
}

struct Builder<'a> {
    order: &'a Order,
    rng: Mt19937_1998,
    grid: Grid,
    /// Kinds of things for each cell of the storey.
    marks: Vec<u8>,
    /// Until the pictures are chosen a floor holds the number of its room.
    room: i32,
    complexity: i32,
}
/// A room: left, right, bottom, top, all inside.
#[derive(Clone, Copy)]
struct Room {
    x: [i32; 2],
    y: [i32; 2],
}
impl Room {
    fn all(self) -> impl Iterator<Item = [i32; 2]> {
        (self.y[0]..=self.y[1]).flat_map(move |y| (self.x[0]..=self.x[1]).map(move |x| [x, y]))
    }
    fn turned(self, turn: bool) -> Self {
        if turn {
            Self {
                x: self.y,
                y: self.x,
            }
        } else {
            self
        }
    }
}
/// A place or a side of a room that is looked at with its axes swapped.
fn place(turn: bool, [x, y]: [i32; 2]) -> [i32; 2] {
    if turn { [y, x] } else { [x, y] }
}
fn side(turn: bool, side: usize) -> usize {
    if turn {
        [EAST, SOUTH, WEST, NORTH][side]
    } else {
        side
    }
}
fn middle([a, b]: [i32; 2]) -> i32 {
    (a + b) / 2
}

impl Builder<'_> {
    fn between(&mut self, a: i32, b: i32) -> i32 {
        let (low, high) = (a.min(b), a.max(b));
        (self.rng.next_u32() % (high - low + 1) as u32) as i32 + low
    }
    fn coin(&mut self) -> bool {
        self.between(0, 1) == 1
    }
    fn cell(&mut self, [x, y]: [i32; 2]) -> &mut Cell {
        &mut self.grid[[x, self.order.floor, y]]
    }
    fn see(&self, [x, y]: [i32; 2]) -> &Cell {
        &self.grid[[x, self.order.floor, y]]
    }
    fn floor(&self, at: [i32; 2]) -> i32 {
        self.see(at).floor
    }
    fn next_to(&self, [x, y]: [i32; 2], side: usize) -> Option<[i32; 2]> {
        let [x, _, y] = beside([x, 0, y], side);
        let [w, h] = self.order.size;
        ((0..w).contains(&x) && (0..h).contains(&y)).then_some([x, y])
    }
    /// The places that are not at the edge of the map.
    fn inner(&self) -> impl Iterator<Item = [i32; 2]> + use<> {
        let [w, h] = self.order.size;
        Room {
            x: [1, w - 2],
            y: [1, h - 2],
        }
        .all()
    }
    fn whole(&self) -> impl Iterator<Item = [i32; 2]> + use<> {
        let [w, h] = self.order.size;
        Room {
            x: [0, w - 1],
            y: [0, h - 1],
        }
        .all()
    }
    fn mark(&mut self, [x, y]: [i32; 2], mark: u8) {
        self.marks[(x + y * self.order.size[0]) as usize] |= mark;
    }
    fn unmark(&mut self, [x, y]: [i32; 2], mark: u8) {
        self.marks[(x + y * self.order.size[0]) as usize] &= !mark;
    }
    fn mark_somewhere(&mut self, mark: u8, x: [i32; 2], y: [i32; 2]) {
        let at = [self.between(x[0], x[1]), self.between(y[0], y[1])];
        self.mark(at, mark);
    }
    fn fill(&mut self, places: impl IntoIterator<Item = [i32; 2]>) {
        self.room += 1;
        for at in places {
            self.cell(at).floor = self.room;
        }
    }
    fn dig(&mut self, places: impl IntoIterator<Item = [i32; 2]>, to: i32) {
        for at in places {
            self.cell(at).floor = to;
        }
    }
    /// Gives both cells at a side the same wall or door there.
    fn both(&mut self, at: [i32; 2], side: usize, change: impl Fn(&mut Cell, usize)) {
        change(self.cell(at), side);
        if let Some(other) = self.next_to(at, side) {
            change(self.cell(other), opposite(side));
        }
    }
    fn door(&mut self, at: [i32; 2], side: usize) {
        self.both(at, side, |cell, side| {
            cell.wall[side] = -1;
            cell.door[side] = 0;
        });
    }
    fn no_door(&mut self, at: [i32; 2], side: usize) {
        self.both(at, side, |cell, side| cell.door[side] = -1);
    }
    fn taken(&self, room: Room) -> bool {
        room.all().any(|at| self.floor(at) != -1)
    }
    fn draw_side(&mut self, sides: &mut Vec<usize>) -> usize {
        let n = self.between(0, sides.len() as i32 - 1);
        sides.remove(n as usize)
    }

    /// Two corridors that cross, and four rooms.
    fn cross(&mut self, room: Room) {
        let Room { x, y } = room;
        let (cx, cy) = (middle(x), middle(y));
        self.fill(room.all().filter(|at| at[0] == cx || at[1] == cy));
        for (ys, up) in [([y[0] + 1, cy - 2], SOUTH), ([cy + 2, y[1] - 1], NORTH)] {
            for (xs, across) in [([x[0] + 1, cx - 2], WEST), ([cx + 2, x[1] - 1], EAST)] {
                if self.coin() {
                    let x = self.between(xs[0], xs[1]);
                    self.door([x, cy], up);
                } else {
                    let y = self.between(ys[0], ys[1]);
                    self.door([cx, y], across);
                }
                self.mark_somewhere(ITEM, xs, ys);
            }
        }
        self.mark([cx, cy], ENEMY | TRAP);
        self.complexity += 4;
    }
    /// Four rooms with doors in three of the walls between them.
    fn quarters(&mut self, room: Room) {
        let Room { x, y } = room;
        let px = self.between(middle(x) - 1, middle(x));
        let py = self.between(middle(y) - 1, middle(y));
        self.fill(
            Room {
                x: [x[0], px],
                y: [y[0], py],
            }
            .all(),
        );
        self.fill(
            Room {
                x: [px + 1, x[1]],
                y: [py + 1, y[1]],
            }
            .all(),
        );
        let (west, east) = ([x[0] + 1, px - 1], [px + 2, x[1] - 1]);
        let (south, north) = ([y[0] + 1, py - 1], [py + 2, y[1] - 1]);
        let mut walls = SIDES.to_vec();
        for _ in 0..3 {
            match self.draw_side(&mut walls) {
                0 => {
                    let x = self.between(west[0], west[1]);
                    self.door([x, py], NORTH);
                }
                1 => {
                    let x = self.between(east[0], east[1]);
                    self.door([x, py], NORTH);
                }
                2 => {
                    let y = self.between(south[0], south[1]);
                    self.door([px, y], EAST);
                }
                _ => {
                    let y = self.between(north[0], north[1]);
                    self.door([px, y], EAST);
                }
            }
        }
        for ys in [[y[0] + 1, py - 1], [py + 1, y[1] - 1]] {
            for xs in [[x[0] + 1, px - 1], [px + 1, x[1] - 1]] {
                self.mark_somewhere(ITEM, xs, ys);
            }
        }
        self.complexity += 4;
    }
    /// A room within a room.
    fn nested(&mut self, room: Room) {
        let Room { x, y } = room;
        self.fill(
            Room {
                x: [x[0] + 1, x[1] - 1],
                y: [y[0] + 1, y[1] - 1],
            }
            .all(),
        );
        let mut sides = SIDES.to_vec();
        for _ in 0..self.between(1, 4) {
            let side = self.draw_side(&mut sides);
            // The door is on the outer corridor and leads inwards.
            let at = match side {
                NORTH => [self.between(x[0] + 2, x[1] - 2), y[0]],
                WEST => [x[1], self.between(y[0] + 2, y[1] - 2)],
                SOUTH => [self.between(x[0] + 2, x[1] - 2), y[1]],
                _ => [x[0], self.between(y[0] + 2, y[1] - 2)],
            };
            self.door(at, side);
        }
        for at in (Room {
            x: [x[0] + 2, x[1] - 2],
            y: [y[0] + 2, y[1] - 2],
        })
        .all()
        {
            match self.between(0, 2) {
                0 => self.mark(at, ITEM | ENEMY | TRAP),
                1 => self.mark(at, ITEM),
                _ => {}
            }
        }
        for at in [[x[0], y[0]], [x[1], y[0]], [x[0], y[1]], [x[1], y[1]]] {
            if self.coin() {
                self.mark(at, ENEMY | TRAP);
            }
        }
        self.complexity += 1;
    }
    /// Two rooms on one side: west, east, or with `turn` south, north.
    fn half(&mut self, room: Room, turn: bool, far: bool) {
        let Room { x, y } = room.turned(turn);
        let split = (x[0] + i32::from(!far) + x[1]) / 2;
        let between = self.between(middle(y), (y[0] + y[1] + 1) / 2);
        let xs = if far { [split, x[1]] } else { [x[0], split] };
        for ys in [[y[0], between - 1], [between, y[1]]] {
            self.fill(Room { x: xs, y: ys }.turned(turn).all());
        }
        let out = side(turn, if far { WEST } else { EAST });
        for ys in [[y[0] + 1, between - 2], [between + 1, y[1] - 1]] {
            let y = self.between(ys[0], ys[1]);
            self.door(place(turn, [split, y]), out);
        }
        let xs = if far {
            [split + 1, x[1] - 1]
        } else {
            [x[0] + 1, split - 1]
        };
        for ys in [[y[0] + 1, between - 1], [between + 1, y[1] - 1]] {
            let at = [self.between(xs[0], xs[1]), self.between(ys[0], ys[1])];
            self.mark(place(turn, at), ITEM);
        }
        self.complexity += 3;
    }
    /// A corridor through the room from west to east, or with `turn` across.
    fn corridor(&mut self, room: Room, turn: bool) {
        let Room { x, y } = room.turned(turn);
        let (cx, cy) = (middle(x), middle(y));
        self.fill((x[0]..=x[1]).map(|x| place(turn, [x, cy])));
        for (near, out, always) in [
            ([y[0], cy - 1], SOUTH, false),
            ([cy + 1, y[1]], NORTH, true),
        ] {
            let out = side(turn, out);
            let row = middle([near[0].min(near[1]), near[1]]);
            let split = (x[1] - x[0] + 1 > 5).then(|| self.between(cx - 1, cx));
            let doors = match split {
                Some(split) => {
                    self.fill(
                        Room {
                            x: [x[0], split],
                            y: near,
                        }
                        .turned(turn)
                        .all(),
                    );
                    vec![[x[0] + 1, split - 1], [split + 2, x[1] - 1]]
                }
                None => vec![[x[0] + 1, x[1] - 1]],
            };
            self.complexity += doors.len() as i32;
            for xs in doors {
                let x = self.between(xs[0], xs[1]);
                self.door(place(turn, [x, cy]), out);
            }
            for x in x[0] + 1..x[1] {
                if Some(x) != split && (always || split.is_none() || self.coin()) {
                    self.mark(place(turn, [x, row]), ITEM);
                }
            }
        }
    }
    /// A smaller room in one of the corners.
    fn corner(&mut self, room: Room) {
        let Room { x, y } = room;
        let (east, north) = (self.coin(), self.coin());
        let half = |[a, b]: [i32; 2], far: bool| {
            if far {
                [(a + b) / 2, b]
            } else {
                [a, (a + 1 + b) / 2]
            }
        };
        let (xs, ys) = (half(x, east), half(y, north));
        self.fill(Room { x: xs, y: ys }.all());
        if self.coin() {
            let y = self.between(ys[0] + 1, ys[1] - 1);
            let (x, side) = if east { (xs[0], WEST) } else { (xs[1], EAST) };
            self.door([x, y], side);
        } else {
            let x = self.between(xs[0] + 1, xs[1] - 1);
            let (y, side) = if north {
                (ys[0], SOUTH)
            } else {
                (ys[1], NORTH)
            };
            self.door([x, y], side);
        }
        self.mark_somewhere(
            ITEM | ENEMY | TRAP,
            [xs[0] + 1, xs[1] - 1],
            [ys[0] + 1, ys[1] - 1],
        );
        self.complexity += 2;
    }
    /// Winding passages.
    fn winding(&mut self, room: Room) {
        let (turn, flip) = (self.coin(), self.coin());
        let Room { x, y } = room.turned(turn);
        let (cx, cy) = (middle(x), middle(y));
        let at = |x: i32, up: i32| place(turn, [x, if flip { y[1] - up } else { y[0] + up }]);
        let height = y[1] - y[0];
        let lower = if flip { y[1] - cy } else { cy - y[0] };
        self.dig((x[0]..x[1]).map(|x| at(x, 1)), -1);
        self.dig((x[0] + 1..=x[1]).map(|x| at(x, height - 1)), -1);
        self.dig((0..lower).map(|up| at(x[0], up)), -1);
        self.dig((lower + 1..=height).map(|up| at(x[1], up)), -1);
        self.mark(at(x[0], height), ENEMY | TRAP);
        self.mark(at(x[1], 0), ENEMY | TRAP);
        for up in 2..=height - 2 {
            self.mark(at(cx, up), ENEMY | TRAP);
        }
        let one = if self.coin() { TRAP } else { ENEMY };
        self.mark(at(cx, lower), one);
        self.complexity += 2;
    }
    fn add_room(&mut self, room: Room, from: usize) {
        let (w, h) = (room.x[1] - room.x[0] + 1, room.y[1] - room.y[0] + 1);
        let center = [middle(room.x), middle(room.y)];
        self.fill(room.all());
        if w > 3 && h > 3 {
            let large = w > 5 && h > 5;
            if large && self.between(0, 2) == 0 {
                return self.cross(room);
            }
            return match self.between(0, 3) {
                0 | 1 => match from {
                    WEST | EAST if h > 6 => self.corridor(room, false),
                    NORTH | SOUTH if w > 6 => self.corridor(room, true),
                    _ if self.coin() => self.winding(room),
                    _ => self.corner(room),
                },
                2 if large => self.quarters(room),
                2 => self.nested(room),
                _ => {
                    let far = self.coin();
                    self.half(room, w > h, far);
                }
            };
        }
        if w > 2 && h > 2 {
            if w == h {
                self.mark(center, ITEM | TREASURE_ROOM);
            } else if w > 4 || h > 4 || self.coin() {
                // Only a cross of ways stays.
                self.dig(
                    room.all()
                        .filter(|at| at[0] != center[0] && at[1] != center[1]),
                    -2,
                );
                self.mark(center, ENEMY | TRAP);
            }
        }
        self.complexity += 1;
    }
    /// Puts a new room behind a side of a cell, and more behind that one.
    fn grow(&mut self, from: [i32; 2], side: usize) {
        if self.complexity >= self.order.complexity + 5 {
            return;
        }
        let (wide, long) = (self.between(1, 3), self.between(1, 3) * 2);
        let [x, y] = from;
        let (across_x, across_y) = ([x - wide, x + wide], [y - wide, y + wide]);
        let room = match side {
            NORTH => Room {
                x: across_x,
                y: [y + 1, y + 1 + long],
            },
            SOUTH => Room {
                x: across_x,
                y: [y - 1 - long, y - 1],
            },
            WEST => Room {
                x: [x - 1 - long, x - 1],
                y: across_y,
            },
            _ => Room {
                x: [x + 1, x + 1 + long],
                y: across_y,
            },
        };
        let [w, h] = self.order.size;
        if room.x[0] <= 0 || room.y[0] <= 0 || room.x[1] > w - 2 || room.y[1] > h - 2 {
            return;
        }
        if !self.taken(room) {
            self.door(from, side);
            self.add_room(room, side);
            let mut sides = SIDES.to_vec();
            while !sides.is_empty() {
                let next = self.draw_side(&mut sides);
                let at = match next {
                    NORTH => [middle(room.x), room.y[1]],
                    WEST => [room.x[0], middle(room.y)],
                    SOUTH => [middle(room.x), room.y[0]],
                    _ => [room.x[1], middle(room.y)],
                };
                if next != opposite(side) {
                    self.grow(at, next);
                }
            }
            return;
        }
        // Something is there already: perhaps a door to it.
        let lone = [(side + 1) % 4, (side + 3) % 4].into_iter().all(|n| {
            self.next_to(from, n)
                .is_none_or(|at| self.see(at).door[side] == -1)
        });
        let there = self
            .next_to(from, side)
            .is_some_and(|at| self.floor(at) != -1);
        if there && lone && self.coin() {
            self.door(from, side);
        }
    }
    /// The only side of a cell that has a floor beyond it.
    fn end_of_way(&self, at: [i32; 2]) -> Option<usize> {
        let open = |side: &usize| {
            self.next_to(at, *side)
                .is_some_and(|at| self.floor(at) != -1)
        };
        let mut sides = SIDES.into_iter().filter(open);
        sides
            .next()
            .filter(|_| self.floor(at) != -1 && sides.next().is_none())
    }
    /// Lets ways that lead nowhere reach something or takes them back.
    fn tidy_ways(&mut self) {
        for start in self.inner() {
            let Some(back) = self.end_of_way(start) else {
                continue;
            };
            let room = self.floor(start);
            let inside = |[x, y]: [i32; 2]| {
                let [w, h] = self.order.size;
                (1..w - 1).contains(&x) && (1..h - 1).contains(&y)
            };
            if self.between_ways() {
                let mut way = Vec::new();
                let mut at = self.next_to(start, opposite(back)).filter(|at| inside(*at));
                while let Some(next) = at.filter(|at| self.floor(*at) == -1) {
                    way.push(next);
                    at = self.next_to(next, opposite(back)).filter(|at| inside(*at));
                }
                if at.is_some() {
                    self.dig(way, room);
                }
                continue;
            }
            let mut at = Some(start);
            while let Some(here) = at.filter(|at| inside(*at) && self.floor(*at) == room) {
                let narrow = [(back + 1) % 4, (back + 3) % 4].into_iter().all(|side| {
                    let other = self.next_to(here, side).map(|at| self.floor(at));
                    other != Some(room) && self.see(here).door[side] == -1
                });
                if !narrow {
                    break;
                }
                self.cell(here).floor = -1;
                at = self.next_to(here, back);
            }
        }
    }
    fn between_ways(&mut self) -> bool {
        self.between(0, 3) == 0
    }
    /// Small rooms with something good at the ends of ways.
    fn add_treasuries(&mut self) {
        for at in self.inner() {
            let Some(back) = self.end_of_way(at) else {
                continue;
            };
            let on = opposite(back);
            let [x, y] = at;
            let ([dx, _, dy], [w, h]) = (beside([0; 3], on), self.order.size);
            let center = [x + 2 * dx, y + 2 * dy];
            let room = Room {
                x: [center[0] - 1, center[0] + 1],
                y: [center[1] - 1, center[1] + 1],
            };
            let fits = room.x[0] >= 0 && room.y[0] >= 0 && room.x[1] < w - 1 && room.y[1] < h - 1;
            if fits && !self.taken(room) {
                self.fill(room.all());
                self.door(at, on);
                self.mark(center, ITEM | TREASURE_ROOM);
                self.complexity += 1;
            }
        }
    }
    fn add_walls(&mut self) {
        for at in self.whole() {
            let picture = [7, 8, 10, 0, 0, 0][self.between(0, 5) as usize];
            let here = self.floor(at);
            for side in SIDES {
                let beyond = self.next_to(at, side);
                let other = beyond.map_or(-1, |at| self.floor(at));
                if here == -1 {
                    if let Some(beyond) = beyond.filter(|_| other != -1) {
                        let cell = self.cell(at);
                        (cell.wall[side], cell.door[side]) = (OUTER, -1);
                        let cell = self.cell(beyond);
                        (cell.wall[opposite(side)], cell.door[opposite(side)]) = (picture, -1);
                    }
                } else if self.see(at).door[side] == -1 && (beyond.is_none() || other != here) {
                    self.cell(at).wall[side] = picture;
                }
            }
        }
        // Nothing stands between two places in the rock.
        for at in self
            .whole()
            .filter(|at| self.floor(*at) == -1)
            .collect::<Vec<_>>()
        {
            for side in [NORTH, EAST] {
                if self
                    .next_to(at, side)
                    .is_some_and(|at| self.floor(at) == -1)
                {
                    self.both(at, side, |cell, side| {
                        (cell.wall[side], cell.door[side]) = (-1, -1)
                    });
                }
            }
        }
    }
    /// A cell with walls on three sides gets a door in one of them.
    fn open_ends(&mut self) {
        for at in self.whole() {
            for open in SIDES {
                let cell = self.see(at);
                let end = cell.floor != -1
                    && SIDES
                        .into_iter()
                        .all(|side| (cell.wall[side] == -1) == (side == open));
                if !end {
                    continue;
                }
                let leads = |side: usize| {
                    self.next_to(at, side)
                        .is_some_and(|at| self.floor(at) != -1)
                };
                let lone = |side: usize| {
                    [open, opposite(open)].into_iter().all(|n| {
                        self.next_to(at, n)
                            .is_none_or(|at| self.see(at).door[side] == -1)
                    })
                };
                let straight = opposite(open);
                let turns = if open % 2 == 0 {
                    [WEST, EAST]
                } else {
                    [SOUTH, NORTH]
                };
                let side = if leads(straight) {
                    Some(straight)
                } else {
                    turns.into_iter().find(|side| leads(*side) && lone(*side))
                };
                if let Some(side) = side {
                    self.door(at, side);
                }
            }
        }
    }
    /// Takes out doors that stand within a way.
    fn drop_doors(&mut self) {
        for at in self.whole() {
            if self.floor(at) == -1 {
                continue;
            }
            let shut = |cell: &Cell, side: usize| cell.wall[side] != -1 || cell.door[side] != -1;
            let simple = SIDES
                .into_iter()
                .filter(|side| self.see(at).wall[*side] == -1)
                .all(|side| {
                    self.next_to(at, side).is_none_or(|at| {
                        let cell = self.see(at);
                        cell.wall[(side + 1) % 4] != -1 && cell.wall[(side + 3) % 4] != -1
                    })
                });
            for side in SIDES {
                let needless = simple
                    || [NORTH, EAST].contains(&side)
                        && [Some(at), self.next_to(at, side)]
                            .into_iter()
                            .flatten()
                            .all(|at| {
                                let cell = self.see(at);
                                shut(cell, (side + 1) % 4) && shut(cell, (side + 3) % 4)
                            });
                if self.see(at).door[side] != -1 && needless {
                    self.no_door(at, side);
                }
            }
        }
    }
    fn furnish(&mut self) {
        let [w, _] = self.order.size;
        for center in self.inner() {
            let [x, y] = center;
            if self.marks[(x + y * w) as usize] & TREASURE_ROOM == 0 {
                continue;
            }
            for at in (Room {
                x: [x - 1, x + 1],
                y: [y - 1, y + 1],
            })
            .all()
            {
                let cell = self.cell(at);
                if cell.floor == -1 {
                    continue;
                }
                cell.floor = 8;
                for side in SIDES {
                    if cell.wall[side] != -1 && cell.door[side] == -1 {
                        cell.wall[side] = TREASURY;
                    }
                }
                self.mark(at, ITEM);
            }
        }
        for at in self.whole() {
            for side in SIDES {
                if self.between(0, 99) < self.order.locked && self.see(at).door[side] != -1 {
                    self.both(at, side, |cell, side| cell.lock[side] = 1);
                }
            }
        }
    }
    fn open(&self, at: [i32; 2], side: usize) -> bool {
        let cell = self.see(at);
        cell.wall[side] == -1 && cell.door[side] == -1
    }
    /// The stairs the player came by. `turn` is the side they lead up to.
    fn stairs_up(&mut self, at: [i32; 2], turn: usize) {
        let cell = self.cell(at);
        (cell.stairs, cell.stairs_turn) = (1, turn as i32);
        self.grid.start = self.next_to(at, opposite(turn)).unwrap_or(at);
        let sides = [
            ((turn + 3) % 4, RIGHT_OF_STAIRS, LEFT_OF_STAIRS),
            ((turn + 1) % 4, LEFT_OF_STAIRS, RIGHT_OF_STAIRS),
            (turn, BEHIND_STAIRS, BEHIND_STAIRS),
        ];
        for (side, inside, outside) in sides {
            if self.open(at, side) {
                self.cell(at).wall[side] = inside;
                if let Some(other) = self.next_to(at, side) {
                    self.cell(other).wall[opposite(side)] = outside;
                }
            }
        }
    }
    /// The stairs down, which are the stairs up of the storey below.
    fn stairs_down(&mut self, at: [i32; 2], turn: usize) {
        for side in SIDES.into_iter().filter(|side| *side != opposite(turn)) {
            if self.open(at, side) {
                self.both(at, side, |cell, side| cell.wall[side] = ROUND_STAIRS_DOWN);
            }
        }
        self.cell(at).floor = -1;
        let below = [at[0], self.order.floor - 1, at[1]];
        let cell = &mut self.grid[below];
        (cell.stairs, cell.stairs_turn) = (1, opposite(turn) as i32);
        for side in SIDES {
            self.grid[below].wall[side] = OUTER;
            self.grid[beside(below, side)].wall[opposite(side)] = OUTER;
        }
    }
    fn suits_exit(&self, at: [i32; 2]) -> bool {
        let cell = self.see(at);
        let near = |side: usize| self.next_to(at, side).map(|at| self.see(at));
        // It must not close a way.
        let way = |side: usize| {
            near(side).is_some_and(|c| {
                c.floor != -1 && c.wall[(side + 1) % 4] != -1 && c.wall[(side + 3) % 4] != -1
            })
        };
        let walls = cell.wall.map(|w| w != -1);
        let [x, y] = at;
        let mut round = Room {
            x: [x - 1, x + 1],
            y: [y - 1, y + 1],
        }
        .all();
        cell.floor != -1
            && !SIDES.into_iter().any(way)
            && cell.door == [-1; 4]
            && !(walls[WEST] == walls[EAST]
                && walls[NORTH] == walls[SOUTH]
                && walls[WEST] != walls[NORTH])
            && round.all(|at| self.see(at).stairs == -1)
    }
    fn add_exit(&mut self) -> bool {
        let places = self
            .inner()
            .filter(|at| self.suits_exit(*at))
            .collect::<Vec<_>>();
        if places.is_empty() {
            return false;
        }
        let at = places[self.between(0, places.len() as i32 - 1) as usize];
        let ways = SIDES.into_iter().filter(|side| {
            let row = [
                Some(at),
                self.next_to(at, (side + 1) % 4),
                self.next_to(at, (side + 3) % 4),
            ];
            row.into_iter()
                .flatten()
                .all(|at| self.see(at).wall[*side] == -1)
        });
        let ways = ways.map(opposite).collect::<Vec<_>>();
        if ways.is_empty() {
            return false;
        }
        let turn = ways[self.between(0, ways.len() as i32 - 1) as usize];
        let cell = self.cell(at);
        for side in [EAST, NORTH] {
            if cell.wall[side] != -1 {
                cell.wall[side] = NEAR_EXIT;
            }
        }
        self.stairs_down(at, turn);
        self.grid.exit = at;
        true
    }
    /// Whether the layout came out well enough.
    fn build(&mut self) -> bool {
        let [w, h] = self.order.size;
        let entry = [self.between(3, w - 4), self.between(3, h - 4)];
        let round = |[x, y]: [i32; 2]| {
            Room {
                x: [x - 1, x + 1],
                y: [y - 1, y + 1],
            }
            .all()
        };
        self.complexity += 1;
        self.fill(round(entry));
        let mut sides = SIDES.to_vec();
        for _ in 0..2 {
            let side = self.draw_side(&mut sides);
            if let Some(at) = self.next_to(entry, side) {
                self.grow(at, side);
            }
        }
        for at in self.inner() {
            let cell = self.cell(at);
            cell.floor = cell.floor.max(-1);
        }
        self.tidy_ways();
        self.add_treasuries();
        self.add_walls();
        for at in self.whole() {
            if self.floor(at) != -1 {
                self.cell(at).floor = [1, 10, 11, 12][self.between(0, 3) as usize];
            }
        }
        self.open_ends();
        self.drop_doors();
        self.furnish();
        let quiet = NO_TREASURE | NO_MONSTER | NO_TRAP;
        for at in round(entry) {
            self.mark(at, quiet);
        }
        self.cell(entry).floor = 3;
        let turn = self.between(0, 3) as usize;
        self.stairs_up(entry, turn);
        if !self.add_exit() {
            return false;
        }
        let exit = self.grid.exit;
        for at in round(exit).filter(|at| *at != exit) {
            if self.floor(at) == -1 {
                self.cell(at).floor = 3;
                self.mark(at, quiet);
            }
        }
        for at in self.whole() {
            if self.floor(at) == -1 || at == exit || at == self.grid.start {
                self.unmark(at, ITEM | ENEMY | TRAP);
            }
        }
        self.complexity >= (self.order.complexity + 5).min(35)
    }
}

/// A new dungeon of three storeys and what may lie in each cell of the chosen one.
pub(crate) fn generate(order: &Order) -> Result<(Grid, Vec<u8>)> {
    let [w, h] = order.size;
    ensure!(
        (8..=128).contains(&w) && (8..=128).contains(&h),
        "a random dungeon of {w} by {h} cells"
    );
    ensure!(
        (1..3).contains(&order.floor),
        "a random dungeon on storey {}",
        order.floor
    );
    ensure!(
        order.walls == 1 && order.floors == 1,
        "unknown kinds of walls {} or floors {}",
        order.walls,
        order.floors
    );
    let mut rng = Mt19937_1998::new(order.seed | 1);
    for _ in 0..2000 {
        let seed = rng.next_u32();
        let mut builder = Builder {
            order,
            rng: Mt19937_1998::new(seed | 1),
            grid: Grid::new([w, 3, h]),
            marks: vec![0; (w * h) as usize],
            room: 0,
            complexity: 0,
        };
        if builder.build() {
            return Ok((builder.grid, builder.marks));
        }
    }
    anyhow::bail!(
        "no random dungeon of complexity {} fits {w} by {h} cells",
        order.complexity
    )
}
