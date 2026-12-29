// SPDX-License-Identifier: MPL-2.0
//! Scenario playback on scripts assembled here; no commercial game data is involved.
mod common;

use anyhow::{Context, Result};
use common::{cat, file, m, n, script};
use crysirror_kid::{
    bytes::Cursor,
    code, effects,
    expr::{Expr, Memory, Space},
    layers,
    machine::{Background, Event, MEMORY, Machine, Progress, Scripts, Stop},
    player::{Asset, Draw, Input, Layer, Library, Player, Request, Screen, Store, wrap},
    profile::{
        Archives, EVER17, Effect, NEVER7, Op, PROFILES, Placement, Profile, Slot, Stops, TokenKind,
        Transition, View,
    },
    prt::Image,
    scr::Script,
    text::{self, Encoding},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

/// `memory[address]`, for an address below 0x1000.
fn mem(address: u16) -> Vec<u8> {
    vec![0x28, 9, 0xa0 | (address >> 8) as u8, address as u8, 0, 0]
}

fn set(address: u16, value: u8) -> Vec<u8> {
    vec![
        0xfe,
        0x28,
        9,
        0xa0 | (address >> 8) as u8,
        address as u8,
        0,
        0x14,
        1,
        0x80 | value,
        0,
        0,
    ]
}

const FADE: Stop = Stop::Scene {
    transition: Transition::Fade,
    ticks: None,
};

#[derive(Default)]
struct Files(HashMap<String, Vec<u8>>);

impl Scripts for Files {
    fn script(&self, name: &str) -> Result<Vec<u8>> {
        self.0
            .get(name)
            .cloned()
            .with_context(|| format!("no script {name}"))
    }
}

impl Library for Files {
    fn image(&self, asset: &Asset) -> Result<Image> {
        let (width, height) = if matches!(asset, Asset::Background(_)) {
            (800, 600)
        } else {
            (100, 200)
        };
        let rgba = vec![0; (width * height * 4) as usize];
        Ok(Image {
            width,
            height,
            offset: [40, 0],
            base_width: 200,
            has_alpha: true,
            rgba,
        })
    }
}

fn files(parts: &[(&str, Vec<u8>)]) -> Files {
    Files(
        parts
            .iter()
            .map(|(name, data)| (name.to_string(), data.clone()))
            .collect(),
    )
}

struct Cells(Vec<i32>);

impl Memory for Cells {
    fn load(&mut self, space: Space, address: i32) -> Result<i32> {
        if let Space::ByteOffset(base) = space {
            return self.number(base + address);
        }
        self.0.get(address as usize).copied().context("address")
    }
    fn store(&mut self, _: Space, address: i32, value: i32) -> Result<()> {
        *self.0.get_mut(address as usize).context("address")? = value;
        Ok(())
    }
    fn block(&mut self, slot: Option<i32>, index: i32) -> Result<i32> {
        Ok(slot.unwrap_or(0) * 1000 + index * 100)
    }
    fn number(&mut self, offset: i32) -> Result<i32> {
        Ok(offset + 1)
    }
    fn random(&mut self, limit: i32) -> Result<i32> {
        Ok(limit - 1)
    }
    fn input(&mut self, op: u8) -> Result<i32> {
        Ok(i32::from(op) * 10)
    }
    fn stored(&mut self, _: i32) -> Result<()> {
        Ok(())
    }
}

#[test]
fn expressions_follow_precedence_and_store() {
    let mut cells = Cells(vec![0, 7, 2, 0]);
    let mut run = |raw: &[u8]| {
        let mut input = Cursor::new(raw, 0);
        let values = Expr::parse(&mut input).and_then(|expr| expr.run(&mut cells));
        values.inspect(|_| assert!(input.is_empty(), "{raw:02x?}"))
    };
    // 2 + 3 * 4, with the multiplication and then the addition binding first.
    let sum = |plus: u8, times: u8| vec![0x82, 0, 0x03, plus, 0x83, 0, 0x01, times, 0x84, 0, 0];
    assert_eq!(run(&sum(1, 2)).unwrap(), [14]);
    assert_eq!(run(&sum(2, 1)).unwrap(), [20]);
    // Left to right for equal precedence: 9 - 4 - 1.
    assert_eq!(
        run(&[0x89, 0, 4, 1, 0x84, 0, 4, 1, 0x81, 0, 0]).unwrap(),
        [4]
    );
    // Every constant length, negative ones included, and several values at once.
    let constants = [
        0x9f, 0, 0xa1, 0x02, 0, 0xbf, 0xfe, 0, 0xc1, 0x34, 0x12, 0, 0xe0, 1, 0, 0, 0x80, 0, 0,
    ];
    assert_eq!(
        run(&constants).unwrap(),
        [-1, 0x102, -2, 0x11234, i32::MIN + 1]
    );
    // memory[memory[2] - 1], a store with a computed address, += and ++.
    assert_eq!(
        run(&[0x28, 5, 0x28, 9, 0x82, 0, 4, 7, 0x81, 0, 0]).unwrap(),
        [7]
    );
    assert!(
        run(&[0x28, 9, 0x82, 0, 3, 2, 0x81, 0, 0x14, 1, 0x85, 0, 0])
            .unwrap()
            .is_empty()
    );
    run(&[0x28, 9, 0x83, 0, 0x17, 1, 0x86, 0, 0]).unwrap();
    run(&[0x28, 9, 0x80, 0, 0x20, 1, 0]).unwrap();
    assert_eq!(
        run(&[0x81, 0, 2, 1, 0x80, 0, 0]).unwrap(),
        [i32::MAX],
        "division by zero"
    );
    // The number 12 bytes into block 2, and all bits turned.
    let entry = [0x2a, 1, 0x2b, 2, 0x82, 0, 0x8c, 0, 0];
    assert_eq!(run(&entry).unwrap(), [213]);
    assert_eq!(run(&[0x0b, 1, 0x85, 0, 0]).unwrap(), [-6]);
    // The same entry in the script of slot 1, and number 5 of thread 1.
    let far = [0x2a, 1, 0x2c, 2, 0x81, 0, 0x82, 0, 0x8c, 0, 0];
    assert_eq!(run(&far).unwrap(), [1213]);
    // Buttons pressed, buttons held, the pointer and zero come from the host.
    assert_eq!(
        run(&[0x2f, 1, 0x30, 1, 0x31, 1, 0x32, 1, 0]).unwrap(),
        [470, 480, 490, 500]
    );
    let unknown = [0x34, 1, 0];
    assert!(run(&unknown).is_err(), "unknown operator");
    assert!(run(&[0x03, 1, 0x80, 0, 0]).is_err(), "missing operand");
    assert_eq!(cells.0, [1, 7, 2, 11]);
}

#[test]
fn saves_keep_the_random_sequence() {
    let random = [0xfe, 0x28, 9, 0x80, 0, 0x14, 1, 0x33, 5, 0xa3, 0xe8, 0, 0];
    let files = files(&[("op00", script(&[[&random[..], &[0, 6]].concat()], &[], &[]))]);
    for seed in 1..9 {
        let mut machine = Machine::new(&EVER17, &files, seed).unwrap();
        assert_eq!(machine.run(&files, 10).unwrap(), Stop::End);
        let saved = machine.save();
        machine.load(&saved, &files).unwrap();
        assert!(machine.save() == saved, "seed {seed}");
    }
}

#[test]
fn script_container_and_text() {
    let data = script(
        &[vec![0, 6], vec![1, 2, 3]],
        &[vec![2], vec![]],
        &["BG01", "CH02"],
    );
    let parsed = Script::parse(data.clone()).unwrap();
    assert_eq!((parsed.event_count(), parsed.talk_count()), (2, 2));
    assert_eq!(
        (parsed.event(1).unwrap(), parsed.talk(0).unwrap()),
        (&[1, 2, 3][..], &[2][..])
    );
    assert_eq!(parsed.file(1).unwrap(), "CH02");
    assert!(parsed.file(2).is_err());
    assert!(Script::parse(data[..20].to_vec()).is_err());
    assert_eq!(
        text::decode(b"\x82\xa0\x87\x4aA", Encoding::English),
        "あöA"
    );
    // The second byte of a character may look like the start of a special one.
    assert_eq!(text::decode(b"\x83\x87\x4a", Encoding::English), "ョJ");
    assert_eq!(
        text::decode(b"A\x87\x53B", Encoding::Japanese),
        "A\u{3000}B"
    );
    assert_eq!(
        text::decode(b"\xc4\xe3\xa2\xd8\xba\xc3", Encoding::Simplified),
        "你\u{3000}好"
    );
    assert_eq!(text::decode(b"\xa7\x41", Encoding::Traditional), "你");
}

fn ever17() -> Files {
    let first = [
        cat(&[
            &[0x10, 0x0c],
            &file(0),
            &n(6),
            &n(1), // background, faded in
            &[0x10, 0x0f],
            &n(1),
            &file(1),
            &[0xa1, 0x40, 0, 0],
            &n(3), // character at 320, faded in
            &[0x10, 0x03],
            &n(5),
            &[0xa0, 100, 0, 0],
            &[0x10, 0x05],
            b"SE01\0",
            &n(1),
            &[0xa0, 50, 0, 0],
            &set(10, 1),
            &[0xff, 0, 0],
            &[0x10, 0x1a],
            &mem(10),
            &n(3), // stored at memory[10] = 1
            &[0x00, 0x26],
            &mem(1),
            &[0x00, 0x27],
            &n(2),
            &[2, 0],
            &[0x00, 0x06],
        ]),
        vec![0x00, 0x06],
        cat(&[&[0x00, 0x0b, 4, 0], &[0x00, 0x08], &n(1), &[3, 0]]),
        vec![1, 0, 5, 0],
        cat(&[&set(20, 6), &[0x00, 0x0e]]),
        cat(&[&[0x10, 0x01], b"OP01\0"]),
    ];
    let talk = cat(&[
        &[0x05, 0x80, 0, 0, 0x0d],
        b"V001\0",
        b"First",
        &[1],
        b"line",
        &[2, 3],
        b"Second page",
        &[2, 3],
        &[0x0b, 0, 3, 0],
        &[0x0b, 1],
        b"One",
        &[1],
        &[0x0b, 2],
        &mem(11),
        b"Hidden",
        &[1],
        &[0x0b, 2],
        &mem(10),
        b"Three",
        &[1],
    ]);
    let second = cat(&[
        &[0x10, 0x1e],
        &n(6),
        &[0x10, 0x39],
        b"OPMOV\0",
        &[0x10, 0x29],
        &[0x00, 0x06],
    ]);
    files(&[
        ("op00", script(&first, &[talk], &["BG01", "CH01"])),
        ("op01", script(&[second], &[], &[])),
    ])
}

#[test]
fn ever17_script_runs_to_the_end() {
    let files = ever17();
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    let next = |machine: &mut Machine| machine.run(&files, 1000).unwrap();
    assert_eq!(next(&mut machine), FADE);
    assert_eq!(next(&mut machine), FADE);
    let scene = machine.scene();
    assert_eq!(
        scene.background,
        Background::Image {
            file: "BG01".into(),
            view: None
        }
    );
    assert_eq!(
        (
            scene.characters[&1].file.as_str(),
            scene.characters[&1].position
        ),
        ("CH01", 320)
    );

    assert_eq!(next(&mut machine), Stop::Text);
    assert_eq!(machine.scene().page.text, "First\nline");
    let events = [
        Event::Music {
            track: 5,
            volume: 100,
        },
        Event::Sound {
            name: "SE01".into(),
            volume: 50,
            looping: false,
        },
        Event::Voice("V001".into()),
    ];
    assert_eq!(machine.take_events(), events);
    let saved = machine.save();
    assert_eq!(next(&mut machine), Stop::Text);
    assert_eq!(machine.scene().page.text, "Second page");

    assert_eq!(next(&mut machine), Stop::Choice);
    let shown: Vec<_> = machine
        .choice()
        .unwrap()
        .options
        .iter()
        .map(|option| option.1)
        .collect();
    assert_eq!(shown, [true, false, true]);
    assert!(
        machine.choose(1).is_err(),
        "hidden options cannot be chosen"
    );
    let at_choice = machine.save();
    machine.choose(2).unwrap();
    assert_eq!(next(&mut machine), Stop::Delay(6));
    assert_eq!(
        (machine.memory()[1], machine.memory()[20]),
        (2, 6),
        "answer and subroutine"
    );
    assert_eq!(next(&mut machine), Stop::Movie("OPMOV".into()));

    assert_eq!(next(&mut machine), Stop::End);
    assert!(machine.left_out.is_empty());

    machine.load(&at_choice, &files).unwrap();
    machine.choose(0).unwrap();
    assert_eq!(next(&mut machine), Stop::End, "the other branch");
    machine.load(&saved, &files).unwrap();
    assert_eq!(
        (machine.scene().page.text.as_str(), machine.save() == saved),
        ("First\nline", true)
    );
    assert!(machine.load(&saved[..saved.len() - 1], &files).is_err());
    assert_eq!(
        machine.scene().page.text,
        "First\nline",
        "a bad save changes nothing"
    );
}

#[test]
fn never7_script_calls_and_returns() {
    let main = cat(&[
        &[0x10, 0x05],
        &n(0),
        b"SUB\0",
        &[0x10, 0x0c],
        &file(0),
        &n(1),
        &n(0),
        &n(0),
        &[0x10, 0x0e],
        &n(0),
        &n(2),
        &[0x10, 0x11],
        &n(1),
        &file(0),
        &n(1),
        &n(0),
        &[0x10, 0x0b],
        b"V7\0",
        &[0xff, 0, 0],
        &[0x10, 0x03],
        &n(3),
        &[0x00, 0x06],
    ]);
    let talk = cat(&[
        b"Hi",
        &[4, 0x80, 0, 0],
        b" there",
        &[2, 0x0b, 0],
        b"A",
        &[0x0b, 1],
        b"B",
        &[0],
    ]);
    let sub = cat(&[&set(5, 9), &[0x00, 0x0e]]);
    let files = files(&[
        ("op", script(&[main], &[talk], &["BG"])),
        ("sub", script(&[sub], &[], &[])),
    ]);
    let mut machine = Machine::new(&NEVER7, &files, 1).unwrap();
    let next = |machine: &mut Machine| machine.run(&files, 1000).unwrap();
    assert_eq!(next(&mut machine), FADE);
    assert_eq!(machine.memory()[5], 9);
    assert_eq!(
        next(&mut machine),
        Stop::Pan {
            from: Some([0, 300, 800, 600]),
            ticks: 6
        }
    );
    assert_eq!(next(&mut machine), FADE);
    assert_eq!(next(&mut machine), Stop::Pause(0));
    assert_eq!(next(&mut machine), Stop::Text);
    assert_eq!(machine.scene().page.text, "Hi there");
    assert_eq!(machine.scene().page.voice.as_deref(), Some("V7"));
    assert_eq!(next(&mut machine), Stop::Choice);
    machine.choose(1).unwrap();
    assert_eq!(next(&mut machine), Stop::End);
    assert_eq!(machine.memory()[3], 1);
}

#[test]
fn listing_marks_what_it_cannot_decode() {
    let good = Script::parse(ever17().0["op00"].clone()).unwrap();
    let (text, failed) = code::listing(&good, &EVER17, Encoding::English);
    assert_eq!(failed, 0, "{text}");
    assert!(
        !text.contains("block 3\n"),
        "the jump table is data: {text}"
    );
    let bad = Script::parse(script(&[vec![0x10, 0xee]], &[vec![0x13]], &[])).unwrap();
    assert_eq!(code::listing(&bad, &EVER17, Encoding::English).1, 2);
}

#[derive(Clone, Default)]
struct Disk(Arc<Mutex<HashMap<String, Vec<u8>>>>);

impl Store for Disk {
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().get(name).cloned())
    }
    fn write(&self, name: &str, data: &[u8]) -> Result<()> {
        self.0.lock().unwrap().insert(name.into(), data.into());
        Ok(())
    }
}

