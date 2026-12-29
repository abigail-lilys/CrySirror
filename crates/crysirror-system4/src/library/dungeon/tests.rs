//! Dungeons of made-up data: files, mazes, maps and what is seen.
use super::super::tests::{
    Arg::{self, Float, Int, Ref, Row, Text},
    Bench, Done, picture,
};
use super::{
    super::{Canvas, plain::Plain},
    *,
};
use crate::ain::{Structure, Variable};

/// A row of three cells to the north, with walls round them.
fn row() -> Grid {
    let mut grid = Grid::new([1, 1, 3]);
    for z in 0..3 {
        let cell = &mut grid[[0, 0, z]];
        (cell.floor, cell.ceiling, cell.enter) = (0, 0, 1);
        (cell.wall[WEST], cell.wall[EAST]) = (0, 0);
    }
    grid[[0, 0, 0]].wall[SOUTH] = 0;
    grid[[0, 0, 2]].wall[NORTH] = 1;
    grid
}
/// The same as a file of version 10, whose cells end in one of two ways.
fn file(grid: &Grid, field: bool) -> Vec<u8> {
    fn put(out: &mut Vec<u8>, all: impl IntoIterator<Item = i32>) {
        all.into_iter().for_each(|n| out.extend(n.to_le_bytes()));
    }
    let mut out = b"DUGN".to_vec();
    put(&mut out, [10].into_iter().chain(grid.size).chain([0; 10]));
    let stored = [NORTH, SOUTH, EAST, WEST];
    for cell in &grid.cells {
        put(&mut out, [cell.floor, cell.ceiling]);
        put(&mut out, stored.map(|side| cell.wall[side]));
        put(&mut out, stored.map(|side| cell.door[side]));
        put(
            &mut out,
            [
                cell.stairs,
                cell.stairs_turn,
                cell.floor_shade,
                cell.ceiling_shade,
            ],
        );
        put(&mut out, stored.map(|side| cell.wall_shade[side]));
        put(
            &mut out,
            [0; 7]
                .into_iter()
                .chain([cell.enter, 0, 0, 0, 0, cell.event]),
        );
        put(&mut out, stored.map(|side| cell.side_event[side]));
        for _ in 0..6 {
            put(&mut out, [1]);
            out.extend(b"text\0");
        }
        if field {
            put(
                &mut out,
                cell.lock
                    .into_iter()
                    .chain(cell.door_turn.map(|n| n.to_bits() as i32))
                    .chain([cell.walked]),
            );
        } else {
            put(&mut out, [0, cell.battle_back]);
        }
    }
    out.push(0);
    put(
        &mut out,
        [0; 7]
            .into_iter()
            .chain([0; 3].into_iter().filter(|_| field)),
    );
    out
}
/// A set with one or two pictures of each kind in one colour.
fn pictures() -> Vec<u8> {
    let mut out = b"DTEX".to_vec();
    [0i32, 7, 2]
        .into_iter()
        .for_each(|n| out.extend(n.to_le_bytes()));
    let colors = [
        [200, 0, 0, 255],
        [0, 200, 0, 255],
        [0, 0, 200, 255],
        [9; 4],
        [9; 4],
        [50, 60, 70, 255],
        [0, 0, 0, 128],
    ];
    for (kind, color) in colors.into_iter().enumerate() {
        out.extend(2i32.to_le_bytes());
        for n in 0..2 {
            // The second wall is white.
            let file = picture([2, 2], if (kind, n) == (0, 1) { [255; 4] } else { color });
            out.extend((file.len() as i32).to_le_bytes());
            out.extend(file);
        }
    }
    out
}

