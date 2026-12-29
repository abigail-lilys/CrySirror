//! The mazes of DrawDungeon2, which come from the number of the floor alone.
use super::grid::{EAST, Grid, NORTH, SOUTH, WEST};
use std::collections::VecDeque;

/// The small sibling of the Mersenne Twister that this library uses.
pub(crate) struct Twister {
    state: [u32; 4],
    at: usize,
}
impl Twister {
    pub(crate) fn new(seed: u32) -> Self {
        let mut state = [seed; 4];
        for i in 1..4 {
            state[i] = state[i - 1].wrapping_mul(69069);
        }
        Self { state, at: 4 }
    }
    pub(crate) fn next(&mut self) -> u32 {
        if self.at == 4 {
            for i in 0..4 {
                let y = self.state[i] & 0x8000_0000 | self.state[(i + 1) % 4] & 0x7fff_ffff;
                self.state[i] =
                    self.state[(i + 3) % 4] ^ (y >> 1) ^ if y & 1 != 0 { 0x9908_b0df } else { 0 };
            }
            self.at = 0;
        }
        let mut y = self.state[self.at];
        self.at += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }
    fn fraction(&mut self) -> f32 {
        self.next() as f32 / 4_294_967_296.
    }
    fn below(&mut self, n: usize) -> usize {
        self.next() as usize % n
    }
}

const SIZE: i32 = 18;
/// Up, down, left, right on the plan.
const WAYS: [[i32; 2]; 4] = [[0, -1], [0, 1], [-1, 0], [1, 0]];

/// One letter for each place: `#` rock, `.` way, `S` start, `E` exit, `T` treasure.
struct Plan([[u8; SIZE as usize]; SIZE as usize]);
impl Plan {
    fn get(&self, [x, y]: [i32; 2]) -> u8 {
        let inside = (0..SIZE).contains(&x) && (0..SIZE).contains(&y);
        if inside {
            self.0[x as usize][y as usize]
        } else {
            b'#'
        }
    }
    fn set(&mut self, [x, y]: [i32; 2], to: u8) {
        if (0..SIZE).contains(&x) && (0..SIZE).contains(&y) {
            self.0[x as usize][y as usize] = to;
        }
    }
    fn places() -> impl Iterator<Item = [i32; 2]> {
        (0..SIZE).flat_map(|y| (0..SIZE).map(move |x| [x, y]))
    }
    fn dead_end(&self, at: [i32; 2]) -> bool {
        WAYS.iter()
            .filter(|way| self.get(step(at, **way, 1)) == b'#')
            .count()
            == 3
    }
    fn dig(&mut self, rng: &mut Twister, at: [i32; 2]) {
        self.set(at, b'.');
        let mut order = WAYS;
        for _ in 0..32 {
            let (a, b) = (rng.below(4), rng.below(4));
            order.swap(a, b);
        }
        for way in order {
            let next = step(at, way, 2);
            if next.iter().all(|n| (0..SIZE).contains(n)) && self.get(next) == b'#' {
                self.set(step(at, way, 1), b'.');
                self.dig(rng, next);
            }
        }
    }
    /// Shortens some of the dead ends.
    fn fill_ends(&mut self, rng: &mut Twister) {
        let inner = |[x, y]: &[i32; 2]| (1..SIZE - 1).contains(x) && (1..SIZE - 1).contains(y);
        let ends = Self::places()
            .filter(|at| inner(at) && self.dead_end(*at))
            .collect::<Vec<_>>();
        if ends.len() < 5 {
            return;
        }
        let mut tries = ends.len() / 2;
        tries = (tries as f32 + tries as f32 * rng.fraction()) as usize;
        if tries == ends.len() {
            tries -= 1;
        }
        let mut tried = vec![false; ends.len()];
        for _ in 0..tries {
            let end = loop {
                let end = (rng.fraction() * (ends.len() - 1) as f32) as usize;
                if !tried[end] {
                    break end;
                }
                // The last one is never drawn, so all others can be used up.
                if tried[..ends.len() - 1].iter().all(|t| *t) {
                    return;
                }
            };
            tried[end] = true;
            let start = ends[end];
            let Some(way) = WAYS
                .into_iter()
                .find(|way| self.get(step(start, *way, 1)) == b'.')
            else {
                continue;
            };
            let [dx, dy] = way;
            let mut length = 0;
            while self.get(step(start, way, length)) == b'.' {
                let at = step(start, way, length);
                if self.get(step(at, [-dy, dx], 1)) == b'.'
                    || self.get(step(at, [dy, -dx], 1)) == b'.'
                {
                    break;
                }
                length += 1;
            }
            for n in 0..(rng.fraction() * length as f32) as i32 {
                self.set(step(start, way, n), b'#');
            }
        }
    }
    fn add_halls(&mut self, rng: &mut Twister) {
        let halls = rng.next() & 3;
        let ways = Self::places()
            .filter(|at| self.get(*at) == b'.')
            .collect::<Vec<_>>();
        for _ in 0..halls {
            // The original mixes up the two directions here.
            let [y, x] = ways[rng.below(ways.len())];
            let (w, h) = ((rng.next() & 3) as i32 + 2, (rng.next() & 3) as i32 + 2);
            for dy in 0..h {
                for dx in 0..w {
                    self.set([x + dx, y + dy], b'.');
                }
            }
        }
    }
    fn place_things(&mut self, level: i32) {
        let ways = || Self::places().filter(|at| self.get(*at) == b'.');
        let mut places = ways().filter(|at| self.dead_end(*at)).collect::<Vec<_>>();
        if places.len() < 3 {
            places = ways().collect();
        }
        let mut rng = Twister::new((level.wrapping_add(0x400) | 1) as u32);
        let mut used = Vec::new();
        for sign in *b"SET" {
            let place = loop {
                let place = rng.below(places.len());
                if !used.contains(&place) {
                    break place;
                }
            };
            used.push(place);
            self.set(places[place], sign);
        }
    }
    fn new(level: i32) -> Self {
        let mut rng = Twister::new((level.wrapping_add(2).wrapping_mul(16) | 1) as u32);
        let mut plan = Self([[b'#'; SIZE as usize]; SIZE as usize]);
        plan.dig(&mut rng, [SIZE / 2; 2]);
        plan.fill_ends(&mut rng);
        plan.add_halls(&mut rng);
        plan.place_things(level);
        plan
    }
}
fn step([x, y]: [i32; 2], [dx, dy]: [i32; 2], n: i32) -> [i32; 2] {
    [x + dx * n, y + dy * n]
}