fn texts(player: &Player<Files>) -> Vec<String> {
    let draws = player.layers().into_iter().flat_map(|layer| layer.draws);
    draws
        .filter_map(|draw| match draw {
            Draw::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn player_goes_from_title_to_text_save_and_choice() {
    let disk = Disk::default();
    let open = || Player::new(&EVER17, ever17(), Box::new(disk.clone()), 7).unwrap();
    let mut player = open();
    assert_eq!(player.screen(), Screen::Title);
    player.update(0, &[Input::Confirm]).unwrap();
    // Fading in the background, then the character: 40 of 200 is the left edge.
    let layers = player.layers();
    assert_eq!((layers.len(), layers[0].opacity), (2, 1.0));
    assert_eq!(layers[1].opacity, 0.0);
    player.update(100, &[]).unwrap();
    player.update(150, &[]).unwrap();
    assert_eq!(player.layers()[1].opacity, 0.5);
    let uploaded = |_: &Asset| Ok(("image".into(), [800, 600]));
    // The new picture is put together before it is blended.
    let (value, count) =
        layers::operations(&player.layers(), 100, 0, "font", 20.0, &uploaded).unwrap();
    let blended = &value["layers"][2]["layer"];
    assert_eq!((count, blended["opacity"].as_u64()), (3, Some(127)));
    assert_eq!(blended["paint"]["kind"], "snapshot");
    assert_eq!(blended["paint"]["layers"].as_array().unwrap().len(), 3);
    let Draw::Image { target, .. } = &player.layers()[1].draws[1] else {
        panic!("character")
    };
    assert_eq!(*target, [160.0, 400.0, 100.0, 200.0]);
    player.update(200, &[]).unwrap();
    assert!(player.take_requests().contains(&Request::Voice {
        name: "V001".into(),
        gain: 1.0
    }));
    let (value, count) =
        layers::operations(&player.layers(), 100, 9, "font", 20.0, &uploaded).unwrap();
    // A group with two images, then one with the text box and its empty lines.
    let operations = value["layers"].as_array().unwrap();
    assert_eq!((count, operations.len()), (7, 9), "{value:#}");
    assert_eq!(
        operations[1]["layer"]["uv"],
        serde_json::json!([0.0, 0.0, 1.0, 1.0])
    );
    assert_eq!(operations[2]["layer"]["parent"], 100);
    assert_eq!(
        operations[8],
        serde_json::json!({"op": "remove", "id": 107})
    );
    // 40 characters a second.
    player.update(350, &[]).unwrap();
    assert_eq!(texts(&player), ["First", ""]);
    player.update(350, &[Input::Confirm]).unwrap();
    assert_eq!(texts(&player), ["First", "line"]);

    // Menu, save, first slot.
    player
        .update(
            400,
            &[Input::Cancel, Input::Down, Input::Confirm, Input::Confirm],
        )
        .unwrap();
    assert_eq!(player.screen(), Screen::Save);
    assert!(texts(&player).contains(&"01 First".to_owned()));
    player
        .update(400, &[Input::Cancel, Input::Cancel, Input::Confirm])
        .unwrap();
    player.update(2000, &[]).unwrap();
    assert_eq!(texts(&player), ["Second page"]);
    // Automatic mode goes on by itself.
    player.update(2000, &[Input::Auto]).unwrap();
    player.update(4000, &[]).unwrap();
    assert!(
        texts(&player).ends_with(&["One".into(), "Three".into()]),
        "{:?}",
        texts(&player)
    );

    // A new session loads the slot and only skips what was read.
    let mut player = open();
    player
        .update(0, &[Input::Down, Input::Confirm, Input::Confirm])
        .unwrap();
    assert_eq!(texts(&player), ["First", "line"]);
    assert!(player.take_requests().contains(&Request::Music {
        track: 5,
        gain: 1.0
    }));
    player.update(10, &[Input::Skip]).unwrap();
    player.update(5000, &[]).unwrap();
    assert!(!player.skip);
    assert_eq!(texts(&player), ["Second page"]);
    player.update(5000, &[Input::Log]).unwrap();
    assert_eq!(player.screen(), Screen::Log(0));
    player
        .update(5000, &[Input::Cancel, Input::Confirm])
        .unwrap();
    player.update(5000, &[Input::Down, Input::Confirm]).unwrap();
    player.update(5100, &[]).unwrap();
    assert!(
        player
            .take_requests()
            .contains(&Request::Movie("OPMOV".into()))
    );
    player.movie_done();
    player.update(5200, &[]).unwrap();
    assert!(player.machine.left_out.is_empty());
}

#[test]
fn text_wraps_on_the_grid() {
    assert_eq!(wrap("あいう", 4), ["あい", "う"]);
    assert_eq!(wrap("one two three", 8), ["one two ", "three"]);
    assert_eq!(wrap("a\n\nb", 8), ["a", "", "b"]);
    assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
}

#[test]
fn flags_and_thread_variables_are_kept_and_saved() {
    let event = cat(&[
        &[0xfe, 0x29, 9, 0x85, 0, 0x14, 1, 0x81, 0, 0], // flag 5 = 1
        &[0xfe, 0x2d, 9, 0x82, 0, 0x14, 1, 0x89, 0, 0], // thread 2 = 9
        &[0x00, 0x0a, 1, 0x29, 9, 0x85, 0, 0, 1, 0],    // if flag 5, to block 1
        &[0x00, 0x06],
    ]);
    // Variable 3 = thread 2, then wait.
    let set = vec![
        0xfe, 0x28, 9, 0x83, 0, 0x14, 1, 0x2d, 5, 0x82, 0, 0, 0x10, 0x1e, 0x81, 0, 0,
    ];
    let unknown = vec![0xfe, 0x28, 9, 0x83, 0, 0x14, 1, 0x2d, 5, 0x83, 0, 0];
    let files = files(&[("op00", script(&[event, set, unknown], &[], &[]))]);
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    assert_eq!(machine.run(&files, 10).unwrap(), Stop::Delay(1));
    assert_eq!(machine.memory()[3], 9);
    let saved = machine.save();
    machine.load(&saved, &files).unwrap();
    assert!(machine.save() == saved);
    assert!(machine.run(&files, 10).is_err(), "unknown thread variable");
}

/// The operands of a layout, in order.
fn operands(layout: &str) -> Vec<u8> {
    layout
        .bytes()
        .filter(|kind| !matches!(kind, b'z' | b'.'))
        .collect()
}

#[test]
fn profile_tables_are_consistent() {
    for profile in PROFILES {
        let mut seen = std::collections::BTreeSet::new();
        for (code, layout, op) in profile.instructions.iter().copied().flatten().copied() {
            assert!(
                seen.insert(code),
                "{} {code:04x} is there twice",
                profile.name
            );
            let kinds = operands(layout);
            let is = |at: usize, wanted: &str| {
                let kind = kinds.get(at).copied().unwrap_or(b'?');
                assert!(
                    wanted.as_bytes().contains(&kind),
                    "{} {code:04x} operand {at}",
                    profile.name
                );
            };
            let view = |view: View| match view {
                View::Rect(at) => (at..at + 4).for_each(|at| is(at, "a")),
                View::Step(at) => is(at, "a"),
                View::Whole | View::Top => {}
            };
            match op {
                Some(Op::Jump(at) | Op::Call(at)) => is(at, "e"),
                Some(Op::JumpTable { index, table }) => (is(index, "a"), is(table, "d")).0,
                Some(Op::JumpIf {
                    wanted,
                    value,
                    target,
                }) => {
                    is(wanted, "b");
                    is(value, "a");
                    is(target, "e");
                }
                Some(Op::Thread {
                    group,
                    slot,
                    target,
                }) => {
                    is(group, "ab");
                    is(slot, "ab");
                    is(target, "e");
                }
                Some(Op::Group { group, action }) => (is(group, "ab"), is(action, "ab")).0,
                Some(Op::Loop { target, count }) => (is(target, "w"), is(count, "aw")).0,
                Some(Op::SetFlag(at) | Op::ClearFlag(at)) => is(at, "aw"),
                Some(Op::FlagJump {
                    wanted,
                    flag,
                    target,
                }) => {
                    is(wanted, "b");
                    is(flag, "aw");
                    is(target, "e");
                }
                Some(Op::FlagWait { value, flag }) => (is(value, "b"), is(flag, "aw")).0,
                Some(Op::KeyJump { buttons, target }) => (is(buttons, "al"), is(target, "e")).0,
                Some(Op::Own { index, value }) => (is(index, "ab"), is(value, "al")).0,
                Some(Op::Case { value, target }) => (is(value, "a"), is(target, "e")).0,
                Some(Op::Talk(at)) => is(at, "w"),
                Some(
                    Op::Script(at)
                    | Op::CallScript(at)
                    | Op::Movie(at)
                    | Op::Chapter(at)
                    | Op::Voice(at),
                ) => is(at, "s"),
                Some(Op::Sound { name, channel }) => {
                    is(name, "s");
                    channel.into_iter().for_each(|at| {
                        is(at, "a");
                        is(at + 1, "a");
                    });
                }
                Some(Op::Music { track, volume }) => (is(track, "a"), is(volume, "a")).0,
                Some(Op::Load { slot, name }) => (is(slot, "a"), is(name, "d")).0,
                Some(Op::FarJump { slot, target } | Op::FarCall { slot, target }) => {
                    (is(slot, "ab"), is(target, "w")).0
                }
                Some(Op::Order(at)) => (at..at + 3).for_each(|at| is(at, "a")),
                Some(Op::ChoiceResult { address, id }) => {
                    is(address, "a");
                    id.into_iter().for_each(|id| is(id, "a"));
                }
                Some(Op::Image {
                    file,
                    view: part,
                    transition,
                    ..
                }) => {
                    is(file, "f");
                    view(part);
                    transition.into_iter().for_each(|at| is(at, "a"));
                }
                Some(Op::Pan {
                    view: part, ticks, ..
                }) => (view(part), is(ticks, "a")).0,
                Some(Op::Characters { list, transition }) => {
                    transition.into_iter().for_each(|at| is(at, "a"));
                    for character in list {
                        is(character.file, "f");
                        is(character.position, "a");
                        if let Slot::Operand(at) = character.slot {
                            is(at, "a");
                        }
                    }
                }
                Some(Op::Wallpaper(at)) => is(at, "f"),
                Some(Op::Clock(hour, minute)) => (is(hour, "a"), is(minute, "a")).0,
                Some(
                    Op::Switch(at)
                    | Op::Store(at)
                    | Op::Effect(at)
                    | Op::EffectStop(at)
                    | Op::Perspective(at)
                    | Op::Section(at)
                    | Op::TransitionTime(at),
                ) => is(at, "a"),
                Some(Op::Delay(at)) => is(at, "aw"),
                Some(Op::Fill { color, transition }) => (is(color, "a"), is(transition, "a")).0,
                Some(Op::RemoveCharacter { slot, transition }) => {
                    is(slot, "a");
                    transition.into_iter().for_each(|at| is(at, "a"));
                }
                Some(Op::RemoveCharacters { slots, transition }) => {
                    let all = slots.into_iter().chain(transition);
                    all.for_each(|at| is(at, "a"));
                }
                Some(
                    Op::End
                    | Op::Exit
                    | Op::Yield
                    | Op::MovieDone
                    | Op::FlagOn(_)
                    | Op::Mark
                    | Op::Handle
                    | Op::System(_)
                    | Op::Return
                    | Op::HideBox
                    | Op::ClockVariables(..)
                    | Op::MusicStop
                    | Op::SoundStop,
                )
                | None => {}
            }
        }
        for code in profile.unconfirmed.iter().copied().flatten() {
            assert!(
                profile
                    .instruction(*code)
                    .is_some_and(|row| row.1.is_some())
            );
        }
        // Every effect with a look of its own is ended by some group.
        let ended = |number: i32| {
            profile.groups.iter().any(|group| match group.1 {
                Stops::All => true,
                Stops::Only(members) => members.contains(&number),
            })
        };
        let lasting = profile
            .effects
            .iter()
            .filter(|row| row.1.length().is_none());
        for (number, _) in lasting.filter(|_| !profile.groups.is_empty()) {
            assert!(ended(*number), "{} effect {number}", profile.name);
        }
        assert!(
            profile
                .kept
                .iter()
                .all(|at| (0..MEMORY as i32).contains(at))
        );
    }
    // *Never7* borrows lengths, never meanings, and nothing of group 00.
    assert_eq!(NEVER7.instruction(0x1041), Some(("aaaaa", None)));
    assert_eq!(NEVER7.instruction(0x0026), None);
}

#[test]
fn another_game_only_needs_a_profile() {
    static GAME: Profile = Profile {
        name: "Test",
        start: "main",
        instructions: &[&[
            (0x0006, ".", Some(Op::End)),
            (
                0x1070,
                "sb",
                Some(Op::Sound {
                    name: 0,
                    channel: None,
                }),
            ),
            (0xff00, "w", Some(Op::Talk(0))),
        ]],
        archives: Archives {
            scripts: "script.dat",
            backgrounds: "bg.dat",
            characters: "chara.dat",
            voices: "voice.dat",
            sounds: "se.dat",
            music: "bgm.dat",
            system: "system.dat",
        },
        unconfirmed: &[],
        borrowed: &[],
        program: &[],
        tokens: &[(0x02, TokenKind::Wait)],
        colors: &[],
        tints: &[],
        transitions: &[],
        effects: &[],
        groups: &[],
        track_prefix: None,
        loop_ending: None,
        movies: None,
        kept: &[],
        placement: Placement::Centre {
            first: 400.0,
            step: 200.0,
        },
        endings: &[],
    };
    let event = cat(&[&[0x10, 0x70], b"BELL\0", &[1], &[0xff, 0, 0], &[0, 6]]);
    let files = files(&[("main", script(&[event], &[b"Hello\x02".to_vec()], &[]))]);
    let mut machine = Machine::new(&GAME, &files, 1).unwrap();
    assert_eq!(machine.run(&files, 10).unwrap(), Stop::Text);
    let bell = Event::Sound {
        name: "BELL".into(),
        volume: 100,
        looping: false,
    };
    assert_eq!(machine.take_events(), [bell]);
    assert_eq!(machine.scene().page.text, "Hello");
}

#[test]
fn unknown_looks_stop_or_are_counted() {
    let never7 = cat(&[
        &[0x10, 0x10],
        &file(0),
        &n(9),
        &n(0),
        &[0x10, 0x01],
        &m(99),
        &[0, 6],
    ]);
    let files = files(&[("op", script(&[never7], &[], &["BG"]))]);
    let mut machine = Machine::new(&NEVER7, &files, 1).unwrap();
    let error = format!("{:#}", machine.run(&files, 10).unwrap_err());
    assert!(error.contains("transition 9"), "{error}");
    machine.lenient = true;
    assert_eq!(machine.run(&files, 10).unwrap(), FADE);
    assert_eq!(machine.run(&files, 10).unwrap(), Stop::End);
    assert_eq!(machine.left_out.len(), 2);
}

#[test]
fn bars_turn_from_the_old_picture_to_the_new_one() {
    let old = [Draw::Fill {
        rect: [0.0, 0.0, 800.0, 600.0],
        color: [1, 1, 1, 255],
    }];
    let new = vec![Draw::Image {
        asset: Asset::Background("BG".into()),
        source: [0.0, 0.0, 1600.0, 1200.0],
        target: [0.0, 0.0, 800.0, 600.0],
    }];
    let blend = |reverse, part| {
        let transition = Transition::Bars { reverse };
        effects::blend(transition, &old, new.clone(), part)
            .remove(0)
            .draws
            .split_off(1)
    };
    let is_new = |draws: &[Draw]| {
        draws
            .iter()
            .map(|d| matches!(d, Draw::Image { .. }))
            .collect::<Vec<_>>()
    };
    assert_eq!(is_new(&blend(false, 0.0)), [false; 16]);
    let end = blend(false, 1.0);
    assert_eq!(is_new(&end), [true; 16]);
    let Draw::Image { source, target, .. } = &end[3] else {
        panic!("image")
    };
    assert_eq!(*source, [300.0, 0.0, 100.0, 1200.0]);
    assert!((target[0] - 150.0).abs() < 0.01 && (target[2] - 50.0).abs() < 0.01);
    // Halfway, the turn has passed one side of the screen only.
    let (forward, back) = (is_new(&blend(false, 0.5)), is_new(&blend(true, 0.5)));
    assert_eq!(
        (forward[0], forward[15], back[0], back[15]),
        (true, false, false, true)
    );
}

#[test]
fn effects_reach_the_layers() {
    let event = cat(&[
        &[0x10, 0x0c],
        &file(0),
        &n(6),
        &n(1),
        &[0x10, 0x20, 0xa0, 27, 0, 0],
        &[0x10, 0x1e],
        &n(1), // rays
        &[0x10, 0x20],
        &n(4),
        &[0x10, 0x1e],
        &n(1), // strong shake
        &[0x10, 0x21],
        &n(7), // stops the rays
        &[0x10, 0x1e],
        &n(15),
        &[0, 6],
    ]);
    let files = files(&[("op00", script(&[event], &[], &["BG"]))]);
    let mut player = Player::new(&EVER17, files, Box::new(Disk::default()), 7).unwrap();
    player.update(0, &[Input::Confirm]).unwrap();
    player.update(100, &[]).unwrap();
    let uses = |layers: &[Layer], wanted: &Asset| {
        let mut draws = layers.iter().flat_map(|layer| &layer.draws);
        draws.any(|draw| matches!(draw, Draw::Image { asset, .. } if asset == wanted))
    };
    let rays = Asset::Effect(Effect::Rays);
    assert!(uses(&player.layers(), &rays) && player.image(&rays).is_some());
    let top = |player: &Player<Files>| match &player.layers()[0].draws[0] {
        Draw::Image { target, .. } => target[1],
        draw => panic!("{draw:?}"),
    };
    // A shake runs along with them; stopping the rays leaves it alone.
    player.update(120, &[]).unwrap();
    assert!(top(&player) != 0.0 && uses(&player.layers(), &rays));
    player.update(140, &[]).unwrap();
    assert!(top(&player) != 0.0 && !uses(&player.layers(), &rays));
}

/// Every effect draws or moves something, and its image has the right size.
#[test]
fn every_effect_has_a_look() {
    for (number, effect) in PROFILES.iter().flat_map(|profile| profile.effects) {
        if matches!(effect, Effect::Map | Effect::MapRoute) {
            continue;
        } // System sprites, tested separately.
        let image = effects::texture(*effect);
        assert_eq!(image.rgba.len(), (image.width * image.height * 4) as usize);
        if effect.has_texture() {
            let mut alpha = image.rgba.chunks(4).map(|pixel| pixel[3]);
            assert!(alpha.any(|alpha| alpha > 100), "{number} is invisible");
        }
        let moves = effects::shake(*effect, 10) != [0.0; 2];
        let layer = effects::overlay(*effect, 10, 2);
        assert!(moves || layer.is_some(), "{number}");
        assert!(layer.is_none_or(|layer| (0.0..=1.0).contains(&layer.opacity)));
    }
}

#[test]
fn pages_go_on_after_a_wait_and_end_with_their_own_token() {
    let talk = cat(&[
        b"One",
        &[4, 0x86, 0, 0],
        b" two",
        &[2],
        b" three",
        &[2, 3],
        b"Four",
        &[2],
    ]);
    let event = cat(&[&[0x10, 0x19, 0xff, 0, 0], &[0, 6]]);
    let files = files(&[("op00", script(&[event], &[talk], &[]))]);
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    let mut stops = Vec::new();
    while machine.run(&files, 100).unwrap() != Stop::End {
        let before = machine.shown_before();
        stops.push((before, machine.scene().page.text.clone()));
        let saved = machine.save();
        machine.load(&saved, &files).unwrap();
        assert!(machine.save() == saved);
    }
    let expected = [
        (0, "One"),
        (3, "One two"),
        (7, "One two three"),
        (0, "Four"),
    ];
    assert_eq!(stops, expected.map(|(at, text)| (at, text.to_owned())));

    // In the player the pause goes on by itself: 3 characters, 100 ms, 4 characters.
    let mut player = Player::new(&EVER17, files, Box::new(Disk::default()), 7).unwrap();
    player.update(0, &[Input::Confirm]).unwrap();
    player.update(100, &[]).unwrap();
    assert_eq!(texts(&player), ["One"]);
    player.update(174, &[]).unwrap();
    player.update(175, &[]).unwrap();
    player.update(230, &[]).unwrap();
    assert_eq!(
        texts(&player),
        ["One t"],
        "goes on, two of the new characters"
    );
    player.update(5000, &[]).unwrap();
    assert_eq!(texts(&player), ["One two"]);
}

#[test]
fn pictures_follow_the_modes_of_ever17() {
    let show = |slot: u8, file_index: u16| {
        cat(&[&[0x10, 0x0f], &n(slot), &file(file_index), &m(320), &n(0)])
    };
    let event = cat(&[
        &[0x10, 0x24],
        &m(77),
        &[0x10, 0x0c],
        &file(0),
        &n(0),
        &n(1),
        &show(1, 1),
        &show(2, 1),
        &show(4, 1),
        &[0x10, 0x14],
        &n(1),
        &n(2),
        &n(0), // slot 2 in front, then 4, then 1
        &[0x10, 0x45],
        &n(12),
        &n(0),
        &[0x10, 0x13],
        &n(5),
        &n(3), // slots 1 and 4 go, in 12 ticks
        &[0x10, 0x40],
        &file(0),
        &n(0),
        &n(1),
        &n(0),
        &n(0),
        &m(400),
        &m(300), // part of an image, behind the character
        &[0x10, 0x0d],
        &n(1),
        &n(6),
        &n(1),
        &[0x10, 0x41],
        &n(0),
        &n(0),
        &m(800),
        &m(600),
        &n(9),
        &[0x00, 0x05],
        &n(3),
        &[0, 6],
    ]);
    let files = files(&[("op00", script(&[event], &[], &["BG", "CH"]))]);
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    let cut = Stop::Scene {
        transition: Transition::Cut,
        ticks: None,
    };
    let mut next = || {
        let stop = machine.run(&files, 100).unwrap();
        (stop, machine.scene().clone())
    };
    let (stop, scene) = next();
    assert_eq!((stop, scene.section), (cut.clone(), 77));
    for _ in 0..3 {
        assert_eq!(next().0, cut);
    }
    let (stop, scene) = next();
    let slow = Stop::Scene {
        transition: Transition::Fade,
        ticks: Some(12),
    };
    assert_eq!((stop, scene.order), (slow, vec![2, 4, 1]));
    assert_eq!(scene.characters.keys().copied().collect::<Vec<_>>(), [2]);
    assert_eq!(next().1.characters.len(), 1, "the image keeps characters");
    let (stop, scene) = next();
    assert_eq!((stop, scene.background), (FADE, Background::Fill(1)));
    assert!(scene.characters.is_empty() && scene.order.is_empty());
    assert_eq!(next().0, Stop::Delay(9), "there is no image to move");
    assert_eq!(next().0, Stop::Delay(3));
    assert_eq!(next().0, Stop::End);
}

#[test]
fn effect_groups_and_repeating_sounds() {
    let on = |number: u16| cat(&[&[0x10, 0x20], &m(number)]);
    let sound = |name: &[u8], channel: u8| cat(&[&[0x10, 0x05], name, &[0], &n(channel), &m(80)]);
    let event = cat(&[
        &on(32),
        &on(41),
        &on(46), // the flash ends by itself
        &sound(b"rainL", 0),
        &sound(b"bell", 0),
        &sound(b"callL", 1),
        &[0x10, 0x21],
        &n(13),
        &[0, 5],
        &n(1),
        &[0x10, 0x21],
        &n(0),
        &[0x10, 0x06],
        &[0x10, 0x21],
        &n(11),
        &[0, 6],
    ]);
    let files = files(&[("op00", script(&[event], &[], &[]))]);
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::Delay(1));
    let scene = machine.scene();
    assert_eq!(scene.effects, [41]);
    assert_eq!(scene.ambience, Some(("rainL".into(), 80)));
    let looping: Vec<_> = machine
        .take_events()
        .into_iter()
        .filter_map(|event| match event {
            Event::Sound { looping, .. } => Some(looping),
            _ => None,
        })
        .collect();
    assert_eq!(looping, [true, false, false]);
    let saved = machine.save();
    machine.load(&saved, &files).unwrap();
    assert!(machine.save() == saved);
    assert!(matches!(
        machine.take_events()[..],
        [
            Event::EffectStop,
            Event::Effect(41),
            Event::MusicStop,
            Event::Sound { looping: true, .. }
        ]
    ));
    // Group 0 ends other effects than snow, and group 11 only the shakes.
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::End);
    assert_eq!(machine.scene().effects, [41]);
    assert!(machine.scene().ambience.is_none());
}

#[test]
fn endings_are_remembered_for_the_next_playthrough() {
    let event = cat(&[
        &[0x00, 0x0a, 1],
        &mem(1039),
        &[1, 0],
        &set(1039, 1),
        &set(1038, 1),
        &[0, 6],
    ]);
    let again = cat(&[&[0x10, 0x1e], &n(2), &[0, 6]]);
    let files = files(&[("op00", script(&[event, again], &[], &[]))]);
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    let start = machine.save();
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::End);
    let progress = Progress::load(&machine.progress.save()).unwrap();
    assert_eq!(progress, machine.progress);
    assert_eq!(progress.kept.into_iter().collect::<Vec<_>>(), [(1039, 1)]);
    // Neither an older save nor a new game takes it back.
    machine.load(&start, &files).unwrap();
    assert_eq!(machine.memory()[1038..1040], [0, 1]);
    let mut second = Machine::new(&EVER17, &files, 1).unwrap();
    second.set_progress(machine.progress.clone());
    assert_eq!(second.run(&files, 100).unwrap(), Stop::Delay(2));
}

