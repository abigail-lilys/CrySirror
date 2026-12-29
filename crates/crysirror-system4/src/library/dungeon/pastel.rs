//! `PastelChime2`: what Pastel Chime Continue does in its DrawField dungeons.
//! Walking and walls, the followers, doors that open by themselves, the plates
//! over things, the monsters, and the files of a dungeon in the save folder.
use super::{
    super::{
        Answer, Desk, Outcome, Reader, float, nothing,
        plain::{self, Plain},
        truth,
    },
    Cell, Dungeon, EAST, Grid, NORTH, SOUTH, WEST, beside,
    field::{self, Order},
};
use crate::ain::Program;
use anyhow::{Context, Result, bail, ensure};
use crysirror_core::path::{Mount, VfsPath};
use std::collections::{BTreeMap, VecDeque};

/// How far the companions walk behind each other.
const BEHIND: f32 = 1.;
const NEAR_DOOR: f32 = 0.5;
const OPENS: f32 = 0.4;
const STAYS_OPEN: f32 = 0.6;
const OPEN_ANGLE: f32 = 85.;
/// The dungeon's place on the screen.
const VIEW: [i32; 4] = [150, 50, 500, 500];
const HEAD: usize = 0x20;
const CELL: usize = 128;

type Point = [f32; 2];
type Line = [Point; 2];
fn minus(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}
fn plus(a: Point, b: Point, scale: f32) -> Point {
    [a[0] + b[0] * scale, a[1] + b[1] * scale]
}
fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: Point, b: Point) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}
fn unit(a: Point) -> Point {
    let long = dot(a, a).sqrt();
    if long == 0. {
        [0.; 2]
    } else {
        [a[0] / long, a[1] / long]
    }
}
/// Where two lines meet.
fn meet(a: Line, b: Line) -> Option<Point> {
    let (r, s, between) = (minus(a[1], a[0]), minus(b[1], b[0]), minus(b[0], a[0]));
    let across = cross(r, s);
    if across.abs() < 1e-8 {
        return None;
    }
    let (t, u) = (cross(between, s) / across, cross(between, r) / across);
    let inside = (0. ..=1.).contains(&t) && (0. ..=1.).contains(&u);
    inside.then(|| plus(a[0], r, t))
}
/// Where a line first enters or leaves a circle.
fn meet_circle(line: Line, middle: Point, radius: f32) -> Option<Point> {
    let (way, from) = (minus(line[1], line[0]), minus(line[0], middle));
    let (a, b, c) = (
        dot(way, way),
        2. * dot(from, way),
        dot(from, from) - radius * radius,
    );
    let root = (b * b - 4. * a * c).sqrt();
    let t = [(-b - root) / (2. * a), (-b + root) / (2. * a)]
        .into_iter()
        .find(|t| (0. ..=1.).contains(t))?;
    Some(plus(line[0], way, t))
}
/// Where a circle on its way first touches a wall, and the line it slides on.
fn touch(way: Line, radius: f32, wall: Line) -> Option<(Point, Line)> {
    let [x, y] = unit(minus(wall[1], wall[0]));
    for side in [radius, -radius] {
        let beside = wall.map(|p| plus(p, [-y, x], side));
        if let Some(hit) = meet(way, beside) {
            return Some((hit, beside));
        }
    }
    wall.into_iter().find_map(|end| {
        let hit = meet_circle(way, end, radius)?;
        Some((
            hit,
            [
                hit,
                [hit[0] - (end[1] - hit[1]), hit[1] + (end[0] - hit[0])],
            ],
        ))
    })
}
/// The part of a step that goes along a wall.
fn slide(way: Line, wall: Line) -> Point {
    let along = unit(minus(wall[1], wall[0]));
    plus(way[0], along, dot(minus(way[1], way[0]), along))
}
/// The walls and pillars of a cell, in cells.
fn walls(grid: &Grid, at: [i32; 3], doors: bool, out: &mut Vec<Line>) {
    let Some(cell) = grid.get(at) else {
        return;
    };
    let [x, z] = [at[0] as f32, at[2] as f32];
    for side in [NORTH, WEST, SOUTH, EAST] {
        let shut = doors && cell.door[side] != -1 && cell.door_turn[side] == 0.;
        if cell.wall[side] != -1 || cell.lock[side] != 0 || shut {
            out.push(edge([x, z], side));
        }
    }
    if cell.ceiling != -1 {
        // A pillar with eight sides.
        let r = if cell.ceiling == 10 { 0.35 } else { 0.5 };
        let h = r / 2.;
        let round = [
            [-h, -r],
            [h, -r],
            [r, -h],
            [r, h],
            [h, r],
            [-h, r],
            [-r, h],
            [-r, -h],
        ];
        let corner = |i: usize| plus([x, z], round[i % 8], 1.);
        out.extend((0..8).map(|i| [corner(i), corner(i + 1)]));
    }
}
fn edge([x, z]: Point, side: usize) -> Line {
    let [w, e, s, n] = [x - 0.5, x + 0.5, z - 0.5, z + 0.5];
    match side {
        NORTH => [[w, n], [e, n]],
        WEST => [[w, s], [w, n]],
        SOUTH => [[w, s], [e, s]],
        _ => [[e, s], [e, n]],
    }
}
/// The cell of a place in the picture, whose cells are 2 wide.
fn cell_of(n: f32) -> i32 {
    (n / 2.).round() as i32
}
fn sees(grid: &Grid, from: Point, to: Point, floor: i32) -> bool {
    let range = |i: usize| from[i].min(to[i]).round() as i32..=from[i].max(to[i]).round() as i32;
    let mut all = Vec::new();
    for z in range(1) {
        for x in range(0) {
            walls(grid, [x, floor, z], true, &mut all);
        }
    }
    all.into_iter().all(|wall| meet(wall, [from, to]).is_none())
}
/// Where a step ends that slides along walls and stops in corners.
fn step(grid: &Grid, from: Point, to: Point, radius: f32, floor: i32, doors: bool) -> Point {
    let mut all = Vec::new();
    let [x, z] = from.map(|n| n.round() as i32);
    for dz in -1..=1 {
        for dx in -1..=1 {
            walls(grid, [x + dx, floor, z + dz], doors, &mut all);
        }
    }
    let far = |hit: Point| dot(minus(hit, from), minus(hit, from));
    let hits = all
        .iter()
        .filter_map(|wall| touch([from, to], radius, *wall));
    let Some((_, wall)) = hits.min_by(|a, b| far(a.0).total_cmp(&far(b.0))) else {
        return to;
    };
    let to = slide([from, to], wall);
    if all
        .iter()
        .any(|wall| touch([from, to], radius, *wall).is_some())
    {
        from
    } else {
        to
    }
}