#[test]
fn files_are_read_and_shades_chosen() {
    let mut grid = row();
    grid[[0, 0, 1]].event = 12;
    assert_eq!(
        Grid::parse(&file(&grid, true), true).unwrap().cells,
        grid.cells
    );
    let read = Grid::parse(&file(&grid, false), false).unwrap();
    assert_eq!((read.size, &read.cells), (grid.size, &grid.cells));
    assert!(Grid::parse(&file(&grid, false)[..200], false).is_err());
    grid.shade();
    let shades = |z: i32| {
        let cell = &grid[[0, 0, z]];
        (cell.floor_shade, cell.ceiling_shade, cell.wall_shade)
    };
    // In the middle there are walls on both sides, at the ends on three.
    assert_eq!(shades(1), (1, 1, [-1, 4, -1, 4]));
    assert_eq!(shades(0), (2, 2, [-1, 3, 14, 5]));
    assert_eq!(shades(2).0, 0);
    assert_eq!(grid.seen_from([0, 0, 2]), [2, 1, 0]);
}
#[test]
fn mazes_depend_on_their_number_alone() {
    for level in [1, 2, 77, 300] {
        let mut grid = maze::generate(level);
        assert_eq!(grid.cells, maze::generate(level).cells);
        assert_eq!(grid.cells.iter().filter(|c| c.event == 17).count(), 1);
        assert_eq!(grid.cells.iter().filter(|c| c.event == 11).count(), 1);
        assert_ne!(grid.start, grid.exit);
        let start = grid.start;
        maze::mark_way(&mut grid, start);
        let far = grid[[grid.exit[0], 0, grid.exit[1]]].step;
        assert!(far > 0, "the exit of level {level} is reached");
        // The way is marked step by step.
        assert_eq!(
            grid.cells.iter().filter(|c| c.step >= 0).count() as i32,
            far + 1
        );
        // Walls stand on both sides of the rock or on none.
        for at in grid.places().filter(|at| grid[*at].floor >= 0) {
            for side in 0..4 {
                let open = grid.get(beside(at, side)).is_some_and(|c| c.floor >= 0);
                assert_eq!(
                    grid[at].wall[side] == -1,
                    open,
                    "level {level} {at:?} {side}"
                );
            }
        }
    }
    assert_ne!(maze::generate(1).cells, maze::generate(2).cells);
}
#[test]
fn random_dungeons_hang_together() {
    for seed in 0..40 {
        let order = field::Order {
            floor: 1,
            complexity: 20,
            walls: 1,
            floors: 1,
            size: [30, 24],
            locked: 30,
            seed,
        };
        let (grid, marks) = field::generate(&order).unwrap();
        let [w, h] = order.size;
        // Both sides of a door agree, and one can walk from the start to the exit.
        for at in grid.places().filter(|at| at[1] == 1) {
            for side in 0..4 {
                let near = beside(at, side);
                let (here, there) = (&grid[at], grid.get(near));
                let other = (side + 2) % 4;
                if here.door[side] != -1 {
                    let there = there.expect("a door leads somewhere");
                    assert_eq!(
                        (there.door[other], there.lock[other]),
                        (0, here.lock[side]),
                        "seed {seed} {at:?} {side}"
                    );
                }
            }
        }
        let at = |[x, y]: [i32; 2]| [x, 1, y];
        let (start, exit) = (at(grid.start), at(grid.exit));
        assert_eq!(grid[[exit[0], 0, exit[2]]].stairs, 1);
        let (mut seen, mut queue) = (vec![false; grid.cells.len()], vec![start]);
        while let Some(at) = queue.pop() {
            if std::mem::replace(&mut seen[grid.place(at).unwrap()], true) {
                continue;
            }
            let open =
                |side: &usize| grid[at].wall[*side] == -1 && grid.get(beside(at, *side)).is_some();
            queue.extend((0..4).filter(open).map(|side| beside(at, side)));
        }
        assert!(
            seen[grid.place(exit).unwrap()],
            "seed {seed}: the exit is reached"
        );
        assert_eq!(marks.len() as i32, w * h);
        assert!(marks.iter().any(|m| m & field::ITEM != 0));
        assert_eq!(
            marks[(grid.start[0] + grid.start[1] * w) as usize]
                & (field::ITEM | field::ENEMY | field::TRAP),
            0
        );
    }
}
#[test]
fn notes_about_the_way_hold_several_maps() {
    let mut grid = row();
    grid.cells[1].walked = 1;
    let notes = walked::write(vec![], 4, &grid);
    assert_eq!(notes, [0, 1, 4, 1, 1, 3, 0, 1, 0]);
    let notes = walked::write(notes, 9, &grid);
    assert_eq!((notes.len(), notes[1]), (16, 2));
    grid.cells[2].walked = 1;
    let notes = walked::write(notes, 4, &grid);
    assert_eq!(walked::read(&notes, 4, &grid), Some(Some(vec![0, 1, 1])));
    assert_eq!(walked::read(&notes, 9, &grid), Some(Some(vec![0, 1, 0])));
    assert_eq!(walked::read(&notes, 5, &grid), Some(None));
    assert_eq!(walked::read(&notes[..12], 9, &grid), None);
    let single = walked::write_single(&grid);
    assert_eq!(walked::read_single(&single, &grid), Some(vec![0, 1, 1]));
    assert_eq!(walked::read_single(&single[1..], &grid), None);
}
#[test]
fn a_model_and_the_sounds_are_read() {
    let mut out = b"name\0POO\0\0\0\0\0".to_vec();
    for n in [1, 0, 1, 3] {
        out.extend(i32::to_le_bytes(n));
    }
    for n in [0., 0., 1., 1., 0., 1., 0., 1., 1.] {
        out.extend(f32::to_le_bytes(n));
    }
    for n in [1, 0, 0, 1, 2] {
        out.extend(i32::to_le_bytes(n));
    }
    for n in [0., 0., 1., 0., 0., 1.] {
        out.extend(f32::to_le_bytes(n));
    }
    let mut lin = b"POL\0\0\0\0\0".to_vec();
    for n in [1, 0, 8, 1, 32, out.len() as i32] {
        lin.extend(i32::to_le_bytes(n));
    }
    assert_eq!(lin.len(), 32);
    lin.extend(&out);
    let things = Things::parse(Arc::new(lin)).unwrap();
    let model = things.models[0].as_ref().unwrap();
    assert_eq!(
        model.parts,
        [(
            0,
            vec![[
                [0., 0., -1., 0., 0.],
                [0., 1., -1., 0., 1.],
                [1., 0., -1., 1., 0.]
            ]]
        )]
    );

    let mut tes = b"TES\0\0\0\0\0".to_vec();
    for n in [2, 2, 5, 6, 7, 8] {
        tes.extend(i32::to_le_bytes(n));
    }
    let sounds = Sounds::parse(&tes).unwrap();
    assert_eq!(
        [
            sounds.get(1, 0),
            sounds.get(0, 1),
            sounds.get(0, 2),
            sounds.get(2, 0)
        ],
        [7, 6, -1, -1]
    );
}