#[test]
fn jumps_between_scripts_follow_the_program() {
    let main = cat(&[
        &[0x00, 0x04, 0],
        &n(3),
        &[1, 0], // slot 3 = the name in block 1
        &[0x00, 0x0d],
        &n(3),
        &[1, 0], // call its block 1
        &[0x00, 0x0c],
        &n(3),
        &[0, 0], // go to its block 0
    ]);
    let other = [
        cat(&[&[0x10, 0x1e], &n(2), &[0, 6]]),
        cat(&[&[0x10, 0x1e], &n(1), &[0, 0x0e]]),
    ];
    let files = files(&[
        ("op00", script(&[main, b"SYSTEM\0".to_vec()], &[], &[])),
        ("system", script(&other, &[], &[])),
    ]);
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::Delay(1));
    let saved = machine.save();
    machine.load(&saved, &files).unwrap();
    assert!(machine.save() == saved);
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::Delay(2));
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::End);
    assert!(machine.left_out.is_empty());
}

#[test]
fn survey_names_what_is_not_understood_without_text() {
    let event = cat(&[
        &[0x10, 0x18],
        &[0x10, 0x41],
        &n(2),
        &n(1),
        &n(1),
        &n(1),
        &n(1),
        &[0x10, 0x01],
        &n(4),
        &[0, 6],
    ]);
    let data = script(
        &[event, vec![0x10, 0xee, 1]],
        &[b"Secret\x02".to_vec()],
        &[],
    );
    let mut survey = code::Survey::default();
    survey.add("op00", &Script::parse(data).unwrap(), &NEVER7);
    let text = survey.to_string();
    let expected = "1041: 1 uses in 1 scripts\n  op00: 1018 ([2] [1] [1] [1] [1]) 1001\n";
    assert!(text.contains(expected), "{text}");
    assert!(text.contains("1001: 1 kinds\n  1 x [4]"), "{text}");
    assert!(text.contains("not decoded: 1") && text.contains("[10, ee, 01]"));
    assert!(!text.contains("Secret"));
}