/// The height of the ground, with the steps of stairs.
fn height([x, z]: Point, floor: i32, size: f32, grid: &Grid) -> f32 {
    let (cx, cz) = (cell_of(x), cell_of(z));
    let base = floor as f32 * size;
    // How far up a stairway one stands.
    let up = |turn: i32| {
        let ([x0, z0], half) = ([cx as f32 * size, cz as f32 * size], size / 2.);
        match turn {
            0 => z - z0 + half,
            1 => x0 + half - x,
            2 => z0 + half - z,
            3 => x - x0 + half,
            _ => 0.,
        }
    };
    let stairs = |floor: i32| {
        grid.get([cx, floor, cz])
            .filter(|c| c.stairs != -1)
            .map(|c| c.stairs_turn)
    };
    if let Some(turn) = stairs(floor) {
        return base + (up(turn) * 3.).ceil() / 3.;
    }
    match stairs(floor - 1) {
        Some(turn) if (0..4).contains(&turn) => base - ((size - up(turn)) * 3.).floor() / 3.,
        _ => base,
    }
}

/// `SCT` and `ARY`: values with the names of their structures.
fn write_value(program: &Program, value: &Plain, out: &mut Vec<u8>) -> Result<()> {
    let int = |out: &mut Vec<u8>, n: i32| out.extend(n.to_le_bytes());
    let text = |out: &mut Vec<u8>, text: &[u8]| {
        out.extend(text);
        out.push(0);
    };
    match value {
        Plain::Number(n) => int(out, *n),
        Plain::Text(t) => text(out, t),
        Plain::Structure(number, members) => {
            let structure = &program.structures[*number];
            out.extend(b"SCT\0\0\0\0\0");
            text(out, &structure.name);
            int(out, members.len() as i32);
            for (member, value) in structure.members.iter().zip(members) {
                ensure!(
                    matches!(member.kind, 10..=13 | 17 | 47),
                    "a member of type {} cannot be saved",
                    member.kind
                );
                int(out, member.kind);
                write_sized(program, value, out)?;
            }
        }
        Plain::Array {
            kind,
            structure,
            items,
        } => {
            ensure!(
                matches!(kind, 14 | 16 | 17),
                "an array of type {kind} cannot be saved"
            );
            out.extend(b"ARY\0\0\0\0\0");
            int(out, *kind);
            let name = usize::try_from(*structure)
                .ok()
                .filter(|_| *kind == 17)
                .and_then(|n| program.structures.get(n));
            text(out, name.map_or(&[], |s| &s.name));
            let items = items.as_deref().unwrap_or(&[]);
            int(out, i32::try_from(items.len())?);
            for item in items {
                write_sized(program, item, out)?;
            }
        }
    }
    Ok(())
}
/// Values inside others have their length in front.
fn write_sized(program: &Program, value: &Plain, out: &mut Vec<u8>) -> Result<()> {
    if matches!(value, Plain::Number(_) | Plain::Text(_)) {
        return write_value(program, value, out);
    }
    let start = out.len();
    out.extend([0; 4]);
    write_value(program, value, out)?;
    let length = i32::try_from(out.len() - start - 4)?;
    out[start..start + 4].copy_from_slice(&length.to_le_bytes());
    Ok(())
}
fn read_value(program: &Program, kind: i32, r: &mut Reader<'_>, depth: usize) -> Result<Plain> {
    const CUT: &str = "saved values end early";
    ensure!(depth < 16, "saved values nest too deeply");
    match kind {
        10 | 11 | 47 => return Ok(Plain::Number(r.int().context(CUT)?)),
        12 => return Ok(Plain::Text(r.text().context(CUT)?)),
        13 | 14 | 16 | 17 => {}
        kind => bail!("a saved value of type {kind}"),
    }
    let length = usize::try_from(r.int().context(CUT)?)?;
    let mut r = Reader::new(r.take(length).context(CUT)?);
    let value = read_whole(program, kind == 13, &mut r, depth)?;
    ensure!(
        r.at == length,
        "saved values are followed by something unknown"
    );
    Ok(value)
}
fn read_whole(program: &Program, single: bool, r: &mut Reader<'_>, depth: usize) -> Result<Plain> {
    const CUT: &str = "saved values end early";
    r.magic(if single {
        b"SCT\0\0\0\0\0"
    } else {
        b"ARY\0\0\0\0\0"
    })
    .context("these are no saved values")?;
    if single {
        let number = plain::structure(program, &r.text().context(CUT)?)?;
        let members = &program.structures[number].members;
        ensure!(
            r.int() == Some(members.len() as i32),
            "a saved structure has other members"
        );
        let read = members.iter().map(|member| {
            ensure!(
                r.int() == Some(member.kind),
                "a saved structure has other members"
            );
            read_value(program, member.kind, r, depth + 1)
        });
        return Ok(Plain::Structure(number, read.collect::<Result<_>>()?));
    }
    let kind = r.int().context(CUT)?;
    let name = r.text().context(CUT)?;
    let structure = if kind == 17 {
        plain::structure(program, &name)? as i32
    } else {
        -1
    };
    let of = match kind {
        14 => 10,
        16 => 12,
        17 => 13,
        kind => bail!("a saved array of type {kind}"),
    };
    let count = r.items(1).context(CUT)?;
    let items = (0..count)
        .map(|_| read_value(program, of, r, depth + 1))
        .collect::<Result<_>>()?;
    Ok(Plain::Array {
        kind,
        structure,
        items: Some(items),
    })
}
/// Runs of zeros are a zero and their length.
fn squeeze(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut rest = bytes;
    while let Some((first, more)) = rest.split_first() {
        out.push(*first);
        rest = more;
        if *first == 0 {
            let zeros = 1 + more.iter().take(254).take_while(|b| **b == 0).count();
            out.push(zeros as u8);
            rest = &more[zeros - 1..];
        }
    }
    out
}
fn unsqueeze(bytes: &[u8]) -> Option<Vec<u8>> {
    let (mut out, mut bytes) = (Vec::with_capacity(bytes.len() * 2), bytes.iter());
    while let Some(byte) = bytes.next() {
        let count = if *byte == 0 {
            *bytes.next().filter(|n| **n != 0)?
        } else {
            1
        };
        out.extend(std::iter::repeat_n(*byte, count.into()));
    }
    Some(out)
}

