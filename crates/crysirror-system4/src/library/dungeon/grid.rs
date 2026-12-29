//! The map of a dungeon: `.dgn` files, what is seen from where, the shades in
//! corners and the notes about where the player has been.
use super::super::Reader;
use anyhow::{Context, Result, ensure};
use std::ops::{Index, IndexMut};

/// The sides of a cell, in the order that scripts count them.
pub(crate) const NORTH: usize = 0;
pub(crate) const WEST: usize = 1;
pub(crate) const SOUTH: usize = 2;
pub(crate) const EAST: usize = 3;
/// Files name the sides in another order.
const STORED: [usize; 4] = [NORTH, SOUTH, EAST, WEST];

const NONE: i32 = -1;
const MAX_CELLS: usize = 1 << 20;

/// Pictures are numbered; -1 is none.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Cell {
    pub(crate) floor: i32,
    pub(crate) ceiling: i32,
    pub(crate) wall: [i32; 4],
    pub(crate) door: [i32; 4],
    pub(crate) stairs: i32,
    pub(crate) stairs_turn: i32,
    pub(crate) floor_shade: i32,
    pub(crate) ceiling_shade: i32,
    pub(crate) wall_shade: [i32; 4],
    pub(crate) enter: i32,
    pub(crate) enter_side: [i32; 4],
    pub(crate) event: i32,
    pub(crate) side_event: [i32; 4],
    pub(crate) event2: i32,
    pub(crate) side_event2: [i32; 4],
    pub(crate) battle_back: i32,
    pub(crate) object: Object,
    pub(crate) roof: i32,
    pub(crate) roof_under: i32,
    pub(crate) roof_turn: i32,
    pub(crate) walked: i32,
    /// How visible the sign of an event is, up to 255.
    pub(crate) rate: i32,
    /// In degrees; a shut door has 0.
    pub(crate) door_turn: [f32; 4],
    pub(crate) lock: [i32; 4],
    /// Steps on the way that was asked for last.
    pub(crate) step: i32,
}
/// A model that stands in a cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Object {
    pub(crate) number: i32,
    pub(crate) size: f32,
    pub(crate) turn: f32,
    pub(crate) at: [f32; 3],
}
impl Default for Cell {
    fn default() -> Self {
        Self {
            floor: NONE,
            ceiling: NONE,
            wall: [NONE; 4],
            door: [NONE; 4],
            stairs: NONE,
            stairs_turn: NONE,
            floor_shade: NONE,
            ceiling_shade: NONE,
            wall_shade: [NONE; 4],
            enter: 0,
            enter_side: [0; 4],
            event: 0,
            side_event: [0; 4],
            event2: 0,
            side_event2: [0; 4],
            battle_back: NONE,
            object: Object {
                number: NONE,
                size: 0.,
                turn: 0.,
                at: [0.; 3],
            },
            roof: NONE,
            roof_under: NONE,
            roof_turn: NONE,
            walked: 0,
            rate: 255,
            door_turn: [0.; 4],
            lock: [0; 4],
            step: NONE,
        }
    }
}
impl Cell {
    /// Whether a side is closed by a wall or a door.
    fn shut(&self, side: usize) -> bool {
        self.wall[side] != NONE || self.door[side] != NONE
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Grid {
    /// West to east, bottom to top, south to north.
    pub(crate) size: [i32; 3],
    pub(crate) cells: Vec<Cell>,
    /// For each cell the runs of unseen and seen cells.
    seen: Option<Vec<Vec<[u32; 2]>>>,
    pub(crate) start: [i32; 2],
    pub(crate) exit: [i32; 2],
    pub(crate) sphere_turn: [f32; 3],
    pub(crate) sphere_color: [f32; 2],
    pub(crate) back_color: [i32; 3],
}
impl Index<[i32; 3]> for Grid {
    type Output = Cell;
    fn index(&self, at: [i32; 3]) -> &Cell {
        &self.cells[self.place(at).expect("the cell is on the map")]
    }
}
impl IndexMut<[i32; 3]> for Grid {
    fn index_mut(&mut self, at: [i32; 3]) -> &mut Cell {
        let place = self.place(at).expect("the cell is on the map");
        &mut self.cells[place]
    }
}
/// The cell next to one.
pub(crate) fn beside([x, y, z]: [i32; 3], side: usize) -> [i32; 3] {
    match side {
        NORTH => [x, y, z + 1],
        WEST => [x - 1, y, z],
        SOUTH => [x, y, z - 1],
        _ => [x + 1, y, z],
    }
}
impl Grid {
    pub(crate) fn new(size: [i32; 3]) -> Self {
        let cells = size.iter().map(|n| *n as usize).product();
        Self {
            size,
            cells: vec![Cell::default(); cells],
            seen: None,
            start: [0; 2],
            exit: [0; 2],
            sphere_turn: [0.; 3],
            sphere_color: [0.; 2],
            back_color: [0; 3],
        }
    }
    pub(crate) fn place(&self, at: [i32; 3]) -> Option<usize> {
        let inside = at
            .iter()
            .zip(self.size)
            .all(|(n, size)| (0..size).contains(n));
        inside.then(|| ((at[2] * self.size[1] + at[1]) * self.size[0] + at[0]) as usize)
    }
    pub(crate) fn get(&self, at: [i32; 3]) -> Option<&Cell> {
        Some(&self.cells[self.place(at)?])
    }
    pub(crate) fn get_mut(&mut self, at: [i32; 3]) -> Option<&mut Cell> {
        let place = self.place(at)?;
        Some(&mut self.cells[place])
    }
    pub(crate) fn at(&self, place: usize) -> [i32; 3] {
        let ([w, h, _], n) = (self.size, place as i32);
        [n % w, n / w % h, n / (w * h)]
    }
    /// All places on the map.
    pub(crate) fn places(&self) -> impl Iterator<Item = [i32; 3]> + use<> {
        let [w, h, d] = self.size;
        (0..d).flat_map(move |z| (0..h).flat_map(move |y| (0..w).map(move |x| [x, y, z])))
    }

    /// Reads a `.dgn`. DrawField has fields of its own after the common part.
    pub(crate) fn parse(bytes: &[u8], field: bool) -> Result<Self> {
        let mut r = Reader::new(bytes);
        r.magic(b"DUGN").context("this is no dungeon map")?;
        let mut head = || r.int().context("a dungeon map is cut off");
        let version = head()?;
        let size = [head()?, head()?, head()?];
        let cells = size
            .iter()
            .try_fold(1usize, |all, n| all.checked_mul(usize::try_from(*n).ok()?));
        ensure!(
            cells.is_some_and(|n| (1..=MAX_CELLS).contains(&n)),
            "a dungeon map of {size:?} cells"
        );
        r.take(40).context("a dungeon map is cut off")?;
        let mut grid = Self::new(size);
        for cell in &mut grid.cells {
            Self::parse_cell(cell, &mut r, version, field).context("a dungeon map is cut off")?;
        }
        ensure!(
            r.take(1) == Some(&[0]),
            "a dungeon map has cells of unknown form"
        );
        grid.parse_end(&mut r, version, field)
            .context("the end of a dungeon map is broken")?;
        Ok(grid)
    }
    fn parse_cell(cell: &mut Cell, r: &mut Reader<'_>, version: i32, field: bool) -> Option<()> {
        fn sides<T>(
            r: &mut Reader<'_>,
            order: [usize; 4],
            to: &mut [T; 4],
            read: fn(&mut Reader<'_>) -> Option<T>,
        ) -> Option<()> {
            for side in order {
                to[side] = read(r)?;
            }
            Some(())
        }
        fn int(r: &mut Reader<'_>) -> Option<i32> {
            r.int()
        }
        fn float(r: &mut Reader<'_>) -> Option<f32> {
            Some(f32::from_bits(r.int()? as u32))
        }
        let object = |r: &mut Reader<'_>| {
            let (number, size, turn) = (r.int()?, float(r)?, float(r)?);
            // Two more turns that no game was seen to use.
            r.take(8)?;
            Some(Object {
                number,
                size,
                turn,
                at: [float(r)?, float(r)?, float(r)?],
            })
        };
        cell.floor = r.int()?;
        cell.ceiling = r.int()?;
        sides(r, STORED, &mut cell.wall, int)?;
        sides(r, STORED, &mut cell.door, int)?;
        cell.stairs = r.int()?;
        cell.stairs_turn = r.int()?;
        cell.floor_shade = r.int()?;
        cell.ceiling_shade = r.int()?;
        sides(r, STORED, &mut cell.wall_shade, int)?;
        // Shades of doors and stairs, and two unknown numbers.
        r.take(7 * 4)?;
        cell.enter = r.int()?;
        sides(r, STORED, &mut cell.enter_side, int)?;
        cell.event = r.int()?;
        sides(r, STORED, &mut cell.side_event, int)?;
        for _ in 0..6 {
            r.int()?;
            r.text()?;
        }
        let counted = [NORTH, WEST, SOUTH, EAST];
        if field {
            if version >= 9 {
                sides(r, counted, &mut cell.lock, int)?;
                sides(r, counted, &mut cell.door_turn, float)?;
                cell.walked = r.int()?;
            }
            if version >= 11 {
                cell.object = object(r)?;
            }
            return Some(());
        }
        r.int()?;
        cell.battle_back = r.int()?;
        if version == 13 {
            cell.object = object(r)?;
            cell.roof_turn = r.int()?;
            cell.roof = r.int()?;
            r.int()?;
            cell.roof_under = r.int()?;
            r.int()?;
        }
        Some(())
    }
    fn parse_end(&mut self, r: &mut Reader<'_>, version: i32, field: bool) -> Option<()> {
        if r.int()? != 0 {
            let mut seen = Vec::with_capacity(self.cells.len());
            for _ in 0..self.cells.len() {
                let length = usize::try_from(r.int()?).ok()?;
                if length % 8 != 4 || r.int()? != self.cells.len() as i32 {
                    return None;
                }
                let runs = r
                    .take(length - 4)?
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                let runs = runs.collect::<Vec<_>>();
                if runs.iter().map(|n| u64::from(*n)).sum::<u64>() != self.cells.len() as u64 {
                    return None;
                }
                seen.push(runs.chunks_exact(2).map(|run| [run[0], run[1]]).collect());
            }
            self.seen = Some(seen);
        }
        let mut float = || Some(f32::from_bits(r.int()? as u32));
        self.sphere_turn = [float()?, float()?, float()?];
        self.sphere_color = [float()?, float()?];
        r.int()?;
        if field && version >= 10 {
            self.back_color = [r.int()?, r.int()?, r.int()?];
        }
        Some(())
    }

    /// The cells to draw from one place, the nearest first.
    pub(crate) fn seen_from(&self, from: [i32; 3]) -> Vec<usize> {
        let mut cells = match self.place(from).zip(self.seen.as_ref()) {
            Some((place, seen)) => {
                let (mut at, mut cells) = (0, Vec::new());
                for [unseen, shown] in &seen[place] {
                    at += *unseen as usize;
                    cells.extend(at..at + *shown as usize);
                    at += *shown as usize;
                }
                cells
            }
            None => (0..self.cells.len()).collect(),
        };
        cells.sort_by_key(|n| {
            self.at(*n)
                .iter()
                .zip(from)
                .map(|(a, b)| i64::from(a - b).pow(2))
                .sum::<i64>()
        });
        cells
    }
    /// The part of the enterable cells that the player walked on, in percent.
    pub(crate) fn conquered(&self) -> i32 {
        let open = self.cells.iter().filter(|c| c.enter != 0);
        let (all, walked) = open.fold((0, 0), |(all, walked), c| {
            (all + 1, walked + i32::from(c.walked != 0))
        });
        walked * 100 / all.max(1)
    }

    /// Chooses the shades that surfaces get from the ones they touch.
    pub(crate) fn shade(&mut self) {
        for at in self.places() {
            let near = |side: usize| self.get(beside(at, side));
            let [x, y, z] = at;
            let (up, down) = (self.get([x, y + 1, z]), self.get([x, y - 1, z]));
            let cell = &self[at];
            let shut = |c: Option<&Cell>, side| c.is_some_and(|c| c.shut(side));
            // Whether the surfaces round a corner meet it, seen from a neighbour
            // on either side.
            let corner = |a: usize, b: usize| shut(near(a), b) || shut(near(b), a);
            // The edges and corners of a picture: top, left, bottom, right,
            // then top left, top right, bottom left, bottom right.
            let stairs = |side: usize| {
                near(side).is_some_and(|c| c.stairs != NONE && c.stairs_turn == side as i32)
            };
            let floor = [NORTH, WEST, SOUTH, EAST].map(|side| cell.shut(side) || stairs(side));
            let floor = shade_number(
                floor,
                [
                    corner(NORTH, WEST),
                    corner(NORTH, EAST),
                    corner(SOUTH, WEST),
                    corner(SOUTH, EAST),
                ],
            );
            let ceiling = shade_number(
                [NORTH, EAST, SOUTH, WEST].map(|side| cell.shut(side)),
                [
                    corner(NORTH, EAST),
                    corner(NORTH, WEST),
                    corner(SOUTH, EAST),
                    corner(SOUTH, WEST),
                ],
            );
            // A wall is seen from inside its cell: its left is the side that
            // comes before it, its right the one after it.
            let walls = [NORTH, WEST, SOUTH, EAST].map(|side| {
                let (left, right) = ((side + 1) % 4, (side + 3) % 4);
                let edge = |c: Option<&Cell>, side: usize, beyond: fn(&Cell) -> i32| {
                    shut(c, side) || near(side).is_some_and(|c| beyond(c) != NONE)
                };
                shade_number(
                    [
                        cell.ceiling != NONE,
                        cell.shut(left),
                        cell.floor != NONE,
                        cell.shut(right),
                    ],
                    [
                        edge(up, left, |c| c.ceiling),
                        edge(up, right, |c| c.ceiling),
                        edge(down, left, |c| c.floor),
                        edge(down, right, |c| c.floor),
                    ],
                )
            });
            let cell = &mut self[at];
            let only = |picture: i32, shade| if picture == NONE { NONE } else { shade };
            cell.floor_shade = only(cell.floor, floor);
            cell.ceiling_shade = only(cell.ceiling, ceiling);
            for side in 0..4 {
                cell.wall_shade[side] = only(cell.wall[side], walls[side]);
            }
        }
    }
}

/// The number of the shade picture for touched edges (top, left, bottom, right)
/// and corners (top left, top right, bottom left, bottom right).
fn shade_number(edges: [bool; 4], corners: [bool; 4]) -> i32 {
    // The pictures in their order: T, L, B, R for edges, 1 to 4 for corners.
    const PICTURES: [&str; 46] = [
        "TLR", "LR", "LBR", "TLB", "TB", "TBR", "TL", "T", "TR", "L", "R", "LB", "B", "BR", "TLBR",
        "L24", "T34", "R13", "B12", "1234", "L2", "T4", "R3", "B1", "2", "L4", "T3", "R1", "B2",
        "4", "24", "34", "13", "12", "3", "1", "TL4", "TR3", "BR1", "LB2", "123", "124", "234",
        "134", "23", "14",
    ];
    let [top, left, bottom, right] = edges;
    // An edge covers its corners.
    let open = [
        !top && !left,
        !top && !right,
        !bottom && !left,
        !bottom && !right,
    ];
    let mut wanted = String::new();
    for (sign, on) in "TLBR".chars().zip(edges) {
        wanted.extend(on.then_some(sign));
    }
    for (i, sign) in "1234".chars().enumerate() {
        wanted.extend((corners[i] && open[i]).then_some(sign));
    }
    PICTURES
        .iter()
        .position(|p| *p == wanted)
        .map_or(NONE, |n| n as i32)
}

/// Where the player has been, as the arrays of numbers that games save.
pub(crate) mod walked {
    use super::Grid;

    /// The places of one map's notes among those of many.
    enum Found {
        At(usize),
        Missing(usize),
        Broken,
    }
    fn find(notes: &[i32], map: i32, grid: &Grid) -> Found {
        let (Some(0), Some(&maps)) = (notes.first(), notes.get(1)) else {
            return Found::Broken;
        };
        let mut at = 2;
        for _ in 0..maps {
            let Some(&[number, w, h, d]) = notes.get(at..at + 4) else {
                return Found::Broken;
            };
            let cells = [w, h, d]
                .iter()
                .try_fold(1usize, |all, n| all.checked_mul(usize::try_from(*n).ok()?));
            let Some(end) = cells
                .and_then(|n| n.checked_add(at + 4))
                .filter(|end| *end <= notes.len())
            else {
                return Found::Broken;
            };
            if number == map {
                return if [w, h, d] == grid.size {
                    Found::At(at)
                } else {
                    Found::Broken
                };
            }
            at = end;
        }
        Found::Missing(at)
    }
    /// The notes of one map; `None` when they cannot be read.
    pub(crate) fn read(notes: &[i32], map: i32, grid: &Grid) -> Option<Option<Vec<i32>>> {
        if notes.is_empty() {
            return Some(None);
        }
        match find(notes, map, grid) {
            Found::At(at) => Some(Some(notes[at + 4..at + 4 + grid.cells.len()].to_vec())),
            Found::Missing(_) => Some(None),
            Found::Broken => None,
        }
    }
    pub(crate) fn write(mut notes: Vec<i32>, map: i32, grid: &Grid) -> Vec<i32> {
        let end = match find(&notes, map, grid) {
            Found::At(at) => {
                for (to, cell) in notes[at + 4..].iter_mut().zip(&grid.cells) {
                    *to = cell.walked;
                }
                return notes;
            }
            Found::Missing(end) => end,
            Found::Broken => {
                if !notes.is_empty() {
                    log::warn!("System4 dungeon: broken notes about the way are replaced");
                }
                notes = vec![0, 0];
                2
            }
        };
        notes.truncate(end);
        notes[1] += 1;
        notes.push(map);
        notes.extend(grid.size);
        notes.extend(grid.cells.iter().map(|c| c.walked));
        notes
    }
    /// The form of DrawDungeon2, which has one map at a time.
    const MARK: i32 = 1977;
    pub(crate) fn read_single(notes: &[i32], grid: &Grid) -> Option<Vec<i32>> {
        let [w, h, d] = grid.size;
        let fits = notes.len() == 5 + grid.cells.len() && notes[..5] == [MARK, 0, w, h, d];
        fits.then(|| notes[5..].to_vec())
    }
    pub(crate) fn write_single(grid: &Grid) -> Vec<i32> {
        let [w, h, d] = grid.size;
        [MARK, 0, w, h, d]
            .into_iter()
            .chain(grid.cells.iter().map(|c| c.walked))
            .collect()
    }
}