/// Two threads of `system`, started from `op00`.
fn threads() -> Files {
    let main = cat(&[
        &[0x00, 0x04, 0],
        &n(1),
        &[1, 0], // slot 1 = system
        &[0x00, 0x01],
        &n(2),
        &n(1),
        &[0, 0], // group 2 runs block 0 of slot 1
        &[0x00, 0x11, 0],
        &n(4), // waits while flag 4 is off
        &[0x00, 0x10, 1],
        &n(4),
        &[2, 0], // flag 4 is on: block 2
        &[0x00, 0x06],
    ]);
    let after = cat(&[
        &[0x00, 0x19],
        &n(2),
        &n(0), // ends group 2
        &[0x10, 0x1e],
        &n(5),
        &[0x00, 0x06],
    ]);
    let counting = cat(&[
        &[0xfe, 0x28, 9, 0x89, 0, 0x20, 1, 0], // variable 9 ++
        &[0x00, 0x05],
        &n(1),
        &[0x00, 0x0f, 0, 0],
        &n(3), // three turns
        &[0x00, 0x12],
        &n(4), // flag 4
        &[0x00, 0x05],
        &n(1),
        &[0x00, 0x07, 1, 0],
    ]);
    let endless = cat(&[&[0x00, 0x05], &n(1), &[0x00, 0x07, 1, 0]]);
    files(&[
        (
            "op00",
            script(&[main, b"SYSTEM\0".to_vec(), after], &[], &[]),
        ),
        ("system", script(&[counting, endless], &[], &[])),
    ])
}

