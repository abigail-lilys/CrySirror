// SPDX-License-Identifier: MPL-2.0
//! Bytecode, engine functions and the player on constructed scripts.
mod common;

use common::{
    BASE, FUNCTIONS, Folder, W, W::N, W::To, animation, call, control, end, float, global, goto,
    int, kcap, lac, local, mark, op, program, ramp, script, scripts, set, text, texts, tga, value,
};
use crysirror_leaf::{
    engine::{Engine, Library, Progress, Request, Skip, Speech, Voice, Wait},
    files,
    host::Story,
    player::{Input, Order, Player, Screen, Store},
    program::Program,
    resources::{Edition, Game},
    scene::{self, Asset, Blend, Layer, Paint},
    stage::{Shake, Stage, WHOLE, Way},
    survey,
    vm::{Machine, Scripts, Step, Value},
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

struct Programs(BTreeMap<&'static str, Arc<Program>>);

impl Scripts for Programs {
    fn program(&self, name: &str) -> anyhow::Result<Option<Arc<Program>>> {
        Ok(self.0.get(name).cloned())
    }
}

fn programs(files: &[(&'static str, Vec<u8>)]) -> Programs {
    let parse = |(name, data): &(&'static str, Vec<u8>)| {
        (*name, Arc::new(Program::parse(name, data).unwrap()))
    };
    Programs(files.iter().map(parse).collect())
}

/// Runs a script and returns what it prints; `rand` waits as long as a save takes.
fn printed(files: &[(&'static str, Vec<u8>)]) -> anyhow::Result<Vec<Value>> {
    let scripts = programs(files);
    let mut machine = Machine::new(scripts.0["a"].clone(), vec![Value::Int(5)]);
    let count = |id: u16| {
        let table = if id < 128 { BASE } else { FUNCTIONS };
        Some(table[usize::from(id % 128)].1.len())
    };
    let mut out = Vec::new();
    let mut budget = 10_000;
    loop {
        match machine.run(&scripts, &count, &mut budget)? {
            Step::Ended => return Ok(out),
            Step::Busy => anyhow::bail!("does not end"),
            Step::Call { id, arguments } => match (BASE[usize::from(id)].0, &arguments[..]) {
                ("print", [value]) => {
                    out.push(*value);
                    machine.give(Value::ZERO);
                }
                ("rand", [value]) => {
                    let saved = serde_json::to_vec(&machine.state)?;
                    machine = Machine::restore(serde_json::from_slice(&saved)?, &scripts)?;
                    machine.give(*value);
                }
                ("SCall", _) => machine.enter(scripts.0["b"].clone())?,
                ("SLoad", _) => machine.goto(scripts.0["b"].clone()),
                ("call", [label, ..]) => machine.block(label.int())?,
                ("ret", _) => {
                    if !machine.leave(&scripts)? {
                        return Ok(out);
                    }
                }
                other => panic!("{other:?}"),
            },
        }
    }
}

fn print(value: Vec<W>) -> Vec<W> {
    call("print", &[value])
}

fn ints(values: &[i32]) -> Vec<Value> {
    values.iter().map(|value| Value::Int(*value)).collect()
}

/// `if (condition) { then }`, with an else if there is one.
fn when(
    condition: Vec<W>,
    then: Vec<W>,
    other: Option<Vec<W>>,
    names: [&'static str; 2],
) -> Vec<W> {
    let head = control(&[
        N(2),
        To(if other.is_some() { names[0] } else { "" }),
        To(names[1]),
    ]);
    let mut out = [head, condition, control(&[N(13)]), then].concat();
    if let Some(other) = other {
        out.extend(mark(names[0]));
        out.extend(control(&[N(4)]));
        out.extend(other);
    }
    out.extend(mark(names[1]));
    out
}

#[test]
fn expressions() {
    let two = |a: Vec<W>, b: Vec<W>, operator: i32| print([a, b, op(operator)].concat());
    let code = [
        two(int(7), int(2), 16),
        two(int(7), int(2), 17),
        two(int(7), int(2), 18),
        two(int(7), int(2), 19),
        two(int(7), int(0), 19),
        two(int(7), int(4), 20),
        two(int(6), int(3), 21),
        two(int(6), int(3), 22),
        two(int(1), int(1), 8),
        two(int(1), int(2), 15),
        two(int(1), float(1.5), 9),
        two(int(1), int(0), 13),
        two(int(1), int(0), 14),
        print([int(4), op(23)].concat()),
        print([int(4), op(24)].concat()),
        two(int(1), float(0.5), 16),
    ];
    let mut expected = ints(&[9, 5, 14, 3, 0, 3, 2, 7, 1, 1, 1, 0, 1, -4, 0]);
    expected.push(Value::Float(1.5));
    assert_eq!(printed(&[("a", script(&code))]).unwrap(), expected);
}

#[test]
fn variables_and_saving_inside_a_statement() {
    let code = [
        print(global(0)),
        // The variable below the arguments is not one of them.
        set(global(1), value("rand", &[int(40)])),
        [global(1), int(2), op(1), end()].concat(),
        print(global(1)),
        set(local(3, 2), int(8)),
        print([local(3, 2), op(25)].concat()),
        print(local(3, 2)),
        print(local(3, 0)),
        // 1 + rand(20) * 2, with a save in the middle.
        print([int(1), value("rand", &[int(20)]), int(2), op(18), op(16)].concat()),
    ];
    let expected = ints(&[5, 42, 8, 9, 0, 41]);
    assert_eq!(printed(&[("a", script(&code))]).unwrap(), expected);
}

#[test]
fn branches() {
    for (value, expected) in [(1, 10), (2, 20), (3, 30)] {
        let is = |number: i32| [global(5), int(number), op(8)].concat();
        let code = [
            set(global(5), int(value)),
            // if .. else if .. else
            control(&[N(2), To("second"), To("done")]),
            is(1),
            control(&[N(13)]),
            print(int(10)),
            mark("second"),
            control(&[N(3), To("third")]),
            is(2),
            control(&[N(13)]),
            print(int(20)),
            mark("third"),
            control(&[N(4)]),
            print(int(30)),
            mark("done"),
            when(is(3), print(int(3)), None, ["", "end"]),
            print(int(0)),
        ];
        let mut all = vec![expected];
        all.extend((value == 3).then_some(3));
        all.push(0);
        assert_eq!(printed(&[("a", script(&code))]).unwrap(), ints(&all));
    }
}

#[test]
fn an_else_if_without_a_rest_goes_on_behind_it() {
    let code = [
        control(&[N(2), To("second"), To("done")]),
        int(0),
        control(&[N(13)]),
        print(int(1)),
        mark("second"),
        control(&[N(3), To("")]),
        int(0),
        control(&[N(13)]),
        print(int(2)),
        mark("done"),
        print(int(3)),
    ];
    assert_eq!(printed(&[("a", script(&code))]).unwrap(), ints(&[3]));
}

#[test]
fn loops_and_switches() {
    let i = || local(0, 0);
    let code = [
        control(&[N(5), To("end"), To("test"), To("step"), To("body")]),
        set(i(), int(0)),
        mark("test"),
        [i(), int(4), op(9), control(&[N(14)])].concat(),
        mark("step"),
        [i(), op(25), end()].concat(),
        goto("test"),
        mark("body"),
        // switch (i) { case 1: ..; case 3: .. }
        control(&[N(7), N(2), To("one"), N(1), To("three"), N(3), To("out")]),
        [i(), control(&[N(16)])].concat(),
        mark("one"),
        control(&[N(8)]),
        print(int(100)),
        control(&[N(10)]),
        mark("three"),
        control(&[N(8)]),
        print(int(300)),
        control(&[N(10)]),
        mark("out"),
        print(i()),
        goto("step"),
        mark("end"),
        print(int(-1)),
    ];
    let expected = ints(&[0, 100, 1, 2, 300, 3, -1]);
    assert_eq!(printed(&[("a", script(&code))]).unwrap(), expected);
}

#[test]
fn scripts_and_blocks_come_back() {
    let a = program(
        &[(0, "start"), (77, "block")],
        &[
            mark("start"),
            call("call", &[int(77)]),
            call("SCall", &[text(0)]),
            print(int(3)),
            call("SLoad", &[text(0)]),
            print(int(-1)),
            control(&[N(1)]),
            mark("block"),
            print(int(1)),
            control(&[N(1)]),
        ],
    );
    let b = script(&[print(int(2)), call("ret", &[]), print(int(-2))]);
    assert_eq!(printed(&[("a", a), ("b", b)]).unwrap(), ints(&[1, 2, 3, 2]));
}

#[test]
fn what_is_not_understood_is_an_error_with_its_place() {
    let cases: [(Vec<W>, &str); 7] = [
        (vec![N(9), N(1)], "unknown word 9"),
        (op(28), "unknown operator 28"),
        (control(&[N(11)]), "unknown control word 11"),
        ([op(16), end()].concat(), "without its operand"),
        ([int(1), int(2), op(0), end()].concat(), "assigned to"),
        (control(&[N(10)]), "break outside"),
        (call("call", &[int(5)]), "no block 5"),
    ];
    for (code, message) in cases {
        let data = script(&[code]);
        let error = match std::panic::catch_unwind(|| printed(&[("a", data.clone())])) {
            Ok(result) => format!("{:#}", result.unwrap_err()),
            // `printed` cannot even load it.
            Err(_) => format!("{:#}", Program::parse("a", &data).unwrap_err()),
        };
        assert!(error.contains(message), "{error}");
        assert!(message.contains("block") || error.contains("0x"), "{error}");
    }
    // Jumps out of the code, and a table that is cut off.
    let mut data = script(&[]);
    data[16] = 0xf0;
    assert!(Program::parse("a", &data).is_err());
    assert!(Program::parse("a", &data[..18]).is_err());
    let endless = script(&[mark("x"), goto("x")]);
    assert!(printed(&[("a", endless)]).is_err());
}

// The engine.

const TEXTS: &[&str] = &[
    "最初の行",
    "人の名",
    "次の行\\kその先",
    "1002",
    "sepia.AMP",
    "はい",
    "いいえ",
    "mv01",
    "pict.tga",
    "",
    "長い行",
    "move.ani",
];

fn game_with(code: &[Vec<W>], more: impl FnOnce(Folder) -> Folder) -> Arc<Game> {
    let second = script(&[
        call("SetMessageE", &[text(0), int(0), int(1)]),
        call("EndMessage", &[]),
    ]);
    let files = [
        ("1001.bnr", script(code)),
        ("1001.txt", texts(TEXTS)),
        ("1002.bnr", second),
        ("1002.txt", texts(&["第二の行"])),
    ];
    let same: Vec<u8> = (0..=255).collect();
    let picture = |color: [u8; 4]| tga([8, 4], 32, color);
    let (red, green, body) = (
        picture([255, 0, 0, 255]),
        picture([0, 255, 0, 255]),
        tga([2, 4], 0, [0, 0, 255, 255]),
    );
    let pattern = ramp(8, 4);
    let moving = animation("pict.tga");
    let folder = Folder::default()
        .with("script.pak", scripts(&files))
        .with(
            "bak.pak",
            kcap(&[("B000100.tga", &red, true), ("B000102.tga", &green, true)]),
        )
        .with(
            "char.pak",
            kcap(&[
                ("kaz000001.tga", &body, true),
                ("set000002.tga", &body, true),
            ]),
        )
        .with(
            "grp.pak",
            kcap(&[
                ("v000120.tga", &green, true),
                ("pict.tga", &red, true),
                ("move.ani", &moving, false),
                ("f0005.bmp", &pattern, true),
                ("sepia.AMP", &same, false),
                ("night.AMP", &same, false),
            ]),
        )
        .with(
            "BGM.PAK",
            lac(&[
                ("BGM_004_A.OGG", b"a"),
                ("BGM_004_B.OGG", b"b"),
                ("BGM_005.OGG", b"5"),
            ]),
        )
        .with("SE.PAK", lac(&[("SE_0007.WAV", b"RIFF")]))
        .with("VOICE.PAK", lac(&[("1001_0003_01.OGG", b"voice")]));
    Arc::new(Game::open(Box::new(more(folder)), Edition::Auto).unwrap())
}

fn game(code: &[Vec<W>]) -> Arc<Game> {
    game_with(code, |folder| folder)
}

fn engine(game: &Game) -> Engine {
    Engine::new(game, "1001", 0, Progress::default(), 1).unwrap()
}

fn say(index: i32) -> Vec<W> {
    [
        call("SetMessageE", &[text(index), int(index), int(1)]),
        call("EndMessage", &[]),
    ]
    .concat()
}

/// Ticks until the engine waits for something else than time.
fn settle(engine: &mut Engine, game: &Game) -> u32 {
    for count in 0..1000 {
        engine.tick(game).unwrap();
        if engine.ended() || !matches!(engine.wait(), Some(Wait::Until(_) | Wait::Frame(_))) {
            return count;
        }
    }
    panic!("still waiting for {:?}", engine.wait());
}

#[test]
fn lines_have_speakers_and_voices() {
    let game = game(&[
        call("VI", &[int(0), int(1001)]),
        call("WN", &[text(1)]),
        call("VV", &[int(1), int(256), int(0), int(0), int(3)]),
        say(0),
        call("WN", &[[int(1), op(23)].concat()]),
        say(2),
        call("WR", &[]),
        call("SLoad", &[text(3)]),
    ]);
    let mut engine = engine(&game);
    settle(&mut engine, &game);
    let voice = Voice {
        scene: 1001,
        line: 3,
        who: 1,
    };
    let line = engine.line().unwrap().clone();
    assert_eq!(
        (line.text, line.speaker, line.voice),
        (0, Some(1), Some(voice))
    );
    let speech = Speech {
        voice,
        channel: 0,
        volume: 256,
        looping: false,
    };
    assert_eq!(engine.take_requests(), [Request::Voice(speech)]);
    assert!(game.voice(voice).unwrap().is_some());
    engine.go_on();
    settle(&mut engine, &game);
    let line = engine.line().unwrap();
    assert_eq!((line.text, line.speaker, line.voice), (2, None, None));
    engine.go_on();
    settle(&mut engine, &game);
    assert_eq!(engine.script(), "1002");
    engine.go_on();
    settle(&mut engine, &game);
    assert!(engine.ended());
    assert_eq!(engine.log.len(), 3);
    assert_eq!(engine.progress.read["1001"].len(), 2);
}

#[test]
fn pictures_change_over_time() {
    let game = game(&[
        call("SetTimeMode", &[int(2)]),
        call("CW", &[int(1), int(1), int(0)]),
        call("BC", &[int(1), int(1), int(0), int(20)]),
        call("C", &[int(2), int(2), int(2)]),
        call("CR", &[int(1)]),
        call("V", &[int(0x80 + 5), int(12), int(0), int(10)]),
        call("B", &[int(-1), int(1), int(9)]),
        say(0),
    ]);
    let mut engine = engine(&game);
    engine.tick(&*game).unwrap();
    let stage = engine.stage();
    // The character comes with the background, in one change from nothing.
    let change = stage.change.as_ref().unwrap();
    assert_eq!((change.way.clone(), change.length), (Way::Fade, 20));
    assert!(change.from.back.is_none() && change.from.characters.is_empty());
    assert_eq!(
        stage.scene.back.as_ref().unwrap().name,
        "B000102.tga",
        "the night version"
    );
    let character = &stage.scene.characters[0];
    assert_eq!(
        (character.x, &*character.picture.name),
        (352.0, "kaz000001.tga")
    );
    assert!(
        character.picture.curves.is_empty(),
        "it came before the background's tone"
    );
    let wait = |engine: &mut Engine, ticks: u32| {
        for _ in 0..ticks {
            engine.tick(&*game).unwrap();
        }
    };
    wait(&mut engine, 19);
    assert_eq!(engine.stage().scene.characters.len(), 1);
    wait(&mut engine, 1);
    let scene = &engine.stage().scene;
    assert_eq!(scene.characters.len(), 2);
    assert_eq!(scene.characters[1].picture.curves, ["night.AMP"]);
    wait(&mut engine, 15);
    assert_eq!(engine.stage().scene.characters.len(), 1);
    wait(&mut engine, 15);
    let stage = engine.stage();
    assert_eq!(stage.scene.back.as_ref().unwrap().name, "v000120.tga");
    assert!(stage.scene.characters.is_empty());
    assert!(
        matches!(&stage.change.as_ref().unwrap().way, Way::Pattern { name, .. } if name == "f0005.bmp")
    );
    assert!(engine.progress.seen.contains("v000120"));
    // A version that is not there leaves the first one of the same number.
    wait(&mut engine, 10);
    assert_eq!(
        engine.stage().scene.back.as_ref().unwrap().name,
        "B000100.tga"
    );
    assert!(engine.stage().change.is_none());
    assert_eq!(engine.wait(), Some(&Wait::Reader));
}

#[test]
fn waiting_can_be_cut_short_or_skipped() {
    let code = [
        call("Wait", &[int(600)]),
        call("StartTimer", &[]),
        call("Wait", &[int(30)]),
        set(global(1), value("GetTimer", &[])),
        say(0),
        call("Wait", &[int(600)]),
        say(2),
    ];
    let game = game(&code);
    let mut engine = engine(&game);
    engine.tick(&*game).unwrap();
    engine.go_on();
    assert_eq!(settle(&mut engine, &game), 30);
    // Skipping stops at a line that was not read.
    engine.skip = Skip::Read;
    settle(&mut engine, &game);
    assert_eq!((engine.skip, engine.line().unwrap().text), (Skip::Off, 0));
    engine.skip = Skip::All;
    settle(&mut engine, &game);
    assert_eq!(engine.line().unwrap().text, 2);
    assert!(engine.skipping());
}

#[test]
fn choices_flags_and_saves() {
    let code = [
        call("M", &[int(4)]),
        call("SEP", &[int(2), int(7), int(0), int(1), int(100)]),
        call("SetSelectMess", &[text(5)]),
        call("SetSelectMess", &[text(6)]),
        set(
            global(1),
            [value("SetSelect", &[]), int(1), op(16)].concat(),
        ),
        when(
            [global(1), int(2), op(8)].concat(),
            call("SetGameFlag", &[int(80), int(1)]),
            None,
            ["", "x"],
        ),
        say(0),
    ];
    let game = game(&code);
    let mut engine = engine(&game);
    settle(&mut engine, &game);
    assert_eq!(engine.choices(), [5, 6]);
    let music = Request::Music {
        piece: 4,
        volume: 255,
        fade: 0,
        looping: true,
    };
    let sound = Request::Sound {
        channel: Some(2),
        sound: 7,
        volume: 100,
        fade: 0,
        looping: true,
    };
    assert_eq!(engine.take_requests(), [music.clone(), sound.clone()]);
    assert!(engine.progress.flag(104), "music unlocks itself");
    let saved = engine.save().unwrap();
    engine.choose(7);
    assert_eq!(engine.choices().len(), 2, "there is no such choice");
    engine.choose(0);
    settle(&mut engine, &game);
    assert!(!engine.progress.flag(80));

    let mut engine = Engine::load(&saved, &*game, Progress::default()).unwrap();
    assert_eq!(engine.take_requests(), [music, sound]);
    assert_eq!(engine.choices(), [5, 6]);
    engine.choose(1);
    settle(&mut engine, &game);
    assert!(engine.progress.flag(80));
    assert!(Engine::load(&saved[..saved.len() / 2], &*game, Progress::default()).is_err());
}

#[test]
fn sounds_are_waited_for() {
    let game = game(&[
        call("SEP", &[int(1), int(7), int(0), int(0)]),
        call("SEW", &[int(1)]),
        call("SEP", &[int(1), int(7)]),
        call("SEW", &[int(1)]),
        say(0),
    ]);
    let mut engine = engine(&game);
    for _ in 0..5 {
        engine.tick(&*game).unwrap();
        assert_eq!(engine.wait(), Some(&Wait::Sound(1)));
    }
    engine.sounds.clear();
    settle(&mut engine, &game);
    assert_eq!(
        engine.wait(),
        Some(&Wait::Reader),
        "a repeating sound has no end"
    );
}

/// The scenes of a stage where all images are 1280 by 720, but for small patterns.
fn drawn(stage: &Stage, now: u64) -> Vec<Layer> {
    let layers = scene::stage(scene::WIDE, stage, now, &|_| Some([1280.0, 720.0]));
    layers.into_iter().skip(1).collect()
}

fn inside(layer: &Layer) -> &[Layer] {
    match &layer.paint {
        Paint::Scene(layers) => layers,
        paint => panic!("{paint:?}"),
    }
}

#[test]
fn a_new_picture_pushes_the_old_one_away() {
    let sides = [
        (16, [0.0, -720.0]),
        (17, [0.0, 720.0]),
        (18, [1280.0, 0.0]),
        (19, [-1280.0, 0.0]),
    ];
    for (mode, [x, y]) in sides {
        let game = game(&[call("B", &[int(mode), int(1), int(0), int(20)]), say(0)]);
        let mut engine = engine(&game);
        engine.tick(&*game).unwrap();
        let place = |after: u64| {
            let layers = drawn(engine.stage(), engine.now() + after);
            layers.iter().map(|layer| layer.rect).collect::<Vec<_>>()
        };
        let from = place(0);
        assert_eq!(from[0][..2], [0.0, 0.0]);
        assert_eq!(from[1][..2], [x, y], "{mode}");
        // Three quarters of the way in half of the time.
        let half = place(10);
        assert_eq!(half[1][..2], [x / 4.0, y / 4.0]);
        assert_eq!(half[0][..2], [-x * 0.75, -y * 0.75]);
    }
}

#[test]
fn shaking_moves_enlarges_and_turns() {
    let pose = |kind: i32, size: f32, length: u64, direction: i32, speed: i32, time: u64| {
        let shake = Shake {
            kind,
            size,
            start: 100,
            length,
            direction,
            speed,
        };
        let stage = Stage {
            shake: Some(shake),
            ..Stage::default()
        };
        stage.pose(100 + time)
    };
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} {b}");
    // A wave has a quarter behind it after two ticks, and dies away.
    near(pose(0, 20.0, 0, 6, 256, 0).offset[0], 0.0);
    near(pose(0, 20.0, 0, 6, 256, 2).offset[0], 20.0);
    near(pose(0, 20.0, 4, 4, 256, 2).offset[1], -10.0);
    let slanted = pose(0, 20.0, 0, 1, 256, 2).offset;
    near(slanted[0], -20.0);
    near(slanted[1], 20.0);
    near(pose(1, 8.0, 0, 6, 0, 3).offset[0], -8.0);
    near(pose(1, 8.0, 0, 6, 0, 4).offset[0], 8.0);
    near(pose(2, 20.0, 0, 0, 0, 10).scale, 2.0);
    near(pose(2, 20.0, 0, 0, 0, 20).scale, 1.0);
    assert_eq!(pose(3, 8.0, 0, 0, 0, 6), pose(3, 8.0, 0, 0, 0, 7));
    near(pose(4, 2.0, 40, 1, 4096, 20).turn, 270.0);
    near(pose(4, 50.0, 0, 0, 4096, 10).turn, -5.0);
    near(pose(5, 6.0, 0, 0, 256, 2).turn, -6.0);
    near(pose(6, 6.0, 0, 0, 0, 4).turn, 6.0);
}

#[test]
fn views_glide_and_are_waited_for() {
    let game = game(&[
        call(
            "Z",
            &[
                float(640.0),
                float(360.0),
                float(640.0),
                float(360.0),
                int(20),
                int(0),
                int(0),
            ],
        ),
        call("WSZ", &[]),
        say(0),
    ]);
    let mut engine = engine(&game);
    engine.tick(&*game).unwrap();
    let start = engine.now();
    assert_eq!(engine.wait(), Some(&Wait::Until(start + 20)));
    // Half of the way the picture is half as large again, not three quarters.
    let view = engine.stage().scene.view.value(start + 10);
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{view:?}");
    near(view[2], 1280.0 / 1.5);
    near(view[0], 1280.0 / 3.0);
    settle(&mut engine, &game);
    assert_eq!(
        engine.stage().scene.view.value(engine.now()),
        [640.0, 360.0, 640.0, 360.0]
    );
    let problems = format!("{:?}", engine.problems);
    assert!(
        problems.contains("arguments after the first 6"),
        "{problems}"
    );
}

#[test]
fn weather_comes_and_goes() {
    let game = game(&[
        call(
            "SetWeather",
            &[int(4 | 256), int(0), int(40), int(20), int(1)],
        ),
        call("Wait", &[int(200)]),
        call("ChangeWeather", &[int(5), int(200), int(4)]),
        call("Wait", &[int(400)]),
        call("ResetWeather", &[]),
        say(0),
        call("SetWeather", &[int(2), int(0), int(10), int(5), int(2)]),
        call("SetWeather", &[int(9), int(0), int(10), int(5), int(2)]),
        say(0),
    ]);
    let mut engine = engine(&game);
    let dots = |engine: &Engine| {
        let weather = engine.stage().weather.as_ref();
        weather.map_or(0, |weather| weather.dots().len())
    };
    for _ in 0..110 {
        engine.tick(&*game).unwrap();
    }
    assert_eq!(dots(&engine), 20, "one in five ticks, up to 20");
    let layers = drawn(engine.stage(), engine.now());
    let flakes = |layer: &Layer| matches!(layer.paint, Paint::Flakes(_));
    assert_eq!(layers.len(), 1);
    assert!(inside(&layers[0]).iter().any(flakes), "behind characters");
    let saved = serde_json::to_vec(engine.stage()).unwrap();
    assert_eq!(
        &serde_json::from_slice::<Stage>(&saved).unwrap(),
        engine.stage()
    );
    for _ in 0..480 {
        engine.tick(&*game).unwrap();
    }
    assert_eq!(dots(&engine), 4);
    while engine.wait() != Some(&Wait::Weather) {
        engine.tick(&*game).unwrap();
    }
    for _ in 0..500 {
        engine.tick(&*game).unwrap();
    }
    assert_eq!(engine.wait(), Some(&Wait::Reader));
    assert!(engine.stage().weather.is_none());
    engine.go_on();
    engine.tick(&*game).unwrap();
    assert!(engine.problems.contains("weather 9 is left out"));
}

#[test]
fn slots_are_animated_turned_and_mirrored() {
    let game = game(&[
        call("B", &[int(-1), int(1), int(0)]),
        call("CW", &[int(1), int(1), int(1)]),
        call("LoadBmpAnime", &[int(0), text(11), int(2)]),
        call("SetBmpMove", &[int(0), int(10), int(20)]),
        call("LoadBmp", &[int(1), text(8), int(9)]),
        call("SetBmpParam", &[int(1), int(5), int(255)]),
        call("SetBmpRevParam", &[int(1), int(1)]),
        call("SetBmpRoll", &[int(1), int(40), int(30), int(1024)]),
        call("WaitBmpAnime", &[int(0)]),
        call("SetBmpAnimePlay", &[int(0), int(1), int(1), int(0)]),
        call("WaitBmpAnime", &[int(0)]),
        say(0),
    ]);
    let mut engine = engine(&game);
    engine.tick(&*game).unwrap();
    assert_eq!(engine.wait(), Some(&Wait::Animation(0)));
    let layers = drawn(engine.stage(), engine.now() + 60);
    let [.., scene] = &layers[..] else { panic!() };
    // Black, the background, the animation, the character, the slot in front, and what
    // makes its product twice as bright.
    let [_, _, moving, _, front, twice] = inside(scene) else {
        panic!("{scene:?}");
    };
    assert_eq!(moving.rect, [13.0, 25.0, 4.0, 4.0]);
    let Paint::Image { asset, part } = &moving.paint else {
        panic!();
    };
    assert!(matches!(asset, Asset::Picture { name, .. } if name == "pict.tga"));
    assert_eq!(part, &[0.0, 0.0, 4.0, 4.0]);
    assert_eq!(
        (front.turn, front.mirror),
        (([40.0, 30.0], 90.0), [true, false])
    );
    assert_eq!(
        (front.blend, twice.blend),
        (Blend::Multiply, Blend::Overlay)
    );
    assert_eq!((twice.filter.add, twice.turn), ([1.0; 3], front.turn));
    assert!(scene::wanted(engine.stage()).contains(asset));
    let ticks = (0..100).take_while(|_| {
        engine.tick(&*game).unwrap();
        engine.wait() == Some(&Wait::Animation(0))
    });
    assert_eq!(ticks.count(), 22);
    // What has no end is not waited for.
    assert_eq!(engine.wait(), Some(&Wait::Reader));
}

#[test]
fn slots_play_movies() {
    let code = [
        call("SetBmpAvi", &[int(3), text(7), int(9)]),
        call("SetBmpMove", &[int(3), int(10), int(20)]),
        call("SetBmpParam", &[int(3), int(7), int(255)]),
        call("WaitBmpAvi", &[int(3)]),
        call("BC", &[int(5 + 0x80), int(1), int(0), int(20)]),
        call("ReleaseBmp", &[int(3)]),
        call("SetBmpAvi", &[int(3), text(8), int(9)]),
        call("WaitBmpAvi", &[int(3)]),
        say(0),
    ];
    let game = game_with(&code, |folder| folder.with("mv010.pak", b"movie".to_vec()));
    let mut engine = engine(&game);
    for _ in 0..5 {
        engine.tick(&*game).unwrap();
        assert_eq!(engine.wait(), Some(&Wait::Picture(3)));
    }
    let wanted = scene::wanted(engine.stage());
    let film = |asset: &&Asset| matches!(asset, Asset::Movie { .. });
    let film = wanted.iter().find(film).expect("a movie to play");
    // The scene has fallen apart: white, and the opposite of the slot off it.
    let layers = drawn(engine.stage(), engine.now());
    let [.., white, taken] = &layers[..] else {
        panic!("{layers:?}");
    };
    assert_eq!(
        (white.blend, taken.blend),
        (Blend::Difference, Blend::Subtract)
    );
    assert!(matches!(&taken.paint, Paint::Image { asset, .. } if asset == film));
    assert_eq!(taken.rect[..2], [10.0, 20.0]);
    let saved = serde_json::to_vec(engine.stage()).unwrap();
    let saved: Stage = serde_json::from_slice(&saved).unwrap();
    assert_eq!(&saved, engine.stage());
    engine.movies.clear();
    for _ in 0..10 {
        engine.tick(&*game).unwrap();
    }
    // It lies in front of the scenes while one becomes the other.
    let layers = drawn(engine.stage(), engine.now());
    let is_film =
        |layer: &Layer| matches!(&layer.paint, Paint::Image { asset, .. } if asset == film);
    let [old, new, movie @ ..] = &layers[..] else {
        panic!("{layers:?}");
    };
    assert!(!inside(old).iter().chain(inside(new)).any(is_film));
    assert!(new.filter.pattern.is_some());
    assert!(movie.len() == 2 && movie.iter().all(is_film));
    settle(&mut engine, &game);
    settle(&mut engine, &game);
    // One that is not there is not waited for.
    assert_eq!(engine.wait(), Some(&Wait::Reader));
    assert!(engine.stage().scene.bitmaps.is_empty());
    let problems = format!("{:?}", engine.problems);
    assert!(problems.contains("movie pict.tga is missing"), "{problems}");
}

#[test]
fn rain_falls_and_ends() {
    let code = [
        call("R", &[int(8), int(20), int(30)]),
        say(0),
        call("R", &[int(0), int(0), int(0)]),
        say(0),
        call("R", &[int(1)]),
        say(0),
    ];
    let game = game(&code);
    let mut engine = engine(&game);
    settle(&mut engine, &game);
    for _ in 0..200 {
        engine.tick(&*game).unwrap();
    }
    let weather = engine.stage().weather.as_ref().unwrap();
    let dots = weather.dots();
    assert!(!dots.is_empty() && dots.len() <= 256);
    let layers = drawn(engine.stage(), engine.now());
    let drop = |layer: &Layer| matches!(layer.paint, Paint::Flakes(_) | Paint::Fill(_));
    assert!(
        layers.iter().any(drop)
            || layers.iter().any(|layer| {
                matches!(&layer.paint, Paint::Scene(inner) if inner.iter().any(drop))
            })
    );
    engine.go_on();
    settle(&mut engine, &game);
    for _ in 0..600 {
        engine.tick(&*game).unwrap();
    }
    assert!(engine.stage().weather.is_none());
    engine.go_on();
    settle(&mut engine, &game);
    let problems = format!("{:?}", engine.problems);
    assert!(problems.contains("R with 1 arguments"), "{problems}");
}

#[test]
fn voices_have_channels_and_music_is_held() {
    let game = game(&[
        call("VI", &[int(0), int(1001)]),
        call("VA", &[int(1), int(100), int(0), int(2), int(3)]),
        call("VW", &[int(2)]),
        call("VS", &[int(-2), int(2)]),
        call("M", &[int(4)]),
        call("MP", &[int(1)]),
        call("MV", &[int(90), int(12)]),
        call("MW", &[]),
        say(0),
        call("SetDemoMode", &[int(1), int(25)]),
        call("K", &[]),
    ]);
    let mut engine = engine(&game);
    engine.tick(&*game).unwrap();
    assert_eq!(engine.wait(), Some(&Wait::Voice(2)));
    let requests = engine.take_requests();
    let [Request::Voice(speech)] = &requests[..] else {
        panic!("{requests:?}");
    };
    assert_eq!((speech.channel, speech.volume), (2, 100));
    engine.voices.clear();
    assert_eq!(settle(&mut engine, &game), 12);
    let requests = engine.take_requests();
    assert_eq!(
        requests[0],
        Request::VoiceStop {
            channel: 2,
            fade: 30
        }
    );
    assert!(requests.contains(&Request::MusicPause(true)));
    let saved = engine.save().unwrap();
    let mut again = Engine::load(&saved, &*game, Progress::default()).unwrap();
    assert!(again.take_requests().contains(&Request::MusicPause(true)));
    engine.go_on();
    engine.tick(&*game).unwrap();
    assert_eq!(engine.wait(), Some(&Wait::Until(engine.now() + 25)));
}

#[test]
fn pages_of_text_start_where_scripts_say() {
    let game = game(&[
        call("NevelMode", &[int(1)]),
        say(0),
        say(2),
        call("NB", &[]),
        say(7),
    ]);
    let mut engine = engine(&game);
    let mut page = || {
        settle(&mut engine, &game);
        let texts = engine.page().unwrap().iter().map(|line| line.text);
        let texts: Vec<_> = texts.collect();
        engine.go_on();
        texts
    };
    assert_eq!((page(), page(), page()), (vec![0], vec![0, 2], vec![7]));
}

#[test]
fn unknown_functions_stop_the_game_unless_it_is_lenient() {
    let game = game(&[call("Mystery", &[int(9)]), call("NB", &[]), say(0)]);
    let error = format!("{:#}", engine(&game).tick(&*game).unwrap_err());
    assert!(
        error.contains("Mystery") && error.contains("1001 at 0x"),
        "{error}"
    );
    let mut engine = engine(&game);
    engine.lenient = true;
    settle(&mut engine, &game);
    assert_eq!(engine.wait(), Some(&Wait::Reader));
    let problems: Vec<_> = engine.problems.iter().map(String::as_str).collect();
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("NB") && problem.contains("unconfirmed"))
    );
}

#[test]
fn missing_files_leave_holes() {
    let game = game(&[
        call("B", &[int(1), int(77), int(0)]),
        call("C", &[int(1), int(55), int(1)]),
        call("LoadBmp", &[int(0), text(4), int(1)]),
        call("LoadBmp", &[int(1), text(3), int(1)]),
        call("M", &[int(99)]),
        say(0),
    ]);
    let mut engine = engine(&game);
    settle(&mut engine, &game);
    assert_eq!(engine.wait(), Some(&Wait::Reader));
    assert!(engine.stage().scene.back.is_none());
    let problems = engine
        .problems
        .iter()
        .filter(|problem| problem.contains("missing"));
    assert_eq!(problems.count(), 3, "{:?}", engine.problems);
}

// The player.

#[derive(Clone, Default)]
struct Disk(Arc<Mutex<BTreeMap<String, Vec<u8>>>>);

impl Store for Disk {
    fn read(&self, name: &str) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn write(&self, name: &str, data: &[u8]) -> anyhow::Result<()> {
        self.0.lock().unwrap().insert(name.into(), data.into());
        Ok(())
    }
}

fn player(game: &Arc<Game>, disk: &Disk) -> Player {
    Player::new(game.clone(), Box::new(disk.clone()), 7, false).unwrap()
}

fn layers(player: &mut Player) -> Vec<Layer> {
    let game = player.game.clone();
    let sizes = |asset: &Asset| {
        let image = game.image(asset).unwrap()?;
        Some([image.width as f32, image.height as f32])
    };
    player.layers(&sizes).unwrap()
}

/// All text in the host's font.
fn shown(player: &mut Player) -> String {
    let layers = layers(player);
    let glyphs = layers.iter().filter_map(|layer| match &layer.paint {
        Paint::Text(glyphs) => Some(
            glyphs
                .iter()
                .map(|glyph| glyph.character)
                .collect::<String>(),
        ),
        _ => None,
    });
    glyphs.collect()
}

struct Hand {
    player: Player,
    now: u64,
}

impl Hand {
    fn new(game: &Arc<Game>, disk: &Disk) -> Self {
        Self {
            player: player(game, disk),
            now: 0,
        }
    }

    fn press(&mut self, input: Input) {
        self.now += 20;
        self.player.update(self.now, &[input]).unwrap();
        self.rest(60);
    }

    fn rest(&mut self, milliseconds: u64) {
        for _ in 0..milliseconds / 20 {
            self.now += 20;
            self.player.update(self.now, &[]).unwrap();
        }
    }

    fn text(&mut self) -> String {
        shown(&mut self.player)
    }
}

#[test]
fn a_line_is_typed_and_has_pages() {
    let game = game(&[say(0), say(2)]);
    let mut hand = Hand::new(&game, &Disk::default());
    assert!(hand.text().contains("INTRODUCTORY"));
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Game);
    let part = hand.text();
    assert!(
        "最初の行".starts_with(&part) && part != "最初の行",
        "{part}"
    );
    hand.press(Input::Confirm);
    assert_eq!(hand.text(), "最初の行", "the first press completes it");
    hand.press(Input::Confirm);
    hand.rest(1000);
    assert_eq!(hand.text(), "次の行", "the rest waits for the reader");
    hand.press(Input::Confirm);
    hand.rest(1000);
    assert_eq!(hand.text(), "次の行その先");
    // Automatic mode goes on after a while, and the story ends at the title.
    hand.press(Input::Auto);
    hand.rest(3000);
    assert_eq!(hand.player.screen(), Screen::Title);
    assert!(hand.player.progress().read.contains_key("1001"));
}

#[test]
fn saving_and_loading() {
    let game = game(&[call("M", &[int(5)]), say(0), say(10)]);
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    hand.press(Input::Confirm);
    hand.rest(1000);
    assert!(hand.player.can_save());
    hand.press(Input::QuickSave);
    hand.press(Input::Confirm);
    hand.rest(2000);
    assert_eq!(hand.text(), "長い行");
    hand.player.save(3).unwrap();
    let bytes = disk.0.lock().unwrap()["save03.json"].clone();
    disk.0.lock().unwrap().insert("save24.json".into(), bytes);
    assert!(hand.player.load(24).is_err());
    assert_eq!(hand.text(), "長い行");

    let mut hand = Hand::new(&game, &disk);
    assert!(
        hand.player.progress().flag(105),
        "progress outlives a session"
    );
    hand.player.load(0).unwrap();
    let music = Request::Music {
        piece: 5,
        volume: 255,
        fade: 0,
        looping: true,
    };
    hand.rest(40);
    let orders = hand.player.take_orders();
    assert_eq!(orders, [Order::Silence, Order::Play(music)]);
    assert_eq!(hand.text(), "最初の行");
    hand.press(Input::QuickLoad);
    assert_eq!(hand.text(), "最初の行");
    // A damaged slot hurts neither the list nor the running story.
    disk.0
        .lock()
        .unwrap()
        .insert("save00.json".into(), b"{".to_vec());
    hand.press(Input::QuickLoad);
    assert!(hand.text().contains("最初の行"));
    assert!(hand.player.load(5).is_err());
    let mut hand = Hand::new(&game, &disk);
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Load);
    let list = hand.text();
    assert!(list.contains("長い行") && list.contains("Q   ……"), "{list}");
}

#[test]
fn every_screen_opens_and_closes() {
    let game = game(&[
        call("V", &[int(1), int(10010), int(0)]),
        call("SetGameFlag", &[int(80), int(1)]),
        call("M", &[int(5)]),
        say(0),
        call("SetSelectMess", &[text(5)]),
        call("SetSelect", &[]),
        call("Calender", &[int(2007), int(12), int(24)]),
        call("NevelMode", &[int(1)]),
        [say(0), say(2)].concat().repeat(14),
    ]);
    let mut hand = Hand::new(&game, &Disk::default());
    hand.press(Input::Confirm);
    hand.rest(1000);
    hand.press(Input::Cancel);
    for screen in [Screen::Save, Screen::Load, Screen::Log(0), Screen::Settings] {
        hand.press(Input::Down);
        hand.press(Input::Confirm);
        assert_eq!(hand.player.screen(), screen);
        assert!(!hand.text().is_empty());
        // Down from the newest line closes the log.
        let moves = [Input::Up, Input::Down];
        for input in moves.into_iter().filter(|_| screen != Screen::Log(0)) {
            hand.press(input);
            hand.text();
        }
        hand.press(Input::Cancel);
        assert_eq!(hand.player.screen(), Screen::Menu, "after {screen:?}");
        let steps = match screen {
            Screen::Save => 1,
            Screen::Load => 2,
            Screen::Log(_) => 3,
            _ => 0,
        };
        for _ in 0..steps {
            hand.press(Input::Down);
        }
    }
    hand.press(Input::Cancel);
    hand.press(Input::HideText);
    assert_eq!(hand.text(), "");
    hand.press(Input::Confirm);
    assert_eq!(hand.text(), "最初の行");
    hand.press(Input::Confirm);
    assert_eq!(hand.text(), "最初の行はい");
    hand.press(Input::Confirm);
    hand.rest(400);
    assert!(hand.text().contains("2007 / 12 / 24"));
    hand.rest(3000);
    assert_eq!(hand.text(), "最初の行");
    // Lines gather until the page is full, and then a new one starts.
    let mut longest = 0;
    for _ in 0..40 {
        hand.press(Input::Confirm);
        hand.rest(300);
        longest = longest.max(hand.text().chars().count());
    }
    assert!((40..120).contains(&longest), "{longest}");
}

#[test]
fn collections_show_what_was_seen() {
    let picture = tga([1280, 720], 24, [9, 9, 9, 0]);
    let game = game_with(
        &[
            call("V", &[int(1), int(10010), int(0)]),
            call("SetGameFlag", &[int(80), int(1)]),
            call("M", &[int(5)]),
            say(0),
        ],
        |folder| {
            folder.with("patch.pak", {
                let replay = script(&[
                    when(
                        [value("GetReplayMode", &[]), int(1), op(8)].concat(),
                        say(10),
                        None,
                        ["", "x"],
                    ),
                    call("GoTitle", &[]),
                ]);
                kcap(&[
                    ("v100100.tga", &picture, true),
                    ("9999.bnr", &replay, true),
                    ("9999.txt", &texts(TEXTS), true),
                ])
            })
        },
    );
    let mut hand = Hand::new(&game, &Disk::default());
    let open = |hand: &mut Hand, steps: usize| {
        for _ in 0..steps {
            hand.press(Input::Down);
        }
        hand.press(Input::Confirm);
    };
    open(&mut hand, 3);
    assert_eq!(hand.player.screen(), Screen::Album(0));
    assert!(hand.player.assets().is_empty());
    hand.press(Input::Cancel);
    hand.press(Input::Confirm);
    hand.rest(1500);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Title);
    open(&mut hand, 3);
    assert_eq!(hand.player.assets().len(), 1);
    hand.press(Input::Point([200.0, 60.0]));
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Picture(0, 0));
    let shown = layers(&mut hand.player);
    assert!(
        shown
            .iter()
            .any(|layer| layer.rect == WHOLE && matches!(layer.paint, Paint::Image { .. }))
    );
    hand.press(Input::Confirm);
    hand.press(Input::Cancel);
    open(&mut hand, 4);
    assert_eq!(hand.player.screen(), Screen::Music);
    assert!(hand.text().contains("いつか見た景色"));
    hand.player.take_orders();
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    let orders = hand.player.take_orders();
    assert!(
        matches!(orders[..], [Order::Play(Request::Music { piece: 5, .. })]),
        "{orders:?}"
    );
    hand.press(Input::Cancel);
    open(&mut hand, 5);
    assert_eq!(hand.player.screen(), Screen::Replays);
    hand.press(Input::Confirm);
    hand.rest(1500);
    assert_eq!(hand.text(), "長い行");
    assert!(!hand.player.can_save());
    hand.press(Input::Confirm);
    assert_eq!(
        hand.player.screen(),
        Screen::Replays,
        "back to where it was chosen"
    );
}

