//! The map that fills up while the player walks.
use super::super::{Canvas, canvas::Mode};
use super::{
    Kind,
    grid::{Cell, EAST, Grid, NORTH, SOUTH, WEST},
};
use anyhow::Result;

/// The colour of rock, clear until the player saw it.
const ROCK: [u8; 4] = [182, 72, 0, 0];
const SYMBOLS: usize = 14;
/// Where the symbols of a kind of map stand: the player looking to each side.
const PLAYER_FIRST: [usize; 4] = [0, 2, 1, 3];
const PLAYER_SECOND: [usize; 4] = [0, 1, 3, 2];

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    /// One picture for each storey.
    storeys: Vec<Canvas>,
    /// The sprites that hold the symbols, and their pictures.
    pub(crate) symbols: [i32; SYMBOLS],
    pictures: [Option<Canvas>; SYMBOLS],
    cell: i32,
    shift: [i32; 2],
    /// The storeys that the two maps show; -1 is the player's.
    pub(crate) small: i32,
    pub(crate) large: i32,
    pub(crate) radar: bool,
    pub(crate) all: bool,
}
impl Plan {
    pub(crate) fn new(kind: Kind) -> Self {
        Self {
            storeys: Vec::new(),
            symbols: [0; SYMBOLS],
            pictures: std::array::from_fn(|_| None),
            cell: if kind == Kind::Second { 11 } else { 12 },
            shift: [0; 2],
            small: -1,
            large: -1,
            radar: false,
            all: false,
        }
    }
    /// The pictures of symbols as their sprites show them now.
    pub(crate) fn take_symbols(
        &mut self,
        picture: impl Fn(i32) -> Result<Option<Canvas>>,
    ) -> Result<()> {
        for (to, sprite) in self.pictures.iter_mut().zip(self.symbols) {
            if to.is_none() && sprite != 0 {
                *to = picture(sprite)?;
            }
        }
        Ok(())
    }
    pub(crate) fn set_symbol(&mut self, number: usize, sprite: i32) {
        self.symbols[number] = sprite;
        self.pictures[number] = None;
    }
    /// Starts a new map for a dungeon.
    pub(crate) fn begin(&mut self, kind: Kind, grid: &Grid) -> Result<()> {
        let [w, h, d] = grid.size;
        let size = match kind {
            Kind::First => {
                // The dungeon stands in the middle of a sheet of fixed size.
                let used = || {
                    grid.places()
                        .filter(|at| grid[*at].floor >= 0)
                        .map(|[x, _, z]| [x, d - z - 1])
                };
                let edge = |axis: usize| {
                    let all = || used().map(move |at| at[axis]);
                    all().min().zip(all().max()).unwrap_or((0, 0))
                };
                let ((left, right), (top, bottom)) = (edge(0), edge(1));
                self.shift = [
                    (32 - (right - left + 1)) / 2 - left,
                    (32 - (bottom - top)) / 2 - top,
                ];
                [32, 32]
            }
            Kind::Second => {
                self.shift = [0, 1];
                [19, 19]
            }
            _ => {
                self.shift = [0, 0];
                [w, d]
            }
        };
        let sheet = Canvas::new(size.map(|n| (n * self.cell) as u32), ROCK)?;
        self.storeys = vec![sheet; h as usize];
        for at in grid.places() {
            self.draw(kind, grid, at);
        }
        Ok(())
    }
    pub(crate) fn is_ready(&self) -> bool {
        !self.storeys.is_empty()
    }
    fn place(&self, grid: &Grid, [x, _, z]: [i32; 3]) -> [i32; 2] {
        [
            (self.shift[0] + x) * self.cell,
            (self.shift[1] + grid.size[2] - z - 1) * self.cell,
        ]
    }
    fn storey(&mut self, y: i32) -> Option<&mut Canvas> {
        self.storeys.get_mut(usize::try_from(y).ok()?)
    }
    /// Shows a cell. `old` is one that was seen on an earlier visit.
    pub(crate) fn reveal(&mut self, kind: Kind, grid: &Grid, at: [i32; 3], old: bool) {
        let ([x, y], size) = (self.place(grid, at), self.cell);
        let Some((canvas, cell)) = self.storey(at[1]).zip(grid.get(at)) else {
            return;
        };
        let (color, mode) = match kind {
            Kind::First => ([0, 0, 0, if old { 128 } else { 255 }], Mode::Alpha),
            Kind::Second if [at[0], at[2]] == grid.start || cell.event == 17 => {
                ([0, 0, 0, 255], Mode::Alpha)
            }
            Kind::Second if cell.walked & 1 != 0 => ([0, 0, 0, 255], Mode::Both),
            Kind::Second => ([255, 255, 0, 255], Mode::Both),
            _ => (
                [0, 0, 0, if cell.floor == -1 { 160 } else { 255 }],
                Mode::Alpha,
            ),
        };
        canvas.fill([x, y, size, size], color, mode);
    }
    pub(crate) fn hide(&mut self, grid: &Grid, at: [i32; 3]) {
        let ([x, y], size) = (self.place(grid, at), self.cell);
        if let Some(canvas) = self.storey(at[1]) {
            canvas.fill([x, y, size, size], [0; 4], Mode::Alpha);
        }
    }
    /// Draws a cell anew; how visible it is stays.
    pub(crate) fn draw(&mut self, kind: Kind, grid: &Grid, at: [i32; 3]) {
        let ([x, y], size) = (self.place(grid, at), self.cell);
        let (Some(cell), Ok(storey)) = (grid.get(at), usize::try_from(at[1])) else {
            return;
        };
        let below = grid
            .get([at[0], at[1] - 1, at[2]])
            .is_some_and(|c| c.stairs >= 0);
        let symbol = self
            .symbol(kind, grid, at, cell, below)
            .and_then(|n| self.pictures[n].as_ref());
        let Some(canvas) = self.storeys.get_mut(storey) else {
            return;
        };
        let mut fill =
            |rect: [i32; 4], [r, g, b]: [u8; 3]| canvas.fill(rect, [r, g, b, 0], Mode::Color);
        // A piece of a side, from one place to another along it.
        let edge = |side: usize, from: i32, length: i32| match side {
            NORTH => [x + from, y, length, 1],
            SOUTH => [x + from, y + size - 1, length, 1],
            WEST => [x, y + from, 1, length],
            _ => [x + size - 1, y + from, 1, length],
        };
        let (half, sides) = (size / 2, [NORTH, SOUTH, WEST, EAST]);
        match kind {
            Kind::First => {
                fill(
                    [x, y, size, size],
                    if cell.floor >= 0 {
                        [0; 3]
                    } else {
                        [ROCK[0], ROCK[1], ROCK[2]]
                    },
                );
                for side in sides.into_iter().filter(|side| cell.wall[*side] >= 0) {
                    // A wall that one can walk through is a secret that was found.
                    fill(
                        edge(side, 0, size),
                        if cell.enter_side[side] != 0 {
                            [255, 0, 0]
                        } else {
                            [255; 3]
                        },
                    );
                }
                for side in sides.into_iter().filter(|side| cell.door[*side] >= 0) {
                    fill(edge(side, 0, half - 1), [255, 0, 0]);
                    fill(edge(side, half + 1, half - 1), [255, 0, 0]);
                }
                for side in sides.into_iter().filter(|side| cell.side_event[*side] != 0) {
                    fill(edge(side, 0, size), [64, 255, 128]);
                }
            }
            Kind::Field => {
                fill(
                    [x, y, size, size],
                    if cell.floor >= 0 {
                        [128, 64, 32]
                    } else {
                        [0; 3]
                    },
                );
                for side in sides.into_iter().filter(|side| cell.wall[*side] >= 0) {
                    fill(edge(side, 0, size), [255; 3]);
                }
                for side in sides.into_iter().filter(|side| cell.door[*side] >= 0) {
                    let color = if cell.lock[side] != 0 {
                        [255, 0, 0]
                    } else {
                        [0, 255, 0]
                    };
                    fill(edge(side, 0, half - 1), color);
                    fill(edge(side, half - 1, 2), [0; 3]);
                    fill(edge(side, half + 1, half - 1), color);
                }
                if cell.stairs >= 0 || below {
                    let color = if cell.stairs >= 0 {
                        [0, 255, 255]
                    } else {
                        [0, 0, 255]
                    };
                    fill([x + 2, y + 2, size - 4, size - 4], color);
                }
            }
            _ => {}
        }
        if let Some(symbol) = symbol {
            let inset = i32::from(kind == Kind::First);
            canvas.copy([x + inset, y + inset], symbol, symbol.bounds(), Mode::Color);
        }
    }
    fn symbol(
        &self,
        kind: Kind,
        grid: &Grid,
        at: [i32; 3],
        cell: &Cell,
        below: bool,
    ) -> Option<usize> {
        let known = self.radar || self.all;
        match (kind, cell.event) {
            (Kind::Second, _) if [at[0], at[2]] == grid.start => Some(4),
            (Kind::Second, 17) => Some(5),
            (Kind::First, _) if cell.stairs >= 0 => Some(6),
            (Kind::First, _) if below => Some(7),
            (Kind::First, 14 | 140) => Some(8),
            (Kind::First, 15) => Some(9),
            (Kind::First, 17) => Some(5),
            (Kind::First, 18) => Some(10),
            (Kind::First, 11) if known => Some(11),
            (Kind::First, 12) if known => Some(12),
            (Kind::First, 16) if known => Some(4),
            (Kind::First, 28) if known => Some(13),
            _ => None,
        }
    }
    /// The picture of the player; `turn` is the side they look to.
    fn player(&self, kind: Kind, turn: usize) -> Option<&Canvas> {
        let symbols = if kind == Kind::First {
            PLAYER_FIRST
        } else {
            PLAYER_SECOND
        };
        self.pictures[symbols[turn]].as_ref()
    }
    /// The map round the player, on `to`.
    pub(crate) fn small(
        &self,
        to: &mut Canvas,
        kind: Kind,
        grid: &Grid,
        player: [i32; 3],
        turn: usize,
    ) {
        let storey = if self.small < 0 {
            player[1]
        } else {
            self.small
        };
        let [x, y] = self.place(grid, player);
        let (w, h, size) = (to.width(), to.height(), self.cell);
        to.fill(to.bounds(), ROCK, Mode::Both);
        if let Some(from) = usize::try_from(storey)
            .ok()
            .and_then(|n| self.storeys.get(n))
        {
            to.copy(
                [0, 0],
                from,
                [x - (w - size) / 2, y - (h - size) / 2, w, h],
                Mode::Both,
            );
        }
        if let Some(symbol) = self.player(kind, turn) {
            to.copy(
                [(w - size + 2) / 2, (h - size + 2) / 2],
                symbol,
                symbol.bounds(),
                Mode::Color,
            );
        }
        if self.all {
            to.fill(to.bounds(), [255; 4], Mode::Alpha);
        }
    }
    /// The whole map.
    pub(crate) fn large(
        &self,
        to: &mut Canvas,
        kind: Kind,
        grid: &Grid,
        player: [i32; 3],
        turn: usize,
    ) {
        let storey = if self.large < 0 {
            player[1]
        } else {
            self.large
        };
        if let Some(from) = usize::try_from(storey)
            .ok()
            .and_then(|n| self.storeys.get(n))
        {
            to.copy([0, 0], from, from.bounds(), Mode::Both);
        }
        if self.all {
            to.fill(to.bounds(), [255; 4], Mode::Alpha);
        }
        let ([x, y], size) = (self.place(grid, player), self.cell);
        if kind == Kind::Field {
            let inset = (size - 4) / 2;
            to.fill(
                [x + inset, y + inset, 4, 4],
                [255, 192, 255, 0],
                Mode::Color,
            );
            return;
        }
        if let Some(symbol) = self.player(kind, turn) {
            to.copy([x + 1, y + 1], symbol, symbol.bounds(), Mode::Color);
        }
        let alpha = if storey == player[1] { 255 } else { 128 };
        to.fill(
            [x + 1, y + 1, size - 2, size - 2],
            [0, 0, 0, alpha],
            Mode::Alpha,
        );
    }
}