/// The floor of a maze.
pub(crate) fn generate(level: i32) -> Grid {
    let plan = Plan::new(level);
    let mut grid = Grid::new([SIZE, 1, SIZE]);
    let mut rng = Twister::new((level.wrapping_mul(65).wrapping_add(32) | 1) as u32);
    for z in 0..SIZE {
        for x in 0..SIZE {
            let here = plan.get([x, z]);
            if here == b'#' {
                continue;
            }
            match here {
                b'S' => grid.start = [x, z],
                b'E' => grid.exit = [x, z],
                _ => {}
            }
            let cell = &mut grid[[x, 0, z]];
            cell.event = match here {
                b'E' => 17,
                b'T' => 11,
                _ => 0,
            };
            cell.floor = (rng.next() % 3) as i32;
            cell.ceiling = (rng.next() % 3) as i32;
            cell.enter = 1;
            // The picture of a wall tells which of its ends the player can see round.
            let mut wall =
                |side: usize, beyond: [i32; 2], left: [i32; 2], right: [i32; 2], shift: i32| {
                    if plan.get(beyond) == b'#' {
                        cell.wall[side] = match (plan.get(left) == b'#', plan.get(right) == b'#') {
                            (false, false) => 0,
                            (false, true) => 1,
                            (true, false) => 2,
                            (true, true) => 4 + (z * 5 + x + 3 + shift) % 4,
                        };
                    }
                };
            wall(WEST, [x - 1, z], [x - 1, z - 1], [x - 1, z + 1], 2);
            wall(EAST, [x + 1, z], [x + 1, z + 1], [x + 1, z - 1], 0);
            wall(SOUTH, [x, z - 1], [x + 1, z - 1], [x - 1, z - 1], 3);
            wall(NORTH, [x, z + 1], [x - 1, z + 1], [x + 1, z + 1], 1);
        }
    }
    grid.shade();
    grid
}

/// Notes in each cell on the shortest way to the exit how far it is from the start.
pub(crate) fn mark_way(grid: &mut Grid, start: [i32; 2]) {
    for cell in &mut grid.cells {
        cell.step = -1;
    }
    let place = |[x, z]: [i32; 2]| [x, 0, z];
    let mut from = vec![None; grid.cells.len()];
    let Some(first) = grid.place(place(start)) else {
        return;
    };
    from[first] = Some((start, 0));
    let mut queue = VecDeque::from([start]);
    while let Some(at) = queue.pop_front().filter(|at| *at != grid.exit) {
        let far = grid
            .place(place(at))
            .and_then(|n| from[n])
            .map_or(0, |(_, far)| far);
        for way in WAYS {
            let next = step(at, way, 1);
            if let Some(n) = grid
                .place(place(next))
                .filter(|n| from[*n].is_none() && grid.cells[*n].floor >= 0)
            {
                from[n] = Some((at, far + 1));
                queue.push_back(next);
            }
        }
    }
    let mut at = grid.exit;
    while let Some(n) = grid.place(place(at)) {
        let Some((before, far)) = from[n] else {
            return;
        };
        grid.cells[n].step = far;
        if at == start {
            return;
        }
        at = before;
    }
}