/// Random bytes in place of a script must end in an error, not in a crash.
#[test]
fn broken_programs_do_not_crash() {
    let good = script(&[
        say(0),
        when(global(1), print(int(1)), Some(print(int(2))), ["a", "b"]),
        control(&[N(7), N(1), To("one"), N(1), To("out")]),
        [int(1), control(&[N(16)])].concat(),
        mark("one"),
        control(&[N(10)]),
        mark("out"),
    ]);
    let mut seed = 1u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        seed >> 8
    };
    for _ in 0..20_000 {
        let mut data = good.clone();
        for _ in 0..random() % 4 + 1 {
            let at = random() as usize % data.len() / 4 * 4;
            let new = [random() % 32, random() % 200, random()][random() as usize % 3];
            data[at..at + 4].copy_from_slice(&new.to_le_bytes());
        }
        let Ok(program) = Program::parse("a", &data) else {
            continue;
        };
        let scripts = Programs(BTreeMap::from([("a", Arc::new(program))]));
        let mut machine = Machine::new(scripts.0["a"].clone(), Vec::new());
        let mut budget = 2000;
        while let Ok(Step::Call { arguments, .. }) = machine.run(&scripts, &|_| None, &mut budget) {
            machine.give(arguments.first().copied().unwrap_or(Value::ZERO));
        }
    }
}

