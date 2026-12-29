//! The school of 遺作, seen from inside.
//!
//! A map holds four walls per tile. Pictures of walls are 16 colour strips
//! whose sizes are part of the program.

use crate::engine::{Engine, R};
use crate::gfx::{pack, rect};

/// Widths and heights of the strips, in the order of the file.
const STRIPS: [(i32, i32); 45] = [
    (88, 480),
    (84, 440),
    (60, 312),
    (88, 432),
    (144, 432),
    (84, 312),
    (48, 312),
    (20, 312),
    (28, 480),
    (112, 480),
    (92, 368),
    (28, 480),
    (264, 480),
    (112, 368),
    (28, 368),
    (40, 368),
    (92, 208),
    (116, 480),
    (84, 412),
    (32, 268),
    (80, 412),
    (40, 412),
    (84, 412),
    (84, 260),
    (36, 260),
    (412, 480),
    (228, 408),
    (92, 296),
    (144, 420),
    (228, 480),
    (268, 288),
    (156, 256),
    (44, 232),
    (112, 224),
    (36, 224),
    (48, 240),
    (180, 288),
    (320, 104),
    (320, 168),
    (320, 104),
    (320, 168),
    (320, 104),
    (320, 168),
    (640, 104),
    (640, 168),
];
/// Added to a strip that is turned over.
const M: u8 = 0x80;
/// Tiles of a map in each direction.
const MOST: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Front,
    Right,
    Back,
    Left,
}
use Side::*;