/// The cells of a dungeon file, whose walls and doors come in this order.
const STORED: [usize; 4] = [NORTH, SOUTH, EAST, WEST];
const COUNTED: [usize; 4] = [NORTH, WEST, SOUTH, EAST];
fn cell_bytes(cell: &Cell) -> [u8; CELL] {
    let mut all = Vec::with_capacity(32);
    all.extend([cell.floor, cell.ceiling]);
    all.extend(STORED.map(|side| cell.wall[side]));
    all.extend(STORED.map(|side| cell.door[side]));
    all.extend([
        cell.stairs,
        cell.stairs_turn,
        cell.floor_shade,
        cell.ceiling_shade,
    ]);
    all.extend(STORED.map(|side| cell.wall_shade[side]));
    // Shades of doors and stairs, which are not used.
    all.extend([-1; 5]);
    all.extend(COUNTED.map(|side| cell.lock[side]));
    all.extend(COUNTED.map(|side| cell.door_turn[side].to_bits() as i32));
    all.push(cell.walked);
    let mut out = [0; CELL];
    for (to, n) in out.chunks_exact_mut(4).zip(all) {
        to.copy_from_slice(&n.to_le_bytes());
    }
    out
}
fn cell_from(bytes: &[u8]) -> Cell {
    let all = bytes
        .chunks_exact(4)
        .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect::<Vec<_>>();
    let mut cell = Cell {
        floor: all[0],
        ceiling: all[1],
        walked: all[31],
        ..Cell::default()
    };
    (
        cell.stairs,
        cell.stairs_turn,
        cell.floor_shade,
        cell.ceiling_shade,
    ) = (all[10], all[11], all[12], all[13]);
    for i in 0..4 {
        (
            cell.wall[STORED[i]],
            cell.door[STORED[i]],
            cell.wall_shade[STORED[i]],
        ) = (all[2 + i], all[6 + i], all[14 + i]);
        (cell.lock[COUNTED[i]], cell.door_turn[COUNTED[i]]) =
            (all[23 + i], f32::from_bits(all[27 + i] as u32));
    }
    cell
}
/// Storey by storey, from south to north and west to east.
fn in_file(size: [i32; 3]) -> impl Iterator<Item = [i32; 3]> {
    let [w, h, d] = size;
    (0..h).flat_map(move |y| (0..d).flat_map(move |z| (0..w).map(move |x| [x, y, z])))
}
fn write_dungeon(program: &Program, state: &Plain, grid: &Grid) -> Result<Vec<u8>> {
    let mut out = vec![0; HEAD];
    out[16] = HEAD as u8;
    write_sized(program, state, &mut out)?;
    // A cell has in front how often it comes again.
    let mut last: Option<(usize, [u8; CELL])> = None;
    for at in in_file(grid.size) {
        let bytes = cell_bytes(&grid[at]);
        match &last {
            Some((place, same)) if *same == bytes => {
                out[*place] += 1;
                if out[*place] == 255 {
                    last = None;
                }
            }
            _ => {
                last = Some((out.len(), bytes));
                out.push(0);
                out.extend(bytes);
            }
        }
    }
    let length = i32::try_from(out.len() - HEAD)?;
    out[20..24].copy_from_slice(&length.to_le_bytes());
    Ok(out)
}
/// The structure that is saved with a dungeon, and the reader at the cells.
fn read_dungeon<'a>(program: &Program, bytes: &'a [u8]) -> Result<(Plain, Reader<'a>)> {
    let head = [
        0,
        0,
        0,
        0,
        HEAD as i32,
        bytes.len() as i32 - HEAD as i32,
        0,
        0,
    ];
    let mut r = Reader::new(bytes);
    ensure!(
        head.into_iter().all(|n| r.int() == Some(n)),
        "this is no saved dungeon"
    );
    Ok((read_value(program, 13, &mut r, 0)?, r))
}
fn read_cells(size: [i32; 3], mut r: Reader<'_>) -> Result<Grid> {
    let cells = size
        .iter()
        .try_fold(1usize, |all, n| all.checked_mul(usize::try_from(*n).ok()?));
    ensure!(
        cells.is_some_and(|n| (1..=1 << 20).contains(&n)),
        "a saved dungeon of {size:?} cells"
    );
    let (mut grid, mut places) = (Grid::new(size), in_file(size));
    while let Some(count) = r.take(1) {
        let cell = cell_from(r.take(CELL).context("a saved dungeon is cut off")?);
        for _ in 0..=count[0] {
            grid[places
                .next()
                .context("a saved dungeon has too many cells")?] = cell.clone();
        }
    }
    ensure!(places.next().is_none(), "a saved dungeon has too few cells");
    Ok(grid)
}