#[test]
fn a_survey_names_what_is_not_understood() {
    let code = [
        call("B", &[int(1), [int(2), op(23)].concat(), int(0)]),
        call("Mystery", &[int(9)]),
        call("SetSelectMess", &[text(5)]),
        call("SetSelectMess", &[text(6)]),
        set(global(1), value("SetSelect", &[])),
        when(
            [global(1), int(1), op(8)].concat(),
            call("M", &[int(99)]),
            None,
            ["", "x"],
        ),
        say(0),
    ];
    let game = game(&code);
    let scripts = survey::scripts(&game);
    assert_eq!((scripts.scripts, scripts.broken.len()), (2, 0));
    let unknown = scripts.unknown(&game);
    let names: Vec<_> = unknown
        .iter()
        .map(|id| &*game.functions()[id].name)
        .collect();
    assert_eq!(names, ["Mystery"]);
    let mut report = String::new();
    scripts.write(&game, &mut report).unwrap();
    assert!(report.contains("Mystery UNKNOWN 1 1001"), "{report}");
    assert!(report.contains("from the end 1: -2"), "{report}");
    assert!(!report.contains("最初"));
    assert_eq!(survey::images(&game.store), (10, Vec::new()));

    let mut progress = Progress::default();
    for (round, music) in [(0, false), (1, true)] {
        let played = survey::play(&game, "1001", round, &mut progress).unwrap();
        assert_eq!((played.lines, played.choices, played.stopped), (1, 1, None));
        let problems = played.problems;
        assert_eq!(
            problems.contains("missing: music 99"),
            music,
            "{problems:?}"
        );
        assert!(problems.iter().any(|problem| problem.contains("Mystery")));
    }
}