/// A sprite of 40 by 30 with the row of cells on it.
fn bench(library: &str) -> Bench {
    let mut bench = Bench::new();
    let sprites = bench
        .bridge
        .sact
        .as_mut()
        .unwrap()
        .sprites
        .as_mut()
        .unwrap();
    for number in [20, 21, 30] {
        let size = if number == 20 { [40, 30] } else { [36, 36] };
        sprites
            .create(
                crysirror_core::state::ClientId(1),
                number,
                size,
                [0, 0, 0, 255],
                &mut bench.host,
            )
            .unwrap();
    }
    bench.file("Data/a.dgn", &file(&row(), library == "DrawField"));
    bench.file("Data/a.dtx", &pictures());
    assert_eq!(
        go(&mut bench, library, "Init", vec![Int(20)]).value,
        Some(1)
    );
    assert_eq!(
        go(
            &mut bench,
            library,
            "LoadFromFile",
            vec![Int(20), Text("Data\\a.dgn"), Int(0)]
        )
        .value,
        Some(1)
    );
    assert_eq!(
        go(
            &mut bench,
            library,
            "LoadTexture",
            vec![Int(20), Text("Data\\a.dtx")]
        )
        .value,
        Some(1)
    );
    go(&mut bench, library, "SetDrawFlag", vec![Int(20), Int(1)]);
    bench
}
fn go(bench: &mut Bench, library: &str, name: &str, arguments: Vec<Arg<'_>>) -> Done {
    bench.call(library, name, 10, &arguments).unwrap()
}
fn look(bench: &mut Bench) -> Canvas {
    let _ = bench.call("SACT2", "Update", 0, &[]);
    let (_, image) = bench.host.images.last().unwrap();
    Canvas::from_resource(image.as_ref()).unwrap()
}
#[test]
fn the_picture_follows_the_player() {
    let mut bench = bench("DrawDungeon");
    // In the first cell, looking north down the row.
    let camera = |z: f32, turn: f32| {
        vec![
            Int(20),
            Float(0.),
            Float(0.),
            Float(z),
            Float(turn),
            Float(0.),
        ]
    };
    go(&mut bench, "DrawDungeon", "SetCamera", camera(0., 0.));
    let seen = look(&mut bench);
    assert_eq!(seen.size, [40, 30]);
    let colors =
        [[20, 15], [20, 28], [20, 1], [1, 15], [38, 15]].map(|[x, y]| seen.pixel(x, y).unwrap());
    // The white wall at the end, floor, ceiling, and the walls beside; all
    // darker with the distance.
    let main = |c: [u8; 4]| [c[0] > 40, c[1] > 40, c[2] > 40];
    assert_eq!(
        colors.map(main),
        [
            [true; 3],
            [false, true, false],
            [false, false, true],
            [true, false, false],
            [true, false, false]
        ]
    );
    let far = colors[0][0];
    go(&mut bench, "DrawDungeon", "SetCamera", camera(2., 0.));
    assert!(look(&mut bench).pixel(20, 15).unwrap()[0] > far);
    // Nothing changed: no new picture.
    let count = bench.host.images.len();
    let _ = bench.call("SACT2", "Update", 0, &[]);
    assert_eq!(bench.host.images.len(), count);
    // To the west there is a red wall.
    go(&mut bench, "DrawDungeon", "SetCamera", camera(2., 90.));
    let [r, g, b, _] = look(&mut bench).pixel(20, 15).unwrap();
    assert!(r > 100 && g == 0 && b == 0);
    // Without that wall one looks at the sky.
    go(
        &mut bench,
        "DrawDungeon",
        "SetTexWallW",
        vec![Int(20), Int(0), Int(0), Int(1), Int(-1)],
    );
    assert_eq!(look(&mut bench).pixel(20, 15), Some([50, 60, 70, 255]));
}
#[test]
fn questions_about_cells() {
    let mut bench = bench("DrawDungeon2");
    let mut ask = |name: &str, more: Vec<i32>| {
        let args = std::iter::once(20).chain(more).map(Int).collect();
        go(&mut bench, "DrawDungeon2", name, args).value
    };
    assert_eq!(ask("GetMapZ", vec![]), Some(3));
    assert_eq!(ask("IsInMap", vec![0, 0, 3]), Some(0));
    assert_eq!(ask("IsWallN", vec![0, 0, 2]), Some(1));
    assert_eq!(ask("IsWallN", vec![0, 0, 1]), Some(0));
    assert_eq!(ask("GetTexWallN", vec![0, 0, 9]), Some(-1));
    assert_eq!(ask("IsFloorFillTexture", vec![0, 0, 0]), Some(1));
    ask("SetEvWallS2", vec![0, 0, 1, 33]);
    assert_eq!(
        [
            ask("GetEvWallS2", vec![0, 0, 1]),
            ask("GetEvWallS", vec![0, 0, 1])
        ],
        [Some(33), Some(0)]
    );
    ask("SetWalked", vec![0, 0, 1, 1]);
    assert_eq!(ask("CalcConquer", vec![]), Some(100));
    let saved = go(
        &mut bench,
        "DrawDungeon2",
        "SaveWalkData",
        vec![Int(20), Int(0), Row(vec![0; 8])],
    );
    assert_eq!(
        (saved.value, saved.rows),
        (Some(1), vec![vec![1977, 0, 1, 1, 3, 2, 3, 2]])
    );
    let place = go(
        &mut bench,
        "DrawDungeon2",
        "GetExitPos",
        vec![Int(20), Ref(5), Ref(5)],
    );
    assert_eq!(place.numbers, [0, 0]);
}
#[test]
fn the_map_fills_up() {
    let mut bench = bench("DrawField");
    // Everything is hidden at first; the player stands in the middle.
    go(
        &mut bench,
        "DrawField",
        "SetPlayerPos",
        vec![Int(20), Int(0), Int(0), Int(1)],
    );
    let map = |bench: &mut Bench| {
        go(bench, "DrawField", "DrawLMap", vec![Int(20), Int(30)]);
        let (_, image) = bench.host.images.last().unwrap();
        Canvas::from_resource(image.as_ref()).unwrap()
    };
    let before = map(&mut bench);
    assert_eq!(before.pixel(3, 13), Some([128, 64, 32, 0]));
    assert_eq!(before.pixel(6, 18), Some([255, 192, 255, 0]));
    go(
        &mut bench,
        "DrawField",
        "SetWalked",
        vec![Int(20), Int(0), Int(0), Int(1), Int(1)],
    );
    let after = map(&mut bench);
    assert_eq!(
        [after.pixel(3, 13), after.pixel(0, 14)],
        [Some([128, 64, 32, 255]), Some([255; 4])]
    );
    assert_eq!(after.pixel(3, 3), Some([128, 64, 32, 0]));
}
#[test]
fn places_on_the_screen_and_back() {
    let mut bench = bench("DrawField");
    // From above the first cell, down at the row.
    go(
        &mut bench,
        "DrawField",
        "SetCamera",
        vec![
            Int(20),
            Float(0.),
            Float(3.),
            Float(-2.),
            Float(0.),
            Float(-45.),
        ],
    );
    let place = vec![Int(20), Float(0.5), Float(0.), Float(1.), Ref(0), Ref(0)];
    let seen = go(&mut bench, "DrawField", "TransPos3DToPos2D", place);
    assert_eq!((seen.value, &seen.numbers[..]), (Some(1), &[23, 15][..]));
    let back = vec![Int(20), Int(23), Int(15), Float(0.), Ref(0), Ref(0), Ref(0)];
    let back = go(&mut bench, "DrawField", "TransPos2DToPos3DOnPlane", back);
    let [x, y, z] = [0, 1, 2].map(|i| f32::from_bits(back.numbers[i] as u32));
    assert!(
        (x - 0.5).abs() < 0.1 && y == 0. && (z - 1.).abs() < 0.1,
        "{x} {y} {z}"
    );
}