/// The two pictures of a plate: usual, and with the pointer on it.
struct Plates([i32; 2]);
impl Plates {
    fn of(desk: &Desk<'_>, thing: i32) -> Result<Option<Self>> {
        let both = [
            desk.field(thing, "nSpPlateNormal")?,
            desk.field(thing, "nSpPlateSelect")?,
        ];
        Ok(both.iter().all(|n| *n != 0).then_some(Self(both)))
    }
    fn show(desk: &mut Desk<'_>, sprite: i32, shown: bool) -> Result<()> {
        let sprites = desk
            .bridge
            .sact
            .as_mut()
            .and_then(|s| s.sprites.as_mut())
            .context("sprites are not ready")?;
        if sprite >= 1 && sprites.get(sprite).is_some_and(|s| s.visible != shown) {
            sprites.update(desk.owner, sprite, desk.host, |s| {
                s.visible = shown;
                Ok(())
            })?;
        }
        Ok(())
    }
    fn hide(&self, desk: &mut Desk<'_>) -> Result<()> {
        self.0
            .into_iter()
            .try_for_each(|sprite| Self::show(desk, sprite, false))
    }
    /// Puts the plate with its middle on a place and shows the picture that fits.
    fn put(&self, desk: &mut Desk<'_>, middle: [i32; 2], pointer: [i32; 2]) -> Result<()> {
        let sprites = desk
            .bridge
            .sact
            .as_mut()
            .and_then(|s| s.sprites.as_mut())
            .context("sprites are not ready")?;
        let size = sprites
            .get(self.0[0])
            .map_or([0; 2], |s| s.size.map(|n| n as i32));
        let at = [middle[0] - size[0] / 2, middle[1] - size[1] / 2];
        for sprite in self.0 {
            if sprites.get(sprite).is_some_and(|s| s.position != at) {
                sprites.update(desk.owner, sprite, desk.host, |s| {
                    s.position = at;
                    Ok(())
                })?;
            }
        }
        let on = inside(pointer, [at[0], at[1], size[0], size[1]]);
        Self::show(desk, self.0[0], !on)?;
        Self::show(desk, self.0[1], on)
    }
    /// Whether the pointer is on a sprite that shows.
    fn chosen(desk: &Desk<'_>, sprite: i32, pointer: [i32; 2]) -> bool {
        let sprites = desk.bridge.sact.as_ref().and_then(|s| s.sprites.as_ref());
        let sprite = sprites
            .filter(|_| sprite != 0)
            .and_then(|s| s.get(sprite))
            .filter(|s| s.visible);
        sprite.is_some_and(|s| {
            inside(
                pointer,
                [
                    s.position[0],
                    s.position[1],
                    s.size[0] as i32,
                    s.size[1] as i32,
                ],
            )
        })
    }
}
fn inside([x, y]: [i32; 2], [left, top, w, h]: [i32; 4]) -> bool {
    (left..left + w).contains(&x) && (top..top + h).contains(&y)
}
fn point(desk: &Desk<'_>, page: i32, path: &str) -> Result<Point> {
    let path = if path.is_empty() {
        String::new()
    } else {
        format!("{path}.")
    };
    Ok([
        desk.field_real(page, &format!("{path}x"))?,
        desk.field_real(page, &format!("{path}y"))?,
    ])
}
fn pixel(desk: &Desk<'_>, page: i32) -> Result<[i32; 2]> {
    Ok([desk.field(page, "x")?, desk.field(page, "y")?])
}
/// Where the player stands: the place in the picture.
fn player(desk: &Desk<'_>, page: i32) -> Result<[f32; 3]> {
    Ok([
        desk.field_real(page, "x")?,
        desk.field_real(page, "y")?,
        desk.field_real(page, "z")?,
    ])
}