/// Set `CRYSIRROR_LEAF_GAME` to the folder of an installed *White Album 2*.
fn installed() -> Game {
    let folder = std::env::var_os("CRYSIRROR_LEAF_GAME").expect("CRYSIRROR_LEAF_GAME");
    Game::open(
        Box::new(files::Folder::open(folder).unwrap()),
        Edition::Auto,
    )
    .unwrap()
}

#[test]
#[ignore = "needs an owned game"]
fn installed_game_decodes() {
    let game = installed();
    let scripts = survey::scripts(&game);
    assert!(
        scripts.scripts > 0 && scripts.broken.is_empty(),
        "{:?}",
        scripts.broken
    );
    let unknown = scripts.unknown(&game);
    let name = |id: &u16| game.functions().get(id).map(|function| &function.name);
    let unknown: Vec<_> = unknown.iter().map(|id| (id, name(id))).collect();
    assert!(
        unknown.is_empty(),
        "functions of unknown meaning: {unknown:?}"
    );
    let (count, failed) = survey::images(&game.store);
    assert!(count > 0 && failed.is_empty(), "{failed:?}");
    assert!(game.has_letters());
}

/// Plays with changing choices. What was guessed, left out or missing is printed;
/// `--nocapture` shows it.
#[test]
#[ignore = "needs an owned game"]
fn installed_game_plays() {
    let game = installed();
    let mut progress = Progress::default();
    for round in 0..4 {
        for (title, script) in game.starts() {
            let played = survey::play(&game, script, round, &mut progress).unwrap();
            println!("{title}: {played:#?}");
            assert_eq!(played.stopped, None);
        }
    }
}