/// Structures from lines of `name: member kind, ...`, where a kind above 100 is
/// a structure of that number and one above 200 an array of it.
fn structures(lines: &[&str]) -> Vec<Structure> {
    let member = |member: &str| {
        let (name, kind) = member.trim().split_once(' ').unwrap();
        let (kind, structure) = match kind.parse::<i32>().unwrap() {
            n if n >= 200 => (17, n - 200),
            n if n >= 100 => (13, n - 100),
            n => (n, -1),
        };
        Variable {
            name: name.into(),
            kind,
            structure,
            rank: i32::from(kind == 17),
            group: None,
        }
    };
    let one = |line: &&str| {
        let (name, members) = line.split_once(':').unwrap();
        Structure {
            name: name.into(),
            constructor: -1,
            destructor: -1,
            members: members.split(',').map(member).collect(),
        }
    };
    lines.iter().map(one).collect()
}
const POINT: usize = 0;
const PLACE: usize = 1;
const THING: usize = 2;
fn pastel() -> (Bench, Plain) {
    let mut bench = bench("DrawField");
    bench.structures = structures(&[
        "fpos_t: x 11, y 11",
        "fxyz_t: x 11, y 11, z 11",
        "object_t: nType 10, nChara 10, nSpPlateNormal 10, nSpPlateSelect 10, bValidNamePlate 47, bFound 47, \
         fpos 100, fposBase 100, fHitRange 11, bHit 47, nAnimeFrameNum 10, nAppearanceCount 10, nStopCount 10, \
         fWalkStep 11, fSenseRange 11, nEventType 10, sName 12",
        "size_t: x 10, y 10, z 10",
        "dsd_t: xyzMapSize 103, fxyz 101, nFloor 10, aObject 202",
        "pos_t: x 10, y 10",
        "drd_t: fBlockSize 11, bWalking 47, bRun 47, posMouse 105, aDoorTable 207",
        "door_t: nX 10, nY 10, nDir 10, nLock 10, fX1 11, fY1 11, fX2 11, fY2 11, fXc 11, fYc 11, \
         nSpPlateNormal 10, nSpPlateSelect 10",
        "dungeon_t: m_dsd 104, m_drd 106",
        "dci_t: aposItem 205, aposEnemy 205, aposTrap 205, aposNoTreasure 205, aposNoMonster 205, aposNoTrap 205",
    ]);
    let n = Plain::Number;
    let f = Plain::float;
    let point = |x: f32, y: f32| Plain::Structure(POINT, vec![f(x), f(y)]);
    // A monster two cells north of the player.
    let thing = Plain::Structure(
        THING,
        vec![
            n(1),
            n(5),
            n(21),
            n(30),
            n(1),
            n(1),
            point(0., 2.),
            point(0., 2.),
            f(0.1),
            n(0),
            n(4),
            n(0),
            n(0),
            f(1000.),
            f(5.),
            n(3),
            Plain::Text(b"slime".to_vec()),
        ],
    );
    let things = Plain::Array {
        kind: 17,
        structure: THING as i32,
        items: Some(vec![thing]),
    };
    let size = Plain::Structure(3, vec![n(1), n(1), n(3)]);
    let state = Plain::Structure(
        4,
        vec![
            size,
            Plain::Structure(PLACE, vec![f(0.), f(0.), f(0.)]),
            n(0),
            things,
        ],
    );
    let none = Plain::Array {
        kind: 17,
        structure: 7,
        items: None,
    };
    let moment = Plain::Structure(
        6,
        vec![
            f(2.),
            n(0),
            n(0),
            Plain::Structure(5, vec![n(0), n(0)]),
            none,
        ],
    );
    go(&mut bench, "PastelChime2", "Field_SetSprite", vec![Int(20)]);
    (bench, Plain::Structure(8, vec![state, moment]))
}
fn ask(bench: &mut Bench, name: &str, arguments: Vec<Arg<'_>>) -> Done {
    go(bench, "PastelChime2", name, arguments)
}
fn part(value: &Plain, path: &[usize]) -> Plain {
    path.iter().fold(value.clone(), |value, i| match value {
        Plain::Structure(_, members) => members[*i].clone(),
        Plain::Array {
            items: Some(items), ..
        } => items[*i].clone(),
        other => panic!("{other:?} has no parts"),
    })
}
fn floats(numbers: &[i32]) -> Vec<f32> {
    numbers
        .iter()
        .map(|n| (f32::from_bits(*n as u32) * 100.).round() / 100.)
        .collect()
}
#[test]
fn a_dungeon_is_saved_with_the_state_of_the_script() {
    let (mut bench, dungeon) = pastel();
    go(
        &mut bench,
        "DrawField",
        "SetWalked",
        vec![Int(20), Int(0), Int(0), Int(1), Int(1)],
    );
    assert_eq!(
        ask(&mut bench, "DungeonDataExist", vec![Int(7)]).value,
        Some(0)
    );
    assert_eq!(
        ask(
            &mut bench,
            "DungeonDataSave",
            vec![Int(7), Arg::Value(dungeon.clone())]
        )
        .value,
        Some(1)
    );
    assert_eq!(
        ask(&mut bench, "DungeonDataToSaveData", vec![Int(12)]).value,
        Some(1)
    );
    assert_eq!(
        ask(&mut bench, "File_Delete", vec![Text("P2DGN007.DSD")]).value,
        Some(1)
    );
    assert_eq!(
        ask(
            &mut bench,
            "DungeonDataLoad",
            vec![Int(7), Arg::Value(dungeon.clone())]
        )
        .value,
        Some(0)
    );
    assert_eq!(
        ask(&mut bench, "DungeonDataFromSaveData", vec![Int(12)]).value,
        Some(1)
    );
    // Something else is on the map and in the script before it is read again.
    go(
        &mut bench,
        "DrawField",
        "SetWalked",
        vec![Int(20), Int(0), Int(0), Int(1), Int(0)],
    );
    go(
        &mut bench,
        "DrawField",
        "SetTexWallN",
        vec![Int(20), Int(0), Int(0), Int(2), Int(-1)],
    );
    let mut other = dungeon.clone();
    if let Plain::Structure(_, parts) = &mut other {
        parts[0] = Plain::Structure(
            4,
            vec![
                part(&dungeon, &[0, 0]),
                part(&dungeon, &[0, 1]),
                Plain::Number(9),
                Plain::Array {
                    kind: 17,
                    structure: 2,
                    items: None,
                },
            ],
        );
    }
    let done = ask(
        &mut bench,
        "DungeonDataLoad",
        vec![Int(7), Arg::Value(other)],
    );
    assert_eq!((done.value, &done.values[0]), (Some(1), &dungeon));
    let mut cell = |name: &str, z: i32| {
        go(
            &mut bench,
            "DrawField",
            name,
            vec![Int(20), Int(0), Int(0), Int(z)],
        )
        .value
    };
    assert_eq!(
        [
            cell("GetWalked", 0),
            cell("GetWalked", 1),
            cell("GetTexWallN", 2)
        ],
        [Some(0), Some(1), Some(1)]
    );
}
#[test]
fn arrays_are_kept_in_files() {
    let (mut bench, _) = pastel();
    let array = |kind: i32, items: Vec<Plain>| Plain::Array {
        kind,
        structure: -1,
        items: Some(items),
    };
    let numbers = array(
        14,
        (0..600)
            .map(|n| Plain::Number(if n == 300 { 77 } else { 0 }))
            .collect(),
    );
    assert_eq!(
        ask(
            &mut bench,
            "SaveArray",
            vec![Text("a.dat"), Arg::Value(numbers.clone())]
        )
        .value,
        Some(1)
    );
    let read = ask(
        &mut bench,
        "LoadArray",
        vec![Text("a.dat"), Arg::Value(array(14, vec![]))],
    );
    assert_eq!((read.value, &read.values[0]), (Some(1), &numbers));
    let texts = array(16, ["", "one"].map(|t| Plain::Text(t.into())).to_vec());
    ask(
        &mut bench,
        "SaveStringArray",
        vec![Text("b.dat"), Arg::Value(texts.clone())],
    );
    let read = ask(
        &mut bench,
        "LoadStringArray",
        vec![Text("b.dat"), Arg::Value(array(16, vec![]))],
    );
    assert_eq!(read.values[0], texts);
    let text = ask(
        &mut bench,
        "str_erase_found",
        vec![Arg::TextRef("a--b--"), Arg::TextRef("--")],
    );
    assert_eq!(text.texts[0], b"ab");
}
#[test]
fn steps_stop_at_walls_and_slide_along_them() {
    let (mut bench, _) = pastel();
    // The cells are pillars unless they have no ceiling.
    for z in 0..3 {
        go(
            &mut bench,
            "DrawField",
            "SetTexCeiling",
            vec![Int(20), Int(0), Int(0), Int(z), Int(-1)],
        );
    }
    let mut walk = |from: [f32; 2], by: [f32; 2]| {
        let mut all = vec![Ref(0), Ref(0)];
        all.extend([from[0], from[1], by[0], by[1], 0.1, 100., 100.].map(Float));
        all.extend([Int(0), Float(2.), Int(1)]);
        floats(&ask(&mut bench, "Field_CalcMove", all).numbers)
    };
    assert_eq!(walk([0., 0.], [0., 0.5]), [0., 0.5]);
    // Into the wall in the west: only the way north is left.
    assert_eq!(walk([-0.3, 0.], [-0.3, 0.3]), [-0.3, 0.3]);
    // Into the corner in the south west.
    assert_eq!(walk([-0.3, -0.3], [-0.3, -0.3]), [-0.3, -0.3]);
    let mut look = |to: [f32; 2]| {
        let all = [0., 0., to[0], to[1]]
            .map(Float)
            .into_iter()
            .chain([Int(0), Float(2.)])
            .collect();
        ask(&mut bench, "Field_CheckLook", all).value
    };
    assert_eq!(
        [look([0., 2.]), look([0.8, 0.]), look([0., 3.])],
        [Some(1), Some(0), Some(0)]
    );
}
#[test]
fn doors_open_for_those_who_come() {
    let (mut bench, _) = pastel();
    go(
        &mut bench,
        "DrawField",
        "SetTexDoorN",
        vec![Int(20), Int(0), Int(0), Int(0), Int(1)],
    );
    go(
        &mut bench,
        "DrawField",
        "SetTexDoorS",
        vec![Int(20), Int(0), Int(0), Int(1), Int(1)],
    );
    let none = Plain::Array {
        kind: 17,
        structure: 7,
        items: None,
    };
    let doors = ask(&mut bench, "Field_GetDoors", vec![Arg::Value(none), Int(0)])
        .values
        .remove(0);
    let Plain::Array {
        items: Some(items), ..
    } = &doors
    else {
        panic!("no doors")
    };
    assert_eq!(
        (items.len(), part(&doors, &[1, 2]), part(&doors, &[1, 9])),
        (2, Plain::Number(2), Plain::float(0.5))
    );
    let mut stand = |z: f32| {
        let mut all = (0..4).map(|_| Ref(9)).collect::<Vec<_>>();
        all.extend([0., 0., z, 0., 0., 0., 0., 0., 0., 2.].map(Float));
        all.extend([Int(0), Int(0)]);
        ask(&mut bench, "Field_UpdateDoors", all).numbers
    };
    assert_eq!(stand(0.), [0, 0, 0, 0]);
    assert_eq!(stand(0.7), [1, 0, 1, 0]);
    assert_eq!(stand(0.7), [0, 0, 0, 0]);
    // Through the door the other side keeps it open.
    assert_eq!(stand(1.2), [0, 0, 0, 0]);
    assert_eq!(stand(2.), [0, 1, 0, 1]);
}
#[test]
fn companions_follow_and_monsters_come() {
    let (mut bench, dungeon) = pastel();
    for z in 0..3 {
        go(
            &mut bench,
            "DrawField",
            "SetTexCeiling",
            vec![Int(20), Int(0), Int(0), Int(z), Int(-1)],
        );
    }
    let mut walk = |z: f32, walking: i32| {
        let mut all = Vec::from([0., 0., z].map(Float));
        for chara in [2, 3] {
            all.push(Int(chara - 1));
            all.extend([Ref(0), Ref(0), Ref(0)]);
        }
        all.extend([Int(3), Int(6), Int(walking)]);
        floats(&ask(&mut bench, "Field_UpdatePlayersUnit", all).numbers)
    };
    assert_eq!(walk(0., 1), [0.; 6]);
    assert_eq!(walk(1.5, 1), [0., 0., 0.5, 0., 0., 0.]);
    assert_eq!(walk(2.5, 1), [0., 0., 1.5, 0., 0., 0.5]);
    assert_eq!(walk(3., 0), [0., 0., 2., 0., 0., 1.]);
    ask(&mut bench, "Field_ClearPlayerMoveQueue", vec![]);
    let come = ask(
        &mut bench,
        "Field_UpdateEnemyPos",
        vec![Int(100), Arg::Value(dungeon.clone())],
    );
    let place = part(&come.values[0], &[0, 3, 0, 6]);
    assert_eq!(
        place,
        Plain::Structure(POINT, vec![Plain::float(0.), Plain::float(1.9)])
    );
    let empty = || {
        Arg::Value(Plain::Array {
            kind: 17,
            structure: 2,
            items: None,
        })
    };
    let hit = ask(
        &mut bench,
        "Field_CheckObjectHit",
        vec![empty(), Arg::Value(dungeon.clone())],
    );
    assert!(matches!(hit.values[0], Plain::Array { items: None, .. }));
    ask(
        &mut bench,
        "Field_UpdateObjectAnime",
        vec![Int(300), Arg::Value(dungeon)],
    );
    let up = |bench: &mut Bench, z: f32| {
        floats(&[ask(
            bench,
            "Field_CalcY",
            vec![Float(0.), Float(z), Int(0), Float(2.)],
        )
        .value
        .unwrap()])
    };
    assert_eq!(up(&mut bench, 2.), [0.]);
}
#[test]
fn a_plate_shows_over_a_thing_that_is_seen() {
    let (mut bench, dungeon) = pastel();
    for z in 0..3 {
        go(
            &mut bench,
            "DrawField",
            "SetTexCeiling",
            vec![Int(20), Int(0), Int(0), Int(z), Int(-1)],
        );
    }
    go(
        &mut bench,
        "DrawField",
        "SetCamera",
        vec![
            Int(20),
            Float(0.),
            Float(3.),
            Float(-2.),
            Float(0.),
            Float(-45.),
        ],
    );
    let plates = |bench: &Bench| {
        let sprites = bench
            .bridge
            .sact
            .as_ref()
            .unwrap()
            .sprites
            .as_ref()
            .unwrap();
        [21, 30].map(|n| sprites.get(n).map(|s| (s.visible, s.position)).unwrap())
    };
    let show = |range: f32, dungeon: &Plain| {
        [
            Arg::Value(dungeon.clone()),
            Float(range),
            Float(0.),
            Float(0.),
            Float(0.),
        ]
        .into_iter()
        .collect()
    };
    ask(
        &mut bench,
        "Field_UpdateObjectNamePlate",
        show(3., &dungeon),
    );
    assert_eq!(plates(&bench).map(|p| p.0), [false, false]);
    ask(
        &mut bench,
        "Field_UpdateObjectNamePlate",
        show(5., &dungeon),
    );
    let [usual, chosen] = plates(&bench);
    assert_eq!((usual.0, chosen.0), (true, false));
    let pointer = |[x, y]: [i32; 2]| Plain::Structure(5, vec![Plain::Number(x), Plain::Number(y)]);
    let mut near = dungeon.clone();
    if let Plain::Structure(_, parts) = &mut near {
        if let Plain::Structure(_, parts) = &mut parts[1] {
            parts[3] = pointer(usual.1);
        }
    }
    ask(&mut bench, "Field_UpdateObjectNamePlate", show(5., &near));
    assert_eq!(plates(&bench).map(|p| p.0), [false, true]);
    let thing = part(&dungeon, &[0, 3, 0]);
    let mut blank = thing.clone();
    if let Plain::Structure(_, parts) = &mut blank {
        parts[16] = Plain::Text(vec![]);
    }
    let found = ask(
        &mut bench,
        "Field_QuerySelectedObjectPlate",
        vec![
            Arg::Value(blank),
            Arg::Value(pointer(usual.1)),
            Arg::Value(near),
        ],
    );
    assert_eq!((found.value, &found.values[0]), (Some(1), &thing));
}
#[test]
fn a_random_dungeon_tells_where_things_may_be() {
    let (mut bench, _) = pastel();
    let none = || Plain::Array {
        kind: 17,
        structure: 5,
        items: None,
    };
    let lists = Plain::Structure(9, (0..6).map(|_| none()).collect());
    let mut all = vec![Int(1), Ref(-1), Ref(-1)];
    all.extend([20, 1, 1, 30, 24, 30].map(Int));
    all.push(Arg::Value(lists));
    let made = ask(&mut bench, "AutoDungeonE_Create", all);
    let start = made.numbers.clone();
    let Plain::Array {
        items: Some(items), ..
    } = part(&made.values[0], &[0])
    else {
        panic!("no places")
    };
    assert!(!items.is_empty() && items.iter().all(|i| matches!(i, Plain::Structure(5, _))));
    assert_eq!(
        go(&mut bench, "DrawField", "GetMapX", vec![Int(20)]).value,
        Some(30)
    );
    let floor = go(
        &mut bench,
        "DrawField",
        "GetTexFloor",
        vec![Int(20), Int(start[0]), Int(1), Int(start[1])],
    );
    assert_ne!(floor.value, Some(-1));
}