#[derive(Default)]
pub(super) struct Pastel {
    /// The sprite with the dungeon.
    pub(super) surface: i32,
    /// Where the first player walked, and with which picture; the newest last.
    way: VecDeque<([f32; 3], i32)>,
}
impl Pastel {
    pub(super) fn call(
        &mut self,
        name: &str,
        desk: &mut Desk<'_>,
        dungeon: Option<&mut Dungeon>,
    ) -> Answer {
        match name {
            "InitPastelChime2" => return truth(true),
            // The reference player does not know what it does either.
            "Field_PickUpRoadShape" => {
                log::warn!("PastelChime2.Field_PickUpRoadShape is not known");
                return truth(false);
            }
            "Field_SetSprite" => {
                self.surface = desk.int(0)?;
                return truth(true);
            }
            "Field_ClearPlayerMoveQueue" => {
                self.way.clear();
                return nothing();
            }
            "JudgeHitWall" => return hit_wall(desk),
            "AdjustMovePos" => {
                let read = |desk: &Desk<'_>, i: usize| {
                    Ok::<_, anyhow::Error>([
                        f32::from_bits(desk.now(i)? as u32),
                        f32::from_bits(desk.now(i + 1)? as u32),
                    ])
                };
                let (to, from) = (read(desk, 0)?, [desk.real(2)?, desk.real(3)?]);
                let wall = [
                    [desk.real(4)?, desk.real(5)?],
                    [desk.real(6)?, desk.real(7)?],
                ];
                set_all(desk, 0, slide([from, to], wall))?;
                return truth(true);
            }
            "str_erase_found" => {
                let (from, key) = (desk.text(0)?, desk.text(1)?);
                if !key.is_empty() {
                    let (mut out, mut rest) = (Vec::with_capacity(from.len()), &from[..]);
                    while let Some(at) = rest.windows(key.len()).position(|part| part == key) {
                        out.extend(&rest[..at]);
                        rest = &rest[at + key.len()..];
                    }
                    out.extend(rest);
                    desk.set_text(0, out)?;
                }
                return nothing();
            }
            "SaveArray" | "SaveStringArray" => {
                let array =
                    desk.plain_array(desk.page(1)?, if name == "SaveArray" { 14 } else { 16 })?;
                let mut out = Vec::new();
                write_value(&desk.machine.program, &array, &mut out)?;
                let done = desk.write_file(&desk.text(0)?, squeeze(&out))?;
                return truth(done);
            }
            "LoadArray" | "LoadStringArray" => {
                let Some(file) = desk.named_file(&desk.text(0)?)? else {
                    return truth(false);
                };
                let Some(bytes) = unsqueeze(&file) else {
                    return truth(false);
                };
                let program = desk.machine.program.clone();
                let array = read_whole(&program, false, &mut Reader::new(&bytes), 0)?;
                desk.put(desk.page(1)?, &array)?;
                return truth(true);
            }
            "File_Delete" => {
                let name = desk.files.hll_path(&desk.text(0)?, Mount::Save)?.1;
                let done = remove(desk, move |file| file == name)?;
                return truth(done > 0);
            }
            "File_CreateDummy" => {
                let done = desk.write_file(&desk.text(0)?, vec![0])?;
                return truth(done);
            }
            "DungeonDataExist" => {
                let found = desk.named_file(&dungeon_file(desk.int(0)?))?.is_some();
                return truth(found);
            }
            "DungeonDataToSaveData" | "DungeonDataFromSaveData" => {
                let done = copy_dungeons(desk, desk.int(0)?, name == "DungeonDataToSaveData")?;
                return truth(done);
            }
            "Field_QuerySelectedObjectPlate" | "Field_QuerySelectedDoorPlate" => {
                return chosen(desk, name.contains("Door"));
            }
            "Field_CheckObjectHit" => return hits(desk),
            _ => {}
        }
        let Some(dungeon) = dungeon else {
            const KNOWN: [&str; 14] = [
                "DungeonDataSave",
                "DungeonDataLoad",
                "AutoDungeonE_Create",
                "Field_GetDoors",
                "Field_UpdateDoorNamePlate",
                "Field_UpdateObjectNamePlate",
                "Field_UpdateObjectAnime",
                "Field_UpdateEnemyPos",
                "Field_CalcY",
                "Field_CalcCamera",
                "Field_CheckLook",
                "Field_CalcMove",
                "Field_UpdatePlayersUnit",
                "Field_UpdateDoors",
            ];
            if !KNOWN.contains(&name) {
                return Ok(None);
            }
            log::warn!(
                "PastelChime2.{name}: there is no dungeon on sprite {}",
                self.surface
            );
            return truth(false);
        };
        match name {
            "DungeonDataSave" => {
                let Some(grid) = &dungeon.grid else {
                    return truth(false);
                };
                let state = desk.plain(desk.field(desk.page(1)?, "m_dsd")?)?;
                let bytes = write_dungeon(&desk.machine.program, &state, grid)?;
                let done = desk.write_file(&dungeon_file(desk.int(0)?), bytes)?;
                truth(done)
            }
            "DungeonDataLoad" => {
                let Some(file) = desk.named_file(&dungeon_file(desk.int(0)?))? else {
                    return truth(false);
                };
                let program = desk.machine.program.clone();
                let (state, cells) = read_dungeon(&program, &file)?;
                let place = desk.field(desk.page(1)?, "m_dsd")?;
                desk.put(place, &state)?;
                let axis = |axis: &str| desk.field(place, &format!("xyzMapSize.{axis}"));
                let grid = read_cells([axis("x")?, axis("y")?, axis("z")?], cells)?;
                let walked = grid.cells.iter().map(|c| c.walked).collect();
                dungeon.set_grid(grid, desk)?;
                dungeon.set_walked(walked);
                truth(true)
            }
            "AutoDungeonE_Create" => {
                let [complexity, walls, floors, w, h, locked] = desk.ints(3)?;
                let (floor, seed) = (desk.int(0)?, desk.host.now_ms() as u32);
                let order = Order {
                    floor,
                    complexity,
                    walls,
                    floors,
                    size: [w, h],
                    locked,
                    seed,
                };
                let made = desk.work(move |_| field::generate(&order))?;
                let (grid, marks) = made.as_ref();
                let program = desk.machine.program.clone();
                let number = plain::structure(&program, b"pos_t")?;
                let (x, y) = (
                    plain::member(&program, number, "x")?,
                    plain::member(&program, number, "y")?,
                );
                let kinds = [
                    ("aposItem", field::ITEM),
                    ("aposEnemy", field::ENEMY),
                    ("aposTrap", field::TRAP),
                    ("aposNoTreasure", field::NO_TREASURE),
                    ("aposNoMonster", field::NO_MONSTER),
                    ("aposNoTrap", field::NO_TRAP),
                ];
                let to = desk.page(9)?;
                for (name, kind) in kinds {
                    let places = (0i32..)
                        .zip(marks)
                        .filter(|(_, marks)| *marks & kind != 0)
                        .map(|(i, _)| {
                            let mut place = Plain::empty(&program, number)?;
                            if let Plain::Structure(_, members) = &mut place {
                                (members[x], members[y]) =
                                    (Plain::Number(i % w), Plain::Number(i / w));
                            }
                            Ok(place)
                        });
                    let items = Some(places.collect::<Result<_>>()?);
                    desk.put(
                        desk.field(to, name)?,
                        &Plain::Array {
                            kind: 17,
                            structure: number as i32,
                            items,
                        },
                    )?;
                }
                desk.set(1, grid.start[0])?;
                desk.set(2, grid.start[1])?;
                dungeon.set_grid(grid.clone(), desk)?;
                nothing()
            }
            "Field_CalcCamera" => {
                let [x, y, z, turn, up] = reals(desk, 0)?;
                let (long, side, pitch) = (desk.real(5)?, turn.to_radians(), up.to_radians());
                let away = [
                    side.cos() * pitch.cos(),
                    pitch.sin(),
                    side.sin() * pitch.cos(),
                ]
                .map(|n| n * long);
                dungeon.set_camera([x + away[0], y + away[1], z + away[2]], turn - 270., -up);
                nothing()
            }
            "Field_UpdatePlayersUnit" => {
                self.follow(dungeon, desk)?;
                nothing()
            }
            "Field_UpdateObjectAnime" => {
                let time = desk.int(0)?;
                for thing in desk.field_items(desk.page(1)?, "m_dsd.aObject")? {
                    let get = |name: &str| desk.field(thing, name);
                    let (kind, chara, pictures) =
                        (get("nType")?, get("nChara")?, get("nAnimeFrameNum")?.max(1));
                    let turn = (time / 100).wrapping_add(chara).rem_euclid(pictures);
                    let picture = match (kind, get("nAppearanceCount")?) {
                        (1..=3, 1..) => pictures * 2 - get("nAppearanceCount")? * 16 / 400,
                        (1..=3 | 11..=13, _) => turn,
                        _ => continue,
                    };
                    dungeon.set_figure(chara, |figure| figure.picture = picture);
                }
                nothing()
            }
            _ => {
                let Some(grid) = dungeon.grid.clone() else {
                    return if Self::NEED_MAP.contains(&name) {
                        truth(false)
                    } else {
                        Ok(None)
                    };
                };
                on_map(name, desk, dungeon, &grid)
            }
        }
    }
    const NEED_MAP: [&str; 8] = [
        "Field_CalcY",
        "Field_CheckLook",
        "Field_CalcMove",
        "Field_GetDoors",
        "Field_UpdateDoors",
        "Field_UpdateEnemyPos",
        "Field_UpdateDoorNamePlate",
        "Field_UpdateObjectNamePlate",
    ];
    /// Lets the companions go where the first player went.
    fn follow(&mut self, dungeon: &mut Dungeon, desk: &mut Desk<'_>) -> Result<()> {
        let at: [f32; 3] = reals(desk, 0)?;
        let [first, second, third] = [desk.int(3)?, desk.int(7)?, desk.int(11)?];
        let (picture, walking) = (desk.int(12)?, desk.flag(13)?);
        if self.way.back().is_none_or(|(last, _)| *last != at) {
            self.way.push_back((at, picture));
        }
        let (mut gone, mut old) = (0., 0);
        let mut others = [self.way[0]; 2];
        let mut next = 0;
        'way: for i in (1..self.way.len()).rev() {
            let ((a, _), (b, picture)) = (self.way[i - 1], self.way[i]);
            let step = (0..3).map(|n| (b[n] - a[n]).powi(2)).sum::<f32>().sqrt();
            gone += step;
            while gone >= BEHIND * (next + 1) as f32 {
                let t = (gone - BEHIND * (next + 1) as f32) / step;
                others[next] = ([0, 1, 2].map(|n| a[n] + (b[n] - a[n]) * t), picture);
                next += 1;
                if next == 2 {
                    old = i - 1;
                    break 'way;
                }
            }
        }
        self.way.drain(..old);
        dungeon.set_figure(first, |figure| figure.at = [at[0], at[1], -at[2]]);
        for (chara, place, (at, picture)) in [(second, 4, others[0]), (third, 8, others[1])] {
            let picture = if walking { picture } else { picture & !3 };
            if chara != 0 {
                dungeon.set_figure(chara, |figure| {
                    (figure.at, figure.picture) = ([at[0], at[1], -at[2]], picture)
                });
            }
            set_all(desk, place, at)?;
        }
        Ok(())
    }
}
fn on_map(name: &str, desk: &mut Desk<'_>, dungeon: &mut Dungeon, grid: &Grid) -> Answer {
    match name {
        "Field_CalcY" => float(height(reals(desk, 0)?, desk.int(2)?, desk.real(3)?, grid)),
        "Field_CheckLook" => {
            let [x, y, to_x, to_y] = reals(desk, 0)?;
            truth(sees(grid, [x, y], [to_x, to_y], desk.int(4)?))
        }
        "Field_CalcMove" => {
            let [x, y, dx, dy, radius, time, pace] = reals(desk, 2)?;
            let to = plus([x, y], [dx, dy], time / pace);
            let to = step(grid, [x, y], to, radius, desk.int(9)?, desk.flag(11)?);
            set_all(desk, 0, to)?;
            truth(true)
        }
        "Field_GetDoors" => {
            let doors = doors(&desk.machine.program, grid, desk.int(1)?)?;
            desk.put(desk.page(0)?, &doors)?;
            nothing()
        }
        "Field_UpdateDoors" => {
            let mut players = vec![reals(desk, 4)?];
            for (place, there) in [(7, 14), (10, 15)] {
                if desk.flag(there)? {
                    players.push(reals(desk, place)?);
                }
            }
            if grid.get(players[0].map(cell_of)).is_none() {
                return nothing();
            }
            let turned = turn_doors(grid, &players);
            let last = |open: bool| {
                turned
                    .iter()
                    .rev()
                    .find(|d| d.open == open)
                    .map(|d| grid[d.at].door[d.side])
            };
            for (i, open) in [true, false].into_iter().enumerate() {
                desk.set(i, last(open).is_some().into())?;
                desk.set(2 + i, last(open).unwrap_or(0))?;
            }
            for Turned { at, side, open } in turned {
                let angle = if open { OPEN_ANGLE } else { 0. };
                dungeon.change(at, false, |cell| cell.door_turn[side] = angle);
                dungeon.change(beside(at, side), false, |cell| {
                    cell.door_turn[(side + 2) % 4] = 0. - angle
                });
            }
            nothing()
        }
        "Field_UpdateEnemyPos" => {
            let (time, page) = (desk.int(0)?, desk.page(1)?);
            let (state, size) = (
                desk.field(page, "m_dsd")?,
                desk.field_real(page, "m_drd.fBlockSize")?,
            );
            let [x, _, z] = player(desk, desk.field(state, "fxyz")?)?.map(|n| n / size);
            let floor = desk.field(state, "nFloor")?;
            for thing in desk.field_items(state, "aObject")? {
                if let Some(at) = chase(desk, thing, time, grid, [x, z], floor)? {
                    let chara = desk.field(thing, "nChara")?;
                    let at = [at[0] * size, floor as f32 * size, -at[1] * size];
                    dungeon.set_figure(chara, |figure| figure.at = at);
                }
            }
            nothing()
        }
        "Field_UpdateDoorNamePlate" => {
            let (doors, place, walking) = (desk.array(0)?, desk.page(1)?, desk.flag(2)?);
            let (floor, size) = (desk.int(3)?, desk.real(4)?);
            let [x, _, z] = player(desk, place)?.map(|n| n / size);
            let view = desk.page(5)?;
            let view = [
                desk.field(view, "x")?,
                desk.field(view, "y")?,
                desk.field(view, "w")?,
                desk.field(view, "h")?,
            ];
            let pointer = pixel(desk, desk.page(6)?)?;
            for door in doors {
                let Some(plates) = Plates::of(desk, door)? else {
                    continue;
                };
                if walking {
                    plates.hide(desk)?;
                    continue;
                }
                let middle = [desk.field_real(door, "fXc")?, desk.field_real(door, "fYc")?];
                let far = minus([x, z], middle);
                let here = [desk.field(door, "nX")?, desk.field(door, "nY")?]
                    == [x.round() as i32, z.round() as i32];
                if !here || dot(far, far) > NEAR_DOOR * NEAR_DOOR {
                    continue;
                }
                let at = [middle[0] * size, floor as f32 * size + 1., middle[1] * size];
                match dungeon
                    .on_screen(at)
                    .filter(|at| inside(*at, [0, 0, view[2], view[3]]))
                {
                    Some(at) => plates.put(desk, [view[0] + at[0], view[1] + at[1]], pointer)?,
                    None => plates.hide(desk)?,
                }
            }
            nothing()
        }
        "Field_UpdateObjectNamePlate" => {
            let page = desk.page(0)?;
            let [enemies, treasures, traps, others] = reals(desk, 1)?;
            let (state, moment) = (desk.field(page, "m_dsd")?, desk.field(page, "m_drd")?);
            let me = player(desk, desk.field(state, "fxyz")?)?;
            let floor = desk.field(state, "nFloor")?;
            let (walking, running) = (
                desk.field(moment, "bWalking")? != 0,
                desk.field(moment, "bRun")? != 0,
            );
            let size = desk.field_real(moment, "fBlockSize")?;
            let pointer = pixel(desk, desk.field(moment, "posMouse")?)?;
            for thing in desk.field_items(state, "aObject")? {
                let Some(plates) = Plates::of(desk, thing)? else {
                    continue;
                };
                let found = desk.field(thing, "bFound")? != 0;
                let place = point(desk, thing, "fpos")?;
                let at = [place[0] * size, floor as f32 * size, place[1] * size];
                let range = match desk.field(thing, "nType")? {
                    1..=3 => enemies,
                    4 => treasures,
                    5 => traps,
                    _ => others,
                };
                let near = (0..3).map(|i| (at[i] - me[i]).powi(2)).sum::<f32>() <= range * range;
                let shown = desk.field(thing, "bValidNamePlate")? != 0
                    && !walking
                    && (found || !running)
                    && near
                    && sees(grid, [me[0] / size, me[2] / size], place, floor);
                let on = dungeon
                    .on_screen(at)
                    .filter(|at| shown && inside(*at, [0, 0, VIEW[2], VIEW[3]]));
                match on {
                    Some(at) => plates.put(desk, [VIEW[0] + at[0], VIEW[1] + at[1]], pointer)?,
                    None => plates.hide(desk)?,
                }
            }
            nothing()
        }
        _ => Ok(None),
    }
}
/// One frame of a monster: it waits, comes nearer, or goes home. Gives its new place.
fn chase(
    desk: &mut Desk<'_>,
    thing: i32,
    time: i32,
    grid: &Grid,
    player: Point,
    floor: i32,
) -> Result<Option<Point>> {
    for wait in ["nAppearanceCount", "nStopCount"] {
        let left = desk.field(thing, wait)?;
        if left > 0 {
            desk.set_field(thing, wait, left.saturating_sub(time).max(0))?;
            return Ok(None);
        }
    }
    let (pace, sense) = (
        desk.field_real(thing, "fWalkStep")?,
        desk.field_real(thing, "fSenseRange")?,
    );
    if pace == 0. || sense == 0. || desk.field(thing, "bFound")? == 0 {
        return Ok(None);
    }
    let at = point(desk, thing, "fpos")?;
    let mut to = minus(player, at);
    if !sees(grid, at, player, floor) {
        desk.set_field(thing, "nEventType", 0)?;
        to = minus(point(desk, thing, "fposBase")?, at);
    } else if dot(to, to) > sense * sense {
        desk.set_field(thing, "nEventType", 0)?;
        return Ok(None);
    }
    let far = dot(to, to).sqrt();
    if far < 1e-3 {
        return Ok(None);
    }
    // The speed as the reference player found it: along both axes at least 1.
    let way = to.map(|n| {
        if n.abs() < (far / n).abs() {
            n
        } else {
            far / n
        }
    });
    let next = step(
        grid,
        at,
        plus(at, way, time as f32 / pace),
        desk.field_real(thing, "fHitRange")?,
        floor,
        true,
    );
    desk.set_field(thing, "fpos.x", next[0].to_bits() as i32)?;
    desk.set_field(thing, "fpos.y", next[1].to_bits() as i32)?;
    Ok(Some(next))
}
/// The doors of a storey, as the script's `door_t`.
fn doors(program: &Program, grid: &Grid, floor: i32) -> Result<Plain> {
    let number = plain::structure(program, b"door_t")?;
    let mut all = Vec::new();
    for z in 0..grid.size[2] {
        for x in 0..grid.size[0] {
            let Some(cell) = grid.get([x, floor, z]) else {
                continue;
            };
            for side in [NORTH, SOUTH, WEST, EAST]
                .into_iter()
                .filter(|side| cell.door[*side] != -1)
            {
                let [a, mut b] = edge([x as f32, z as f32], side);
                let middle = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
                if side == SOUTH {
                    // So in the reference player.
                    b[1] -= 1.;
                }
                let mut door = Plain::empty(program, number)?;
                let numbers = [
                    ("nX", x),
                    ("nY", z),
                    ("nDir", side as i32),
                    ("nLock", cell.lock[side]),
                ];
                let places = [
                    ("fX1", a[0]),
                    ("fY1", a[1]),
                    ("fX2", b[0]),
                    ("fY2", b[1]),
                    ("fXc", middle[0]),
                    ("fYc", middle[1]),
                ];
                if let Plain::Structure(_, members) = &mut door {
                    let numbers = numbers.map(|(name, n)| (name, Plain::Number(n)));
                    for (name, value) in numbers
                        .into_iter()
                        .chain(places.map(|(name, n)| (name, Plain::float(n))))
                    {
                        members[plain::member(program, number, name)?] = value;
                    }
                }
                all.push(door);
            }
        }
    }
    let items = Some(all).filter(|all| !all.is_empty());
    Ok(Plain::Array {
        kind: 17,
        structure: number as i32,
        items,
    })
}
struct Turned {
    at: [i32; 3],
    side: usize,
    open: bool,
}
/// The doors that somebody comes near to or has left.
fn turn_doors(grid: &Grid, players: &[[f32; 3]]) -> Vec<Turned> {
    let mut near = BTreeMap::new();
    let cells = players.iter().map(|p| p.map(cell_of)).collect::<Vec<_>>();
    for (at, [x, _, z]) in cells.iter().zip(players) {
        let Some(cell) = grid.get(*at) else {
            continue;
        };
        let [cx, cz] = [at[0] as f32 * 2., at[2] as f32 * 2.];
        let far = [cz + 1. - z, x - cx + 1., z - cz + 1., cx + 1. - x];
        for side in (0..4).filter(|side| cell.door[*side] != -1 && cell.lock[*side] == 0) {
            let [open, stay] = near.entry((*at, side)).or_insert([false; 2]);
            *open |= far[side] < OPENS;
            *stay |= far[side] <= STAYS_OPEN;
        }
    }
    let range = |axis: usize| {
        let all = || cells.iter().map(|c| c[axis]);
        all().min().unwrap_or(0) - 1..=all().max().unwrap_or(0) + 1
    };
    let mut angles = BTreeMap::new();
    let mut out = Vec::new();
    for z in range(2) {
        for y in range(1) {
            for x in range(0) {
                let at = [x, y, z];
                let Some(cell) = grid.get(at) else {
                    continue;
                };
                let state = |at: [i32; 3], side: usize| {
                    near.get(&(at, side)).copied().unwrap_or([false; 2])
                };
                for (open, side) in [true, false]
                    .into_iter()
                    .flat_map(|open| (0..4).map(move |side| (open, side)))
                {
                    let (there, other) = (beside(at, side), (side + 2) % 4);
                    let angle = *angles.get(&(at, side)).unwrap_or(&cell.door_turn[side]);
                    let turns = if open {
                        state(at, side)[0] && angle == 0.
                    } else {
                        !state(at, side)[1] && !state(there, other)[1] && angle != 0.
                    };
                    if turns {
                        let angle = if open { OPEN_ANGLE } else { 0. };
                        angles.insert((at, side), angle);
                        angles.insert((there, other), 0. - angle);
                        out.push(Turned { at, side, open });
                    }
                }
            }
        }
    }
    out
}