#[test]
fn threads_run_beside_the_front() {
    let files = threads();
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    machine.lenient = true;
    let mut seen = Vec::new();
    loop {
        match machine.run(&files, 100).unwrap() {
            Stop::Delay(1) => {
                seen.push(machine.memory()[9]);
                // Every thread is in the save.
                let saved = machine.save();
                machine.load(&saved, &files).unwrap();
                assert!(machine.save() == saved);
                assert!(machine.has_threads());
                assert!(!machine.tick(&files).unwrap());
            }
            stop => {
                assert_eq!(stop, Stop::Delay(5));
                break;
            }
        }
    }
    // The new thread runs at once, and then on every tick.
    assert_eq!(seen, [1, 2, 3]);
    machine.tick(&files).unwrap();
    assert!(!machine.has_threads(), "the group was ended");
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::End);

    // The player gives the threads their ticks.
    let mut player = Player::new(&EVER17, threads(), Box::new(Disk::default()), 7).unwrap();
    player.machine.lenient = true;
    player.update(0, &[Input::Confirm]).unwrap();
    for now in 1..=12 {
        player.update(now * 17, &[]).unwrap();
    }
    assert_eq!(player.screen(), Screen::Title, "the story is over");
}

#[test]
fn a_thread_with_text_comes_to_the_front() {
    // The first thread starts the story and then only waits.
    let main = cat(&[
        &[0x80, 0x18, 9, 7, 0, 0, 0], // own variable 9 = 7
        &[0x00, 0x01],
        &n(1),
        &n(0),
        &[2, 0],
        &[0x00, 0x07, 1, 0],
    ]);
    let idle = cat(&[
        &[0xfe, 0x28, 9, 0x88, 0, 0x20, 1, 0], // variable 8 ++
        &[0x80, 0x05, 2, 0],
        &[0x00, 0x07, 1, 0],
    ]);
    let story = cat(&[
        // Variable 5 = number 9 of the thread whose handle is in its own number 7.
        &[0xfe, 0x28, 9, 0x85, 0, 0x14, 1, 0x2e, 3],
        &[0x2d, 6, 0x87, 0, 0x89, 0, 0],
        &[0xff, 0, 0],
        &[0x00, 0x00],
    ]);
    let talk = [&b"Hello"[..], &[2, 3], b"Bye", &[2, 3]].concat();
    let files = files(&[("op00", script(&[main, idle, story], &[talk], &[]))]);
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    machine.lenient = true;
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::Text);
    assert_eq!(machine.scene().page.text, "Hello");
    assert_eq!(machine.memory()[5], 7);
    for _ in 0..4 {
        machine.tick(&files).unwrap();
    }
    assert_eq!(machine.memory()[8], 2, "goes on while the reader reads");
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::Text);
    // When the story ends, the first thread is in front again.
    assert!(matches!(
        machine.run(&files, 100).unwrap(),
        Stop::Delay(1 | 2)
    ));
    assert!(!machine.has_threads());

    // Ever17's program confirms every instruction here, so a strict machine runs it too.
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    assert_eq!(machine.run(&files, 100).unwrap(), Stop::Text);
    assert!(machine.left_out.is_empty());
}