/// How a wall is shown: which wall (rows ahead, tiles to the right, side),
/// where to go on when it is there, the place, and the strips from the left.
struct Wall(u8, i8, Side, u8, (i32, i32), &'static [u8]);
/// Nothing is behind this wall.
const END: u8 = 0xff;

/// Seen from the middle of a tile.
const STILL: &[Wall] = &[
    Wall(0, 0, Left, 3, (0, 0), &[0]),
    Wall(0, -1, Front, 3, (0, 0), &[3 | M]),
    Wall(1, -1, Front, 3, (0, 52), &[7, 7 | M, 6 | M]),
    Wall(0, 0, Right, 6, (552, 0), &[M]),
    Wall(0, 1, Front, 6, (552, 0), &[3]),
    Wall(1, 1, Front, 6, (552, 52), &[6, 7, 7 | M]),
    Wall(0, 0, Front, END, (88, 0), &[3, 4, 4 | M, 3 | M]),
    Wall(1, 0, Left, 9, (88, 0), &[1]),
    Wall(1, -1, Front, 9, (88, 52), &[5 | M]),
    Wall(1, 0, Right, 11, (468, 0), &[1 | M]),
    Wall(1, 1, Front, 11, (468, 52), &[5]),
    Wall(1, 0, Front, END, (172, 52), &[5, 6, 7, 7 | M, 6 | M, 5 | M]),
    Wall(2, 0, Left, 13, (172, 52), &[2]),
    Wall(2, 0, Right, END, (408, 52), &[2 | M]),
];
/// A third of a tile ahead.
const AHEAD: &[Wall] = &[
    Wall(0, 0, Left, 3, (0, 0), &[8]),
    Wall(0, -1, Front, 3, (0, 0), &[11 | M]),
    Wall(1, -1, Front, 3, (0, 24), &[14 | M]),
    Wall(0, 0, Right, 6, (612, 0), &[8 | M]),
    Wall(0, 1, Front, 6, (612, 0), &[11]),
    Wall(1, 1, Front, 6, (612, 24), &[14]),
    Wall(0, 0, Front, END, (28, 0), &[11, 12, 12 | M, 11 | M]),
    Wall(1, 0, Left, 10, (28, 0), &[9]),
    Wall(1, -1, Front, 10, (28, 24), &[13 | M]),
    Wall(2, -1, Front, 10, (48, 104), &[16]),
    Wall(1, 0, Right, 13, (500, 0), &[9 | M]),
    Wall(1, 1, Front, 13, (500, 24), &[13]),
    Wall(2, 1, Front, 13, (500, 104), &[16 | M]),
    Wall(
        1,
        0,
        Front,
        END,
        (140, 24),
        &[13, 14, 15, 15 | M, 14 | M, 13 | M],
    ),
    Wall(2, 0, Left, 16, (140, 24), &[10]),
    Wall(2, -1, Front, 16, (140, 104), &[16 | M]),
    Wall(2, 0, Right, 18, (408, 24), &[10 | M]),
    Wall(2, 1, Front, 18, (408, 104), &[16]),
    Wall(2, 0, Front, END, (232, 104), &[16, 16 | M]),
];
/// A third of a tile behind.
const BEHIND: &[Wall] = &[
    Wall(0, 0, Left, 3, (0, 0), &[17]),
    Wall(0, -1, Front, 3, (0, 0), &[21 | M, 20 | M]),
    Wall(1, -1, Front, 3, (0, 76), &[23 | M, 24 | M]),
    Wall(0, 0, Right, 6, (524, 0), &[17 | M]),
    Wall(0, 1, Front, 6, (516, 0), &[20, 21]),
    Wall(1, 1, Front, 6, (520, 76), &[24, 23]),
    Wall(
        0,
        0,
        Front,
        END,
        (116, 0),
        &[20, 21, 22, 22 | M, 21 | M, 20 | M],
    ),
    Wall(1, 0, Left, 9, (116, 0), &[18]),
    Wall(1, -1, Front, 9, (116, 76), &[23 | M]),
    Wall(1, 0, Right, 11, (440, 0), &[18 | M]),
    Wall(1, 1, Front, 11, (440, 76), &[23]),
    Wall(1, 0, Front, END, (200, 76), &[23, 24, 24 | M, 23 | M]),
    Wall(2, 0, Left, 13, (200, 72), &[19]),
    Wall(2, 0, Right, END, (408, 72), &[19 | M]),
];
/// Turned to the right by a part of the way.
const TURNED_RIGHT: &[Wall] = &[
    Wall(0, 0, Front, 6, (0, 0), &[25]),
    Wall(1, 0, Front, 3, (0, 64), &[30]),
    Wall(2, 0, Right, 3, (176, 60), &[27]),
    Wall(1, 0, Right, 6, (268, 0), &[28]),
    Wall(1, 1, Front, 6, (268, 84), &[31]),
    Wall(2, 1, Right, 6, (376, 96), &[34]),
    Wall(0, 0, Right, END, (412, 0), &[29]),
    Wall(0, 1, Front, END, (412, 4), &[26]),
    Wall(1, 1, Front, 10, (424, 92), &[32]),
    Wall(2, 1, Right, 10, (412, 88), &[35]),
    Wall(1, 1, Right, END, (460, 64), &[36]),
    Wall(1, 2, Front, END, (468, 96), &[33]),
];
const TURNED_LEFT: &[Wall] = &[
    Wall(0, 0, Front, 6, (228, 0), &[25 | M]),
    Wall(1, 0, Front, 3, (368, 64), &[30 | M]),
    Wall(2, 0, Left, 3, (372, 60), &[27 | M]),
    Wall(1, 0, Left, 6, (228, 0), &[28 | M]),
    Wall(1, -1, Front, 6, (212, 84), &[31 | M]),
    Wall(2, -1, Left, 6, (228, 96), &[34 | M]),
    Wall(0, 0, Left, END, (0, 0), &[29 | M]),
    Wall(0, -1, Front, END, (0, 4), &[26 | M]),
    Wall(1, -1, Front, 10, (168, 92), &[32 | M]),
    Wall(2, -1, Left, 10, (180, 88), &[35 | M]),
    Wall(1, -1, Left, END, (0, 64), &[36 | M]),
    Wall(1, -2, Front, END, (56, 96), &[33 | M]),
];

/// The walls, and the strips of the ceiling; those of the floor follow them.
type View = (&'static [Wall], &'static [u8]);
const VIEW_STILL: View = (STILL, &[37, 37 | M]);
const VIEW_AHEAD: View = (AHEAD, &[39, 39 | M]);
const VIEW_BEHIND: View = (BEHIND, &[41, 41 | M]);
const VIEW_RIGHT: View = (TURNED_RIGHT, &[43 | M]);
const VIEW_LEFT: View = (TURNED_LEFT, &[43]);

/// East, north, west, south: a turn to the left adds one.
const WAYS: [(i32, i32); 4] = [(1, 0), (0, -1), (-1, 0), (0, 1)];

#[derive(Default)]
pub(crate) struct Dungeon {
    size: (i32, i32),
    /// Walls and number of each tile.
    tiles: Vec<(u16, u8)>,
    /// Addresses of the three files of strips.
    strips: [usize; 3],
    colors: [u32; 16],
    pub x: i32,
    pub y: i32,
    pub way: usize,
    /// The wall that was last gone through.
    passed: u8,
}

/// Milliseconds of a step of a walk.
const PACE: u64 = 25;

impl Dungeon {
    fn tile(&self, x: i32, y: i32) -> (u16, u8) {
        if x < 0 || y < 0 || x >= self.size.0 || y >= self.size.1 {
            return (0, 0);
        }
        self.tiles[(y * self.size.0 + x) as usize]
    }
    /// The wall of a tile near the player, as the player sees it.
    fn wall(&self, ahead: u8, right: i8, side: Side) -> u8 {
        let (ax, ay) = WAYS[self.way];
        let (rx, ry) = WAYS[(self.way + 3) % 4];
        let (ahead, right) = (i32::from(ahead), i32::from(right));
        let (walls, _) = self.tile(
            self.x + ax * ahead + rx * right,
            self.y + ay * ahead + ry * right,
        );
        // North is in the highest bits, then east, south and west.
        let seen = (side as usize + 5 - self.way) % 4;
        (walls >> (12 - seen * 4) & 15) as u8
    }
    fn step(&mut self, by: i32) {
        let (dx, dy) = WAYS[self.way];
        self.x = (self.x + dx * by).clamp(0, (self.size.0 - 1).max(0));
        self.y = (self.y + dy * by).clamp(0, (self.size.1 - 1).max(0));
    }
}

pub(crate) fn load(e: &mut Engine, map: usize, strips: [usize; 3], colors: usize) -> R {
    let size = (usize::from(e.m.u16(map)), usize::from(e.m.u16(map + 2)));
    if size.0 > MOST || size.1 > MOST {
        return e.fault("a map is too large");
    }
    let at = |i: usize| map + 4 + i * 4;
    let tiles = (0..size.0 * size.1).map(|i| (e.m.u16(at(i)), e.m.u8(at(i) + 2)));
    let colors = std::array::from_fn(|i| {
        let c = e.m.u16(colors + i * 2);
        pack([c >> 10, c >> 5, c].map(|v| (v as u8 & 31) << 3))
    });
    e.own.isaku.dungeon = Dungeon {
        size: (size.0 as i32, size.1 as i32),
        tiles: tiles.collect(),
        strips,
        colors,
        ..Dungeon::default()
    };
    Ok(())
}
pub(crate) fn enter(e: &mut Engine, x: u32, y: u32, way: u32) -> R {
    let d = &mut e.own.isaku.dungeon;
    if x >= d.size.0 as u32 || y >= d.size.1 as u32 || way > 3 {
        return e.fault("a place is outside of the map");
    }
    (d.x, d.y, d.way) = (x as i32, y as i32, way as usize);
    Ok(())
}

/// One strip. `kind` chooses the file.
fn draw_strip(e: &mut Engine, no: u8, kind: usize, x: i32, y: i32) {
    let i = usize::from(no & !M);
    let (w, h) = STRIPS[i];
    let before: i32 = STRIPS[..i].iter().map(|(w, h)| w * h / 2).sum();
    let target = e.target();
    let s = e.gfx.surface(target);
    if x + w > s.w || y + h > s.h {
        return;
    }
    let (from, colors) = (e.own.isaku.dungeon.strips[kind], e.own.isaku.dungeon.colors);
    let Some(px) =
        e.m.get(from + before as usize, (w * h / 2) as usize)
            .map(<[u8]>::to_vec)
    else {
        return;
    };
    let s = e.gfx.surface(target);
    for (i, c) in px.iter().flat_map(|&b| [b >> 4, b & 15]).enumerate() {
        let (col, row) = (i as i32 % w, i as i32 / w);
        let col = if no & M != 0 { w - 1 - col } else { col };
        s.set(x + col, y + row, colors[usize::from(c)]);
    }
}
fn draw_strips(e: &mut Engine, list: &[u8], up: u8, kind: usize, (mut x, y): (i32, i32)) {
    for &no in list {
        draw_strip(e, no + up, kind, x, y);
        x += STRIPS[usize::from(no & !M)].0;
    }
}
async fn show(e: &mut Engine, (walls, ceiling): View) -> R {
    let mut at = e.now();
    let target = e.target();
    e.gfx
        .fill(target, rect(0, 0, i32::MAX / 2, i32::MAX / 2), 0);
    draw_strips(e, ceiling, 0, 0, (0, 0));
    draw_strips(e, ceiling, 1, 0, (0, 312));
    let mut i = 0;
    while let Some(w) = walls.get(i) {
        let kind = e.own.isaku.dungeon.wall(w.0, w.1, w.2) & 7;
        match kind {
            0 => i += 1,
            1..=3 => {
                draw_strips(e, w.5, 0, usize::from(kind) - 1, w.4);
                i = w.3.into();
            }
            _ => return e.fault(format!("there is no wall of kind {kind}")),
        }
    }
    e.pace(&mut at, PACE).await?;
    e.publish();
    Ok(())
}
pub(crate) async fn draw(e: &mut Engine) -> R {
    show(e, VIEW_STILL).await
}

/// Walk or turn. Gives what the scripts then look at.
pub(crate) async fn walk(e: &mut Engine, no: u32) -> R<u32> {
    let views = match no {
        0 | 1 => {
            let (side, by, views) = match no {
                0 => (Front, 1, [VIEW_AHEAD, VIEW_BEHIND]),
                _ => (Back, -1, [VIEW_BEHIND, VIEW_AHEAD]),
            };
            let wall = e.own.isaku.dungeon.wall(0, 0, side);
            show(e, views[0]).await?;
            // Nobody walks backwards through a door.
            if no == 0 && wall & 8 != 0 || no == 1 && wall != 0 {
                show(e, VIEW_STILL).await?;
                return Ok(0xff01);
            }
            e.own.isaku.dungeon.passed = wall;
            e.own.isaku.dungeon.step(by);
            views
        }
        2 | 3 => {
            let views = if no == 2 {
                [VIEW_LEFT, VIEW_RIGHT]
            } else {
                [VIEW_RIGHT, VIEW_LEFT]
            };
            show(e, views[0]).await?;
            let d = &mut e.own.isaku.dungeon;
            d.way = (d.way + if no == 2 { 1 } else { 3 }) % 4;
            views
        }
        _ => return e.fault(format!("there is no walk {no}")),
    };
    show(e, views[1]).await?;
    show(e, VIEW_STILL).await?;
    let d = &e.own.isaku.dungeon;
    Ok(match (d.tile(d.x, d.y).1, d.passed & 7) {
        (0, 3) => 0xff02,
        (0, 1) => 0xff03,
        (0, _) => 0,
        (no, _) => u32::from(no) << 8 | 0xff,
    })
}