/// Numbers in a row from an argument on.
fn reals<const N: usize>(desk: &Desk<'_>, from: usize) -> Result<[f32; N]> {
    let mut out = [0.; N];
    for (i, n) in out.iter_mut().enumerate() {
        *n = desk.real(from + i)?;
    }
    Ok(out)
}
fn set_all<const N: usize>(desk: &mut Desk<'_>, from: usize, values: [f32; N]) -> Result<()> {
    values
        .iter()
        .enumerate()
        .try_for_each(|(i, n)| desk.set(from + i, n.to_bits() as i32))
}
fn hit_wall(desk: &mut Desk<'_>) -> Answer {
    let [x, y, to_x, to_y, radius] = reals(desk, 0)?;
    let [x1, y1, x2, y2] = reals(desk, 11)?;
    let wall = [[x1, y1], [x2, y2]];
    match touch([[x, y], [to_x, to_y]], radius, wall).filter(|_| desk.flag(15).unwrap_or(false)) {
        None => truth(false),
        Some((hit, [a, b])) => {
            set_all(desk, 5, [hit[0], hit[1], a[0], a[1], b[0], b[1]])?;
            truth(true)
        }
    }
}
/// Gives the thing or door whose plate the pointer is on.
fn chosen(desk: &mut Desk<'_>, doors: bool) -> Answer {
    let (pointer, page) = (pixel(desk, desk.page(1)?)?, desk.page(2)?);
    for thing in desk.field_items(
        page,
        if doors {
            "m_drd.aDoorTable"
        } else {
            "m_dsd.aObject"
        },
    )? {
        if Plates::chosen(desk, desk.field(thing, "nSpPlateSelect")?, pointer) {
            let copy = desk.plain(thing)?;
            desk.put(desk.page(0)?, &copy)?;
            return truth(true);
        }
    }
    truth(false)
}
/// Lists the things that the player has just touched or left.
fn hits(desk: &mut Desk<'_>) -> Answer {
    let page = desk.page(1)?;
    let size = desk.field_real(page, "m_drd.fBlockSize")?;
    let [x, _, z] = player(desk, desk.field(page, "m_dsd.fxyz")?)?.map(|n| n / size);
    let (mut changed, mut structure) = (Vec::new(), -1);
    for thing in desk.field_items(page, "m_dsd.aObject")? {
        let far = minus([x, z], point(desk, thing, "fpos")?);
        let hit = i32::from(dot(far, far) < desk.field_real(thing, "fHitRange")?.powi(2));
        if desk.field(thing, "bHit")? != hit {
            desk.set_field(thing, "bHit", hit)?;
            let copy = desk.plain(thing)?;
            if let Plain::Structure(number, _) = &copy {
                structure = *number as i32;
            }
            changed.push(copy);
        }
    }
    let items = Some(changed).filter(|all| !all.is_empty());
    desk.put(
        desk.page(0)?,
        &Plain::Array {
            kind: 17,
            structure,
            items,
        },
    )?;
    nothing()
}
fn dungeon_file(number: i32) -> Vec<u8> {
    format!("P2DGN{number:03}.DSD").into_bytes()
}
/// Removes files of the save folder and says how many.
fn remove(desk: &mut Desk<'_>, which: impl Fn(&str) -> bool + Send + 'static) -> Outcome<usize> {
    let storage = desk.host.storage(desk.owner)?;
    let count = desk.work(move |_| {
        let mut count = 0;
        for name in storage
            .list(Mount::Save, "")?
            .iter()
            .filter(|name| which(name))
        {
            storage.remove(&VfsPath::new(Mount::Save, name)?)?;
            count += 1;
        }
        Ok(count)
    })?;
    Ok(*count)
}
/// Copies the dungeons of the running game to those of a saved game or back;
/// what was there before goes.
fn copy_dungeons(desk: &mut Desk<'_>, number: i32, save: bool) -> Outcome<bool> {
    let storage = desk.host.storage(desk.owner)?;
    let done = desk.work(move |_| {
        let start = format!("{number:03}");
        let ends = |name: &str, end: &str| {
            name.len() > 4
                && name.is_char_boundary(name.len() - 4)
                && name[name.len() - 4..].eq_ignore_ascii_case(end)
        };
        let files = storage.list(Mount::Save, "")?;
        let running = |name: &&String| ends(name, ".DSD");
        let saved = |name: &&String| ends(name, ".DSA") && name.starts_with(&start);
        let path = |name: &str| VfsPath::new(Mount::Save, name);
        let from = files
            .iter()
            .filter(|n| if save { running(n) } else { saved(n) })
            .collect::<Vec<_>>();
        for name in files
            .iter()
            .filter(|n| if save { saved(n) } else { running(n) })
        {
            storage.remove(&path(name)?)?;
        }
        for name in from {
            let body = &name[..name.len() - 4];
            let to = if save {
                format!("{start}{body}.DSA")
            } else {
                format!("{}.DSD", &body[start.len()..])
            };
            storage.write_atomic(&path(&to)?, &storage.read(&path(name)?)?)?;
        }
        Ok(true)
    })?;
    Ok(*done)
}