#[test]
fn a_flag_that_nobody_sets_is_not_waited_for() {
    let event = cat(&[&[0x00, 0x11, 0], &n(3), &[0x00, 0x06]]);
    let files = files(&[("op00", script(&[event], &[], &[]))]);
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    machine.lenient = true;
    assert_eq!(machine.run(&files, 10).unwrap(), Stop::End);
    assert_eq!(machine.left_out["what changes flag 3"], 1);
}

#[test]
fn a_press_skips_ahead_only_where_the_script_looks() {
    let event = cat(&[
        &[0x10, 0x1e],
        &n(6),
        &[0x00, 0x15, 1],
        &[0xa0, 64, 0, 0],
        &n(1),
        &[1, 0],
        &[0x10, 0x1e],
        &n(7),
        &[0x00, 0x06],
    ]);
    let after = cat(&[&[0x10, 0x1e], &n(8), &[0x00, 0x06]]);
    let files = files(&[("op00", script(&[event, after], &[], &[]))]);
    for (pressed, ticks) in [(false, 7), (true, 8)] {
        let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
        assert_eq!(machine.run(&files, 10).unwrap(), Stop::Delay(6));
        machine.pressed = pressed;
        assert_eq!(machine.run(&files, 10).unwrap(), Stop::Delay(ticks));
        assert!(!machine.pressed);
    }
}

#[test]
fn pages_can_be_large_and_end_without_their_own_token() {
    // Size 3, then a page that format 4 ends; format 0 does nothing.
    let talk = [
        &[0x11, 3][..],
        b"Big",
        &[2, 0x10, 4, 0x10, 0],
        b"Small",
        &[2],
    ]
    .concat();
    let event = cat(&[&[0xff, 0, 0], &[0x00, 0x06]]);
    let files = files(&[("op00", script(&[event], &[talk], &[]))]);
    let mut machine = Machine::new(&EVER17, &files, 1).unwrap();
    for (text, large) in [("Big", true), ("Small", false)] {
        assert_eq!(machine.run(&files, 10).unwrap(), Stop::Text);
        let page = &machine.scene().page;
        assert_eq!((page.text.as_str(), page.large), (text, large));
        let saved = machine.save();
        machine.load(&saved, &files).unwrap();
        assert!(machine.save() == saved);
    }
    assert_eq!(machine.log.len(), 0, "a load empties the backlog");
    let mut player = Player::new(&EVER17, files, Box::new(Disk::default()), 7).unwrap();
    player.update(0, &[Input::Confirm]).unwrap();
    player.update(900, &[]).unwrap();
    let layers = player.layers();
    let mut draws = layers.iter().flat_map(|layer| &layer.draws);
    assert!(draws.any(|draw| matches!(draw, Draw::Text { size: 48.0, text, .. } if text == "Big")));
}

#[test]
fn borrowed_layout_never_becomes_an_implementation() {
    let body = cat(&[&[0x10, 0x41], &n(2), &n(1), &n(1), &n(1), &n(1), &[0, 6]]);
    let files = files(&[("op", script(&[body], &[], &[]))]);
    let mut vm = Machine::new(&NEVER7, &files, 1).unwrap();
    for _ in 0..2 {
        let err = format!("{:#}", vm.run(&files, 1000).unwrap_err());
        assert!(err.contains("op block 0") && err.contains("1041"), "{err}");
    }
    vm.lenient = true;
    assert_eq!(vm.run(&files, 1000).unwrap(), Stop::End);
    assert_eq!(vm.left_out["meaning of instruction 1041"], 1);
}

#[test]
fn map_tracks_two_captions_and_route_until_group_stop() {
    let body = cat(&[
        &set(20, 9),
        &set(582, 0),
        &[0x10, 0x20],
        &m(48),
        &set(581, 1),
        &set(586, 3),
        &[0x10, 0x20],
        &m(48),
        &[0x10, 0x20],
        &m(49),
        &[0, 5],
        &n(1),
        &[0x10, 0x21],
        &n(15),
        &[0, 6],
    ]);
    let files = files(&[("op00", script(&[body], &[], &[]))]);
    let mut vm = Machine::new(&EVER17, &files, 1).unwrap();
    assert_eq!(vm.run(&files, 1000).unwrap(), Stop::Delay(1));
    assert_eq!(vm.memory()[20], 9);
    assert_eq!(&vm.memory()[583..586], &[0x440000, 460, 368]);
    assert_eq!(&vm.memory()[587..590], &[0x440003, 512, 247]);
    assert_eq!(vm.scene().effects, [48, 49]);
    let saved = vm.save();
    vm.load(&saved, &files).unwrap();
    assert_eq!(vm.run(&files, 1000).unwrap(), Stop::End);
    assert!(vm.scene().effects.is_empty());
    for address in [532, 534, 583, 587] {
        assert_eq!(vm.memory()[address], 0);
    }
}

#[test]
fn cd_tracks_and_sound_poll_follow_never7() {
    let body = cat(&[
        &[0x10, 6],
        &m(19),
        &[0x10, 6],
        &m(20),
        &[0x10, 8],
        b"wave\0",
        &n(0),
        &[0x10, 10, 0, 6],
    ]);
    let files = files(&[("op", script(&[body], &[], &[]))]);
    let mut vm = Machine::new(&NEVER7, &files, 1).unwrap();
    vm.playing[0] = true;
    for _ in 0..2 {
        assert_eq!(vm.run(&files, 1000).unwrap(), Stop::Delay(1));
    }
    assert_eq!(
        vm.take_events(),
        [
            Event::Music {
                track: 20,
                volume: 100
            },
            Event::Music {
                track: 22,
                volume: 100
            },
            Event::Sound {
                name: "wave".into(),
                looping: true,
                volume: 100
            }
        ]
    );
    let saved = vm.save();
    vm.load(&saved, &files).unwrap();
    assert_eq!(vm.scene().music, Some((22, 100)));
    assert_eq!(vm.scene().ambience, Some(("wave".into(), 100)));
    vm.playing[0] = false;
    assert_eq!(vm.run(&files, 1000).unwrap(), Stop::End);
}

// The paired DWORD tables in the Windows executables include unused and
// non-advancing slots. Check every row even when no archive references it.
#[test]
fn all_dispatch_slots_decode_and_execute_with_their_operands() {
    use crysirror_kid::profile::System;
    for (profile, counts) in [(&EVER17, [43, 27, 72]), (&NEVER7, [36, 25, 48])] {
        for program in [false, true] {
            if program && profile == &NEVER7 {
                continue;
            }
            for (group, count) in [0u16, 1, 0x10].into_iter().zip(counts) {
                for slot in 0..count {
                    let low = group << 8 | slot;
                    let high = low | 0x8000;
                    let normal = profile.instruction_in(low, program).unwrap();
                    let immediate = profile.instruction_in(high, program).unwrap();
                    if group == 0x10
                        && profile == &EVER17
                        && !matches!(slot,0..=15|0x19|0x40|0x41|0x43..=0x46)
                    {
                        assert_eq!(immediate, ("", Some(Op::System(System::Stall))));
                    } else if group == 0x10
                        || (group == 1 && slot != 1 && slot != 0x19)
                        || (group == 0 && !matches!(slot, 1 | 5 | 12 | 13 | 15..=25 | 28))
                    {
                        assert_eq!(normal, immediate, "{} {low:04x}", profile.name);
                    }
                    for (id, (layout, op)) in [(low, normal), (high, immediate)] {
                        assert!(op.is_some(), "{} {id:04x}", profile.name);
                        let mut body = id.to_be_bytes().to_vec();
                        for (pos, ch) in layout.bytes().enumerate() {
                            match ch {
                                b'a' if matches!(low, 2 | 0x010b) => body.extend([0x9f, 0, 0]), // main handle
                                b'a' if profile == &EVER17
                                    && group == 0x10
                                    && matches!(
                                        slot,
                                        0x0c | 0x0d
                                            | 0x0f
                                            | 0x10
                                            | 0x12
                                            | 0x13
                                            | 0x16
                                            | 0x27
                                            | 0x40
                                    ) =>
                                {
                                    body.extend(n(0))
                                }
                                b'a' => body.extend(n(1)),
                                b'b' if low == 0x11 && pos == 0 => body.push(1),
                                b'e' if low == 1 => body.extend([1, 0]),
                                b'w' if low == 0xf => body.extend([1, 0]),
                                b'd' if matches!(low, 4 | 8) => body.extend([1, 0]),
                                b'b' | b'z' => body.push(0),
                                b'w' | b'n' | b'd' | b'e' => body.extend([0; 2]),
                                b'l' => body.extend([0; 4]),
                                b'f' => body.extend(file(0)),
                                b's' => body.extend(b"sample\0"),
                                b'c' => {
                                    body.push(2);
                                    body.extend(n(1));
                                }
                                b'0'..=b'9' => body.extend(vec![0; usize::from(ch - b'0')]),
                                b'.' => (),
                                _ => panic!("bad layout {layout}"),
                            }
                        }
                        let end = body.len();
                        exercise(profile, program, id, body.clone());
                        body.extend([0, 6]);
                        let mut input = Cursor::new(&body, 0);
                        let step = code::instruction_in(profile, &mut input, program).unwrap();
                        assert_eq!((step.code, step.op, input.at), (id, op, end));
                        assert_eq!(
                            code::instruction(profile, &mut input).unwrap().op,
                            Some(Op::End)
                        );
                        if end > 2 {
                            let mut truncated = Cursor::new(&body[..end - 1], 0);
                            assert!(
                                code::instruction_in(profile, &mut truncated, program).is_err(),
                                "{id:04x}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn fd_and_ff_share_the_word_index_and_return_to_the_next_opcode() {
    for &p in PROFILES {
        let body = vec![0xfd, 1, 0, 0xff, 0, 0, 0, 6];
        let files = files(&[(
            p.start,
            script(&[body], &[b"Last\x02".to_vec(), b"First\x02".to_vec()], &[]),
        )]);
        let mut vm = Machine::new(p, &files, 1).unwrap();
        for line in ["First", "Last"] {
            assert_eq!(vm.run(&files, 100).unwrap(), Stop::Text);
            assert_eq!(vm.scene().page.text, line);
            let state = vm.save();
            vm.load(&state, &files).unwrap();
        }
        assert_eq!(vm.run(&files, 100).unwrap(), Stop::End);
    }
}

#[test]
fn high_bit_voice_wait_retries_without_consuming_the_next_opcode() {
    for prefix in [0x10, 0x90] {
        let body = cat(&[&[prefix, 8], b"sample\0", &[prefix, 9, 0, 6]]);
        let files = files(&[("op00", script(&[body], &[], &[]))]);
        let mut vm = Machine::new(&EVER17, &files, 1).unwrap();
        assert_eq!(vm.run(&files, 10).unwrap(), Stop::Delay(1));
        assert!(matches!(vm.take_events().as_slice(),[Event::Voice(name)] if name=="sample"));
        let at = vm.position();
        vm.playing[1] = true;
        assert_eq!(vm.run(&files, 10).unwrap(), Stop::Delay(1));
        assert_eq!(vm.position(), at);
        vm.playing[1] = false;
        assert_eq!(vm.run(&files, 10).unwrap(), Stop::End);
    }
}
#[test]
fn high_bit_table_distinguishes_aliases_from_empty_handlers() {
    let body = cat(&[&[0x90, 6], &n(2), &[0, 6]]);
    let files = files(&[("op", script(&[body], &[], &[]))]);
    let mut vm = Machine::new(&NEVER7, &files, 1).unwrap();
    assert_eq!(vm.run(&files, 20).unwrap(), Stop::End);
    assert_eq!(vm.scene().music, Some((3, 100)));
    for (profile, groups) in [
        (&EVER17, [0x002a, 0x011a, 0x9010, 0x9047]),
        (&NEVER7, [0x0023, 0x0118, 0x101f, 0x102f]),
    ] {
        for id in groups {
            for code in [id, id | 0x8000u16] {
                let files = self::files(&[(
                    profile.start,
                    script(&[code.to_be_bytes().to_vec()], &[], &[]),
                )]);
                let mut vm = Machine::new(profile, &files, 1).unwrap();
                let begin = vm.position();
                for _ in 0..2 {
                    assert_eq!(vm.run(&files, 10).unwrap(), Stop::Delay(1));
                    assert_eq!(vm.position(), begin);
                }
            }
        }
    }
}

#[test]
fn byte_and_word_stores_share_script_data_across_save_and_load() {
    // Byte 4 of local block 1 and DWORD 1 of slot 0, block 1 overlap.
    let code = cat(&[
        &[0xfe, 0x2a, 1, 0x2b, 2, 0x81, 0, 0x84, 0, 0x14, 1],
        &m(123),
        &[0xfe, 0x2e, 1, 0x2c, 2, 0x80, 0, 0x81, 0, 0x81, 0, 0x17, 1],
        &n(4),
        // Overwrite bytes 5..9 with 1; preserve byte 4.
        &[0xfe, 0x2a, 1, 0x2b, 2, 0x81, 0, 0x85, 0, 0x14, 1],
        &n(1),
        &[0xfd, 0, 0],
        &[
            0xfe, 0x28, 1, 0x83, 0, 0x14, 1, 0x2e, 1, 0x2b, 2, 0x81, 0, 0x81, 0, 0,
        ],
        &[
            0xfe, 0x28, 1, 0x84, 0, 0x14, 1, 0x2a, 1, 0x2c, 2, 0x80, 0, 0x81, 0, 0x85, 0, 0,
        ],
        &[0, 6],
    ]);
    for &p in PROFILES {
        let files = files(&[(
            p.start,
            script(&[code.clone(), vec![0; 9]], &[vec![2]], &[]),
        )]);
        let mut vm = Machine::new(p, &files, 1).unwrap();
        assert_eq!(vm.run(&files, 100).unwrap(), Stop::Text);
        let saved = vm.save();
        let mut copy = Machine::new(p, &files, 2).unwrap();
        copy.load(&saved, &files).unwrap();
        assert!(copy.load(&saved[..saved.len() - 1], &files).is_err());
        assert_eq!(copy.save(), saved);
        for machine in [&mut copy, &mut vm] {
            assert_eq!(machine.run(&files, 100).unwrap(), Stop::End);
            assert_eq!(machine.memory()[3..=4], [383, 1]);
        }
        let raw = Script::parse(files.script(p.start).unwrap()).unwrap();
        assert_eq!(raw.event(1).unwrap(), [0; 9]);
    }
}

#[test]
fn script_stores_cannot_rewrite_headers_or_cross_the_event_area() {
    for addr in [0, 4, 12, 29] {
        let store = cat(&[
            &[0xfe, 0x2a, 1, 0x80, 0],
            &m(addr)[..3],
            &[0x14, 1],
            &n(2),
            &[0, 6],
        ]);
        let files = files(&[("op", script(&[store], &[], &[]))]);
        let mut vm = Machine::new(&NEVER7, &files, 1).unwrap();
        let at = vm.position();
        let err = vm.run(&files, 10).unwrap_err();
        assert!(format!("{err:#}").contains("write outside"), "{err:#}");
        assert_eq!(vm.position(), at);
    }
}

#[test]
fn conversation_controls_set_thread_fields_and_wait_for_the_voice() {
    for &p in PROFILES {
        let mut talk = cat(&[b"A", &[5], &n(1)]);
        if p == &NEVER7 {
            talk.extend(n(2));
        }
        talk.extend(cat(&[
            &[6],
            &n(8),
            &n(3),
            &[7],
            &n(2),
            &n(1),
            &[9],
            &n(7),
            &[10],
            &m(0x123),
            &[12],
            b"B",
            &[2],
        ]));
        let mut body = vec![0xfd, 0, 0];
        for (cell, field) in [70, 71, 79, 80, 78, 76, 73, 82].into_iter().enumerate() {
            body.extend([0xfe, 0x28, 1, 0x80 | cell as u8, 0, 0x14, 1, 0x2d, 2]);
            body.extend(m(field));
        }
        body.extend([0, 6]);
        let files = files(&[(p.start, script(&[body], &[talk], &[]))]);
        let mut vm = Machine::new(p, &files, 1).unwrap();
        vm.playing[1] = true;
        for _ in 0..2 {
            assert_eq!(vm.run(&files, 100).unwrap(), Stop::Delay(1));
            assert_eq!(vm.scene().page.text, "A");
        }
        vm.playing[1] = false;
        assert_eq!(vm.run(&files, 100).unwrap(), Stop::Text);
        assert_eq!(vm.scene().page.text, "AB");
        assert_eq!(vm.run(&files, 100).unwrap(), Stop::End);
        assert_eq!(&vm.memory()[..8], &[8, 3, 2, 1, 7, 1, 0x123, 1]);
    }
}

#[test]
fn ever17_format_selectors_keep_their_own_operand_widths() {
    let talk = cat(&[
        &[
            0x10, 0, 0x10, 1, 0x10, 2, 0x01, 0x02, 3, 0, 0x11, 4, 0x12, 0x10, 5,
        ],
        &n(7),
        &[0x10, 6, 0x10, 7],
        b"Text",
        &[2, 0x10, 3, 0x10, 4, 0x11, 0],
        b"End",
        &[2],
    ]);
    let mut body = vec![0xff, 0, 0];
    for (cell, field) in [79, 102, 103, 104].into_iter().enumerate() {
        body.extend([0xfe, 0x28, 1, 0x80 | cell as u8, 0, 0x14, 1, 0x2d, 2]);
        body.extend(m(field));
    }
    body.extend([0, 6]);
    let files = files(&[("op00", script(&[body], &[talk], &[]))]);
    let mut vm = Machine::new(&EVER17, &files, 1).unwrap();
    for text in ["Text", "End"] {
        assert_eq!(vm.run(&files, 100).unwrap(), Stop::Text);
        assert_eq!(vm.scene().page.text, text);
        assert_eq!(vm.memory()[78], 7);
    }
    assert_eq!(vm.run(&files, 100).unwrap(), Stop::End);
    assert_eq!(&vm.memory()[..4], &[15, 0, 0, 0]);
    for truncated in [&[0x10, 2, 0, 0, 0][..], &[0x10, 5], &[6, 0], &[0x10, 8]] {
        assert!(code::token(&EVER17, &mut Cursor::new(truncated, 0)).is_err());
    }
}

#[test]
fn call_returns_to_the_exact_slot_with_the_same_script_loaded_twice() {
    for (p, call) in [(&NEVER7, 5), (&EVER17, 2)] {
        for prefix in [0x10, 0x90] {
            let main = cat(&[
                &[0x80, 0x10, 1, 5, 0, 1, 0, 0x80, 0x12, 5, 0],
                &[prefix, call],
                &n(2),
                p.start.as_bytes(),
                &[0],
                // Read the caller's block 2, then the callee's block 2.
                &[
                    0xfe, 0x28, 1, 0x83, 0, 0x14, 1, 0x2a, 1, 0x2b, 2, 0x82, 0, 0x80, 0, 0,
                ],
                &[
                    0xfe, 0x28, 1, 0x84, 0, 0x14, 1, 0x2a, 1, 0x2c, 2, 0x82, 0, 0x82, 0, 0x80, 0, 0,
                ],
                &[0, 6],
            ]);
            let sub = cat(&[
                &[0xfe, 0x2a, 1, 0x2b, 2, 0x82, 0, 0x80, 0, 0x14, 1],
                &n(9),
                &[0xfd, 0, 0, 0, 0x0e],
            ]);
            let files = files(&[(p.start, script(&[main, sub, vec![0; 4]], &[vec![2]], &[]))]);
            let mut vm = Machine::new(p, &files, 1).unwrap();
            assert_eq!(vm.run(&files, 100).unwrap(), Stop::Text);
            let mut copy = Machine::new(p, &files, 2).unwrap();
            copy.load(&vm.save(), &files).unwrap();
            for machine in [&mut vm, &mut copy] {
                assert_eq!(machine.run(&files, 100).unwrap(), Stop::End);
                assert_eq!(&machine.memory()[3..5], &[0, 9]);
            }
        }
    }
}

#[test]
fn previous_save_without_slot_annotations_remains_readable() {
    let files = files(&[("op", script(&[vec![0, 6]], &[], &[]))]);
    let mut vm = Machine::new(&NEVER7, &files, 1).unwrap();
    let mut legacy = vm.save();
    // A v7 save with no pending calls has no final script write list.
    legacy.truncate(legacy.len() - 4);
    legacy[7] = 7;
    vm.load(&legacy, &files).unwrap();
    assert_eq!(vm.run(&files, 10).unwrap(), Stop::End);
}

#[test]
fn effect_dispatch_includes_unused_starts_and_stop_groups() {
    struct TestProgram(Vec<u8>);
    impl Scripts for TestProgram {
        fn script(&self, name: &str) -> Result<Vec<u8>> {
            match name {
                "op" | "op00" | "startup" => Ok(self.0.clone()),
                _ => anyhow::bail!("no {name}"),
            }
        }
        fn picture_size(&self, archive: i32, file: &str) -> Result<[u32; 2]> {
            assert_eq!(archive, 3);
            assert!(file.ends_with(".cps"));
            Ok([800, 600])
        }
    }
    for (p, program, first, starts, groups) in [
        (&NEVER7, false, 1, 34, 14),
        (&EVER17, false, 0x20, 50, 17),
        (&EVER17, true, 0x20, 50, 17),
    ] {
        for (op, count) in [(first, starts), (first + 1, groups)] {
            for id in 0..count {
                // Map markers operate on the thread whose handle is in variable 20.
                let mut body = Vec::new();
                if program && op == 0x20 && id == 48 {
                    body.extend([
                        0, 0x1a, 0xfe, 0x28, 9, 0xa0, 20, 0, 0x14, 1, 0x2d, 5, 0x87, 0, 0,
                    ]);
                }
                body.extend(cat(&[&[0x10, op], &m(id), &[0, 6]]));
                let files = TestProgram(script(&[body], &[], &[]));
                let mut vm = if program {
                    Machine::program(p, &files, 1)
                } else {
                    Machine::new(p, &files, 1)
                }
                .unwrap();
                let mut ended = false;
                for _ in 0..4 {
                    let stop = vm
                        .run(&files, 20)
                        .unwrap_or_else(|err| panic!("{} {op:02x} {id}: {err:#}", p.name));
                    if stop == Stop::End {
                        ended = true;
                        break;
                    }
                }
                assert!(ended && vm.left_out.is_empty(), "{} {op:02x} {id}", p.name);
                if p == &EVER17 && op == 0x20 && matches!(id, 33..=35) {
                    assert_eq!(vm.memory()[532], i32::from(id));
                }
            }
        }
    }
}
// A slot is exercised in a fresh VM. Only picture metadata, captions and
// stand-in SC3 data are supplied by this fixture. Execution remains strict.
struct DispatchFiles {
    entry: &'static str,
    main: Vec<u8>,
}
impl Scripts for DispatchFiles {
    fn script(&self, name: &str) -> Result<Vec<u8>> {
        if name == self.entry {
            return Ok(self.main.clone());
        }
        Ok(script(&[vec![0, 6], vec![0, 6]], &[], &[]))
    }
    fn picture_size(&self, _: i32, _: &str) -> Result<[u32; 2]> {
        Ok([800, 600])
    }
    fn picture_file(&self, _: i32, _: &str) -> Result<Vec<u8>> {
        Ok(common::prt(0x65, 24, [1, 1], &[1, 2, 3, 0], false))
    }
    fn caption(&self, _: bool, _: usize, _: Encoding) -> Result<String> {
        Ok("Example".into())
    }
    fn credit_rows(&self, _: usize, _: Encoding) -> Result<Vec<(String, bool)>> {
        Ok(vec![("Example".into(), true)])
    }
}

fn exercise(profile: &'static Profile, program: bool, id: u16, body: Vec<u8>) {
    let entry = if program { "startup" } else { profile.start };
    let low = id & 0x7fff;
    let mut main = Vec::new();
    let mut setup = 0;
    // Give screen helpers valid thread handles, just as the startup
    // program does. Only one instruction is executed after this setup.
    let registers = match (profile.name, low) {
        ("Ever17", 0x100b | 0x100e) => 20..90,
        ("Ever17", 0x101c) => 31..36,
        ("Ever17", 0x1026) => 100..140,
        ("Ever17", 0x102a) => 140..170,
        ("Never7", 0x1020 | 0x1021) => 60..100,
        ("Never7", 0x102b | 0x102c) => 120..127,
        _ => 0..0,
    };
    for cell in registers {
        main.extend(set(cell, 0x1f)); // script handle -1
        setup += 1;
    }
    let choice = matches!((profile.name, low), ("Ever17", 0x101a) | ("Never7", 0x1003));
    let talk = if profile == &EVER17 {
        vec![11, 0, 1, 0, 11, 1, b'X', 1]
    } else {
        vec![11, 0, b'X']
    };
    if choice {
        main.extend([0xfd, 0, 0]);
    }
    let events = if low == 14 {
        setup += 1;
        vec![vec![0, 11, 1, 0, 0, 6], body]
    } else {
        main.extend(body);
        let data = match low {
            4 => b"sample\0".to_vec(),
            8 => vec![0; 4],
            _ => vec![0, 6],
        };
        vec![main, data]
    };
    let files = DispatchFiles {
        entry,
        main: script(&events, &[talk], &["test"]),
    };
    let mut vm = if program {
        Machine::program(profile, &files, 1)
    } else {
        Machine::new(profile, &files, 1)
    }
    .unwrap();
    if choice {
        assert_eq!(vm.run(&files, 10).unwrap(), Stop::Choice);
        vm.choose(0).unwrap();
    }
    if setup > 0 {
        assert_eq!(vm.run(&files, setup).unwrap(), Stop::Budget);
    }
    let before = vm.position();
    let stop = vm
        .run(&files, 1)
        .unwrap_or_else(|e| panic!("{} program={program} {id:04x} {e:#}", profile.name));
    assert!(vm.left_out.is_empty());
    if matches!(
        profile.instruction_in(id, program).unwrap().1,
        Some(Op::System(
            crysirror_kid::profile::System::Stall | crysirror_kid::profile::System::CharacterWait
        ))
    ) {
        assert_eq!(stop, Stop::Delay(1));
        assert_eq!(vm.position(), before);
    }
}

#[test]
fn recursive_start_is_bounded_before_the_first_child_yields() {
    let body = vec![0x80, 1, 0, 0, 0, 0];
    let files = files(&[("op00", script(&[body], &[], &[]))]);
    let mut vm = Machine::new(&EVER17, &files, 1).unwrap();
    let err = vm.run(&files, 1).unwrap_err();
    assert!(format!("{err:#}").contains("nested thread startup limit"));
}
