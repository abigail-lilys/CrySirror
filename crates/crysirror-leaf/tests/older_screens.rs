// SPDX-License-Identifier: MPL-2.0
//! What is around a story of the older generation: names, the bar at the side, pictures of
//! saves, the map with its fields, and what the original program has kept. The programs
//! and saves here are made up in the form that the original's have.
mod common;

use common::{
    Folder,
    older::{A, A::N, A::R, Disk, Hand, S, engine, f, flat, game, names, open, say, sdt},
};
use crysirror_leaf::{
    engine::Request,
    host::Story as _,
    lf::{Game, engine::Engine, original, player::Screen, program::Program},
    player::{Input, Order},
    scene::{Asset, Paint},
};
use std::sync::Arc;

const FIRST: &str = "EV_0301MORNING";

/// Memory of a 32-bit program.
#[derive(Default)]
struct Memory(Vec<u8>);

impl Memory {
    fn align(&mut self, to: usize) {
        self.0.resize(self.0.len().next_multiple_of(to), 0xcc);
    }
    fn ints(&mut self, values: &[i32]) {
        self.align(4);
        self.0
            .extend(values.iter().flat_map(|value| value.to_le_bytes()));
    }
    fn shorts(&mut self, values: &[i16]) {
        self.align(2);
        self.0
            .extend(values.iter().flat_map(|value| value.to_le_bytes()));
    }
    fn text(&mut self, text: &str, length: usize) {
        let (raw, ..) = encoding_rs::SHIFT_JIS.encode(text);
        self.0.extend(&*raw);
        self.0.resize(self.0.len() + length - raw.len(), 0);
    }
}

/// What a test changes in a save.
struct Kept<'a> {
    script: &'a str,
    at: i32,
    text: &'a str,
    choices: &'a [&'a str],
    map: &'a [(i32, i32, &'a str)],
}

const ACROSS: i32 = 640;

fn save(kept: &Kept) -> Vec<u8> {
    let mut out = Memory::default();
    // 4 April, in the morning.
    out.ints(&[1, 4 << 16 | 4 << 8]);
    out.shorts(&[2005, 1, 5, 28, 21, 7, 30, 999]);
    out.text("さくら‥", 32);
    out.0.extend([200, 100, 50].repeat(80 * 60));
    out.ints(&[0; 256]);
    let mut stack = [0; 512];
    stack[..2].copy_from_slice(&[11, 12]);
    out.ints(&stack);
    let mut registers = [0; 50];
    registers[4] = 77;
    out.ints(&registers);
    out.ints(&[kept.at, 2, 0, 0, 0, 0x1234_5678]);
    out.0.push(1);
    out.align(4);
    out.text(&format!("{}.sdt", kept.script), 64);
    out.ints(&[0, 0]);
    let mut flags = [0; 1024];
    flags[..8].copy_from_slice(&[4, 4, 0, -1, 0, 0, 0, 3]);
    flags[200] = 5;
    out.ints(&flags);
    // It does not shake; background 10 (in its first version) at 0, 0; an effect of the evening.
    out.ints(&[0, 0, 0, 0]);
    out.ints(&[100, 0, 0, 800, 600, 0, 0, 1, 40, 0, 0, 0, 0, 1, -1, -1, 0]);
    let column = |value: i32| {
        let mut out = [0; 8];
        out[2] = value;
        out
    };
    // Character 1 in pose 2, to the left, on layer 3, a little dark.
    for value in [1, 1, 2, 0, 3, 100, 255] {
        out.ints(&column(value));
    }
    out.0.extend([1, 0, 0]);
    out.shorts(&[0, 0]);
    out.0.extend([1, 1, 0]);
    out.shorts(&[0, 0, 0]);
    out.text(kept.text, 1024);
    out.ints(&[
        i32::from(!kept.choices.is_empty()),
        0,
        kept.choices.len() as i32,
    ]);
    for index in 0..8 {
        out.text(kept.choices.get(index).unwrap_or(&""), 256);
    }
    out.0.extend([0; 64 + 16]);
    // Petals; no waves.
    out.ints(&[1, 1, 1, 10, 32, 0, 0, 0]);
    out.ints(&[5, 0, 0, 0]);
    out.ints(&[1, 0, 0, 0]);
    out.ints(&[1, 0, 0, 0]);
    out.ints(&[200, 0, 0, 0]);
    let sound = |value: i32| {
        let mut out = [0; 12];
        out[6] = value;
        out
    };
    for value in [1, 7, 1, 180] {
        out.ints(&sound(value));
    }
    out.shorts(&[256; 100]);
    out.shorts(&[256]);
    out.ints(&[128, 128, 128, -1, -1]);
    for index in 0..16 {
        let (who, place, script) = kept.map.get(index).copied().unwrap_or((0, 0, ""));
        out.ints(&[who, place, 0]);
        out.text(script, 32);
    }
    out.ints(&[
        kept.map.len() as i32,
        if kept.map.is_empty() { 0 } else { 3 },
    ]);
    for index in 0..32 {
        let there = index == 3;
        out.align(4);
        out.text(if there { "v000020.tga" } else { "" }, 32);
        out.ints(&[2]);
        out.text("", 32);
        out.text("grp", 8);
        out.0.extend([u8::from(there), 1, 0]);
        // Half there, over the text.
        out.ints(&[11 | 128 << 16, 0]);
        out.shorts(&[256]);
        out.0.extend([128, 128, 128, 128, 2, 0, 20]);
        out.ints(&[-1]);
        let whole = [0, 0, ACROSS as i16, 448, 0, 0, ACROSS as i16, 448];
        out.shorts(&whole);
        out.shorts(&[0; 4]);
        out.ints(&[0]);
    }
    out.ints(&[0, 0]);
    for name in ["青木", "あおき", "空", "そら", "あお", "アオ"] {
        out.text(name, 13);
    }
    out.align(4);
    out.0
}

/// A program with lists in the shape that the original has them.
fn program(scripts: &[i32]) -> Vec<u8> {
    let mut out = b"MZ\0\0".to_vec();
    let mut words = vec![0; 100];
    // Way home, then places on fields 1 to 4 by turns.
    for index in 0..22 {
        let spot = index.min(12);
        words.extend([spot % 5, 200 + 30 * spot, 250 + 10 * spot, spot]);
    }
    words.push(-1);
    words.extend((0..14).map(|index| (index * 5 + 3) % 14 + 20));
    words.push(-1);
    words.extend(scripts);
    words.extend([-1, 0]);
    out.extend(words.iter().flat_map(|word: &i32| word.to_le_bytes()));
    out
}

fn drawn(hand: &mut Hand) -> Vec<String> {
    let layers = hand.look();
    names(&flat(&layers))
}

fn begin(hand: &mut Hand) {
    hand.press(Input::Confirm);
    hand.press(Input::Confirm);
    hand.rest(1000);
}

#[test]
fn the_reader_chooses_a_name() {
    let game = open(game(&[(
        FIRST,
        sdt(&[
            f("GetFlag", &[N(5), R(1)]),
            f("SetFlag", &[N(60), R(1)]),
            say("*nl*nf、*nn1。", 1),
        ]),
    )]));
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Names);
    hand.press(Input::Up);
    for _ in 0..3 {
        hand.press(Input::Erase);
    }
    // An empty name begins nothing.
    hand.press(Input::Confirm);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Names);
    assert!(hand.text().contains("名前を入れてください"));
    hand.press(Input::Up);
    for character in "ア ｱ1".chars() {
        hand.press(Input::Type(character));
    }
    assert!(hand.text().contains("あだ名の読み  ア１"));
    for _ in 0..5 {
        hand.press(Input::Up);
    }
    for _ in 0..2 {
        hand.press(Input::Erase);
    }
    for character in "あいうえおかきく".chars() {
        hand.press(Input::Type(character));
    }
    assert!(
        hand.text().contains("姓  あいうえおか姓の"),
        "{}",
        hand.text()
    );
    // From name to name, to the button.
    for _ in 0..7 {
        hand.press(Input::Confirm);
    }
    assert_eq!(hand.player.screen(), Screen::Game);
    hand.rest(1000);
    assert!(
        hand.text().contains("あいうえおか貴明、た。"),
        "{}",
        hand.text()
    );
    assert_eq!(hand.player.progress().flag(60), 0, "not the usual name");
    hand.player.save(0).unwrap();

    // Another session knows it, and so does the slot.
    let mut hand = Hand::new(&game, &disk);
    hand.press(Input::Confirm);
    assert!(hand.text().contains("姓  あいうえおか"));
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert!(hand.text().contains("姓  河野"));
    hand.press(Input::Up);
    hand.press(Input::Confirm);
    hand.rest(1000);
    assert!(hand.text().contains("河野貴明"));
    assert_eq!(hand.player.progress().flag(60), 1);
    hand.player.load(0).unwrap();
    hand.rest(1000);
    assert!(hand.text().contains("あいうえおか"));
}

#[test]
fn the_bar_has_what_is_needed_while_reading() {
    let pages: Vec<_> = (1..=5)
        .map(|index| say(&format!("行{index}。"), index))
        .collect();
    let game = open(game(&[(FIRST, sdt(&pages))]));
    let mut hand = Hand::new(&game, &Disk::default());
    begin(&mut hand);
    for _ in 0..4 {
        hand.press(Input::Confirm);
        hand.rest(1000);
    }
    assert!(hand.text().contains("行5。") && hand.text().contains('保'));
    let click = |hand: &mut Hand, y: f32| {
        hand.press(Input::Click([786.0, y]));
        hand.rest(100);
    };
    click(&mut hand, 290.0);
    assert_eq!(hand.player.screen(), Screen::Log(1));
    click(&mut hand, 12.0);
    assert_eq!(
        hand.player.screen(),
        Screen::Log(4),
        "the top is the oldest page"
    );
    assert!(hand.text().contains("行1。"));
    click(&mut hand, 290.0);
    assert_eq!(hand.player.screen(), Screen::Log(4));
    click(&mut hand, 330.0);
    assert_eq!(hand.player.screen(), Screen::Log(3));
    click(&mut hand, 262.0);
    assert_eq!(hand.player.screen(), Screen::Game);
    click(&mut hand, 410.0);
    assert!(hand.player.auto && hand.text().contains("AUTO"));
    click(&mut hand, 410.0);
    click(&mut hand, 430.0);
    assert!(!hand.text().contains("SKIP"), "this was not read before");
    click(&mut hand, 594.0);
    assert_eq!(hand.player.settings.light, 0);
    click(&mut hand, 360.0);
    assert_eq!(hand.player.screen(), Screen::Save(0));
    hand.press(Input::Cancel);
    click(&mut hand, 480.0);
    assert_eq!(hand.player.screen(), Screen::Settings);
    hand.press(Input::Cancel);
    click(&mut hand, 455.0);
    assert!(!hand.text().contains("行5。"));
    // Without text there is no bar, and a click brings both back.
    click(&mut hand, 360.0);
    hand.rest(400);
    assert_eq!(hand.player.screen(), Screen::Game);
    assert!(hand.text().contains("行5。"));
    hand.player.settings.bar = 3;
    hand.rest(400);
    assert!(!hand.text().contains('保'));
}

#[test]
fn slots_show_the_whole_picture() {
    let game = open(game(&[(
        FIRST,
        sdt(&[
            f("B", &[N(-2), N(10), N(0), N(0)]),
            f("C", &[N(1), N(1), N(1), N(-2)]),
            f("WE", &[N(30), N(0)]),
            say("絵。", 1),
        ]),
    )]));
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    begin(&mut hand);
    hand.player.save(4).unwrap();
    let mut hand = Hand::new(&game, &disk);
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Load(0));
    let layers = hand.look();
    let small = layers
        .iter()
        .find(|layer| matches!(layer.paint, Paint::Scene(_)));
    let small = small.unwrap();
    assert_eq!(small.rect[2..], [80.0, 60.0]);
    let inside = names(&flat(std::slice::from_ref(small)));
    assert_eq!(inside, ["b010000.bmp", "c00100001.tga"]);
}

/// A story with a map, next to a program that says where people stand.
fn mapped(folder: Folder) -> Arc<Game> {
    let field = common::tga([640, 448], 32, [0, 90, 0, 255]);
    let label = common::tga([390, 2596], 32, [90, 0, 0, 255]);
    let arrows = common::tga([336, 122], 32, [0, 0, 90, 255]);
    let mut files = Vec::new();
    for (name, data) in [
        ("map114.tga", &field),
        ("map120.tga", &field),
        ("map100.tga", &field),
        ("map011.tga", &label),
        ("map010.tga", &arrows),
    ] {
        files.push((name, &data[..], true));
    }
    open(folder.with("pak/grp.pak", common::older::kcap(&files)))
}

#[test]
fn people_stand_on_the_fields_of_the_map() {
    let morning = [
        f("SetMapEvent", &[N(1), N(1), N(0), A::S("MEET")]),
        f("SetMapEvent", &[N(2), N(2), N(0), A::S("OTHER")]),
        f("SetFlag", &[N(4), N(1)]),
        f("SetFlag", &[N(3), N(5)]),
    ];
    let scripts = [
        (FIRST, sdt(&morning)),
        ("MEET", sdt(&[say("やあ。", 1)])),
        ("OTHER", sdt(&[say("おい。", 1)])),
    ];
    let game = mapped(game(&scripts).with("ToHeart2.EXE", program(&[])));
    let mut hand = Hand::new(&game, &Disk::default());
    begin(&mut hand);
    hand.rest(5000);
    let there = drawn(&mut hand);
    assert_eq!(there[..2], ["map114.tga", "map011.tga"], "{there:?}");
    assert_eq!(there.iter().filter(|name| *name == "map010.tga").count(), 2);
    // Spot 2 is on field 2, where the left arrow leads.
    hand.player.take_orders();
    hand.press(Input::Click([50.0, 300.0]));
    assert_eq!(
        drawn(&mut hand),
        ["map114.tga", "map120.tga"],
        "one comes, one goes"
    );
    hand.rest(400);
    hand.press(Input::Point([290.0, 200.0]));
    assert_eq!(drawn(&mut hand)[..2], ["map120.tga", "map011.tga"]);
    hand.press(Input::Click([290.0, 200.0]));
    hand.rest(1500);
    assert!(hand.text().contains("おい。"));
}

#[test]
fn a_program_says_how_music_is_ordered() {
    let pieces: Vec<_> = (20..34)
        .map(|piece| format!("bgm_{piece:03}.ogg"))
        .collect();
    let mut folder = game(&[(FIRST, sdt(&[]))]).with("ToHeart2.exe", program(&[]));
    for piece in &pieces {
        folder = folder.with(&format!("bgm/{piece}"), b"OggS".to_vec());
    }
    // It was heard, as the original says.
    let mut hand = Hand::new(&open(folder), &Disk::default());
    hand.player.start(None).unwrap();
    let engine = hand.player.engine.as_mut().unwrap();
    engine.progress.heard.extend([23, 28, 20]);
    engine.progress.flags[80] = 1;
    hand.rest(3000);
    let mut hand_text = String::new();
    for _ in 0..3 {
        if hand.player.screen() == Screen::Title {
            break;
        }
        hand.press(Input::Confirm);
        hand.rest(3000);
        hand_text = hand.text();
    }
    assert_eq!(hand.player.screen(), Screen::Title, "{hand_text}");
    for _ in 0..3 {
        hand.press(Input::Down);
    }
    hand.press(Input::Confirm);
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Music);
    let text = hand.text();
    let known: Vec<_> = text.lines().filter(|line| line.contains("BGM")).collect();
    let all = known.concat();
    let place = |piece: &str| all.find(piece).unwrap();
    assert!(place("BGM 023") < place("BGM 028") && place("BGM 028") < place("BGM 020"));
}

/// Where one of the calls of a script stands.
fn place_of(data: &[u8], code: &[Vec<S>], index: usize) -> i32 {
    let program = Program::parse("script", data).unwrap();
    let length = |step: &S| match step {
        S::Bytes(bytes) => bytes.len(),
        S::Mark(_) => 0,
        S::To(_) => 4,
    };
    let before: usize = code[..index].iter().flatten().map(length).sum();
    // It begins with an instruction that does nothing.
    (program.block(0).unwrap() + 2 + before) as i32
}

#[test]
fn saves_of_the_original_go_on() {
    let code: &[Vec<S>] = &[
        say("最初。", 1),
        f("AddMessage2", &[A::S("続き。"), N(2)]),
        f("SetSelectMes", &[A::S("行く"), N(-1), N(-1), N(-1)]),
        f("SetSelect", &[R(4)]),
        f("SetFlag", &[N(60), R(4)]),
        say("*nl。", 3),
    ];
    let script = sdt(code);
    let meet = sdt(&[say("やあ。", 1)]);
    let kept = |index, choices: &'static [&'static str]| Kept {
        script: "EV_0404MORNING",
        at: place_of(&script, code, index),
        text: "最初。",
        choices,
        map: &[],
    };
    let first = save(&kept(1, &[]));
    let second = save(&kept(3, &["行く", "行かない"]));
    let map = save(&Kept {
        script: "GONE",
        at: 0,
        text: "",
        choices: &[],
        map: &[(0, 0, ""), (1, 3, "MEET.sdt")],
    });
    let folder = game(&[
        (FIRST, sdt(&[])),
        ("EV_0404MORNING", script.clone()),
        ("MEET", meet),
    ])
    .with("save_00.sav", first.clone())
    .with("save_07.sav", second)
    .with("SAVE_12.SAV", map)
    .with("save_13.sav", vec![1; 300]);
    let read = original::Save::parse(&first).unwrap();
    assert_eq!((read.stack, read.registers[4]), (vec![11, 12], 77));
    assert_eq!(
        (read.head.time, &*read.head.line),
        ([2005, 1, 28, 21, 7, 30], "さくら‥")
    );
    assert_eq!(read.names.given, "空");
    assert_eq!(read.flags[200], 5);
    assert_eq!(first.len(), 30_952, "what the original writes");
    let game = open(folder);
    let mut hand = Hand::new(&game, &Disk::default());
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    // The own slots have ten pages; the original's come after them.
    assert_eq!(hand.player.screen(), Screen::Load(10));
    let text = hand.text();
    assert!(text.contains("元01") && text.contains("元08") && text.contains("元13"));
    assert!(!text.contains("元14"), "a broken one is not there");
    assert!(text.contains("4月4日") && text.contains("さくら"));
    let layers = hand.look();
    let saved = |layer: &&&crysirror_leaf::scene::Layer| {
        matches!(
            layer.paint,
            Paint::Image {
                asset: Asset::Saved(_),
                ..
            }
        )
    };
    assert_eq!(flat(&layers).iter().filter(saved).count(), 3);
    hand.player.take_orders();
    hand.press(Input::Click([100.0, 140.0]));
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Game);
    hand.rest(2000);
    let orders = hand.player.take_orders();
    let has = |test: &dyn Fn(&Request) -> bool| {
        let mut orders = orders.iter();
        orders.any(|order| matches!(order, Order::Play(request) if test(request)))
    };
    assert!(has(&|request| matches!(
        request,
        Request::Music {
            piece: 5,
            volume: 200,
            ..
        }
    )));
    assert!(has(&|request| matches!(
        request,
        Request::Sound {
            channel: Some(6),
            sound: 7,
            volume: 180,
            looping: true,
            ..
        }
    )));
    let text = hand.text();
    assert!(text.contains("最初。続き。"), "{text}");
    let there = drawn(&mut hand);
    // The background, someone, and the slot.
    assert_eq!(there, ["b010000.bmp", "c00100002.tga", "v000020.tga"]);
    let engine = hand.player.engine.as_ref().unwrap();
    assert!(engine.stage().weather.is_some());
    assert_eq!(engine.names.family, "青木");
    // It can be kept in an own slot.
    hand.player.save(1).unwrap();
    // Choices.
    hand.player.load(101).unwrap();
    hand.rest(1000);
    assert!(hand.text().contains("２．行かない"), "{}", hand.text());
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    hand.rest(1000);
    assert_eq!(hand.player.progress().flag(60), 1);
    assert!(hand.text().contains("青木。"));
    // The map.
    hand.player.load(102).unwrap();
    hand.rest(1000);
    assert!(hand.text().contains("帰宅") && hand.text().contains("3：1"));
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    hand.rest(1000);
    assert!(hand.text().contains("やあ。"));
    // A place that is none is refused, and the title stays.
    let mut broken = first;
    let at = original::HEAD + 1024 + 2048 + 200;
    broken[at..at + 4].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
    let broken = original::Save::parse(&broken).unwrap();
    assert!(Engine::restore(&broken, &game, 1).is_err());
}

#[test]
fn what_the_original_has_read_and_seen_is_taken_over() {
    let numbers: Vec<i32> = (301..=431).collect();
    let scripts: Vec<_> = numbers
        .iter()
        .map(|number| format!("EV_{number:04}NIGHT"))
        .collect();
    let mut all: Vec<_> = scripts.iter().map(|name| (&**name, sdt(&[]))).collect();
    all.push((FIRST, sdt(&[say("一", 5), say("二", 6)])));
    let mut kept = vec![0; 25_000];
    // Pictures 10 and 11 of the first set, and 20 of the second.
    kept[1] = 0b0011_0000;
    kept[12_500 + 2] = 0b0000_1000;
    kept.extend([0, 1, 7]);
    kept.resize(25_016, 0);
    let mut flags = [0i32; 1024];
    flags[80] = 2;
    kept.extend(flags.iter().flat_map(|flag| flag.to_le_bytes()));
    // Text 5 of the first script in the program's order.
    kept.extend([0b0000_0100]);
    kept.resize(25_016 + 4096 + 640, 0);
    let folder = game(&all)
        .with("ToHeart2.exe", program(&numbers))
        .with("Sys.sav", kept);
    let game = open(folder);
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    let progress = hand.player.progress();
    let seen: Vec<_> = progress.seen.iter().map(String::as_str).collect();
    assert_eq!(seen, ["h000020", "v000010", "v000011"]);
    assert_eq!(progress.replays.iter().collect::<Vec<_>>(), [&1]);
    assert_eq!(progress.endings(), 2);
    assert!(progress.read[FIRST].contains(&5));
    assert_eq!(progress.read.len(), 2, "both scripts of that day");
    assert!(hand.text().contains("おまけ"));
    // Skipping stops where the original has not been.
    begin(&mut hand);
    hand.press(Input::Skip(true));
    hand.rest(1000);
    assert!(hand.text().contains("二"));
    // Once something is kept here, that counts.
    hand.player.save_system().unwrap();
    let mut other = engine(&game);
    other.progress.flags[80] = 0;
    let again = Hand::new(&game, &disk);
    assert_eq!(again.player.progress().read[FIRST].len(), 1);
}

#[test]
fn native_progress_round_trip_keeps_unmapped_bits_and_game_files() {
    let mut installed = vec![0; 93_112];
    installed[0] = 0x40;
    installed[25_002] = 7; // The PC loader treats non-one replay bytes as locked.
    installed[25_016 + 4 * 129] = 1;
    installed[25_016 + 4 * 20] = 9;
    installed[25_016 + 4 * 80] = 10;
    installed[25_016 + 4 * 90] = 2;
    installed[29_112 + 64] = 0x40;
    installed[93_111] = 1;
    installed.extend(b"private tail");
    let code = sdt(&[
        f("M", &[N(5)]),
        f("GetGameFlag", &[N(130), R(1)]),
        f("SetGameFlag", &[N(200), R(1)]),
        f("SetGameFlag", &[N(201), N(-7)]),
        f("SetReplayNo", &[N(15)]),
        say("一", 511),
        say("二", 7),
    ]);
    let folder = game(&[(FIRST, code), ("EV_0301NIGHT", sdt(&[]))])
        .with(
            "crysirror-leaf.txt",
            b"music 99 10 5\nscripts 204 301\n".to_vec(),
        )
        .with("SYS.SAV", installed.clone());
    let game = open(folder);
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    let p = hand.player.progress();
    assert_eq!(p.heard.iter().copied().collect::<Vec<_>>(), [10]);
    assert_eq!((p.flag(20), p.endings(), p.flag(90)), (0, 0, 2));
    assert!(p.read[FIRST].contains(&1));
    assert!(p.replays.is_empty());
    assert!(disk.0.lock().unwrap().is_empty());
    begin(&mut hand);
    assert_eq!(hand.player.progress().flag(200), 1);
    hand.press(Input::Confirm);
    hand.rest(1000);
    let progress = &mut hand.player.engine.as_mut().unwrap().progress;
    progress
        .seen
        .extend(["v099999".into(), "h000000".into(), "v100000".into()]);
    progress
        .read
        .entry(FIRST.to_owned())
        .or_default()
        .extend([-1, 512]);
    progress
        .read
        .entry("NO_MAPPING".into())
        .or_default()
        .insert(17);
    hand.player.save_system().unwrap();
    let bytes = disk.0.lock().unwrap()["Sys.sav"].clone();
    assert_eq!(
        game.store.beside("Sys.sav", 1 << 20).unwrap().unwrap(),
        installed
    );
    assert_eq!(&bytes[93_111..], &installed[93_111..]);
    assert_eq!((bytes[0], bytes[12_499], bytes[12_500]), (0x40, 1, 0x80));
    assert_eq!((bytes[25_002], bytes[25_015]), (7, 1));
    assert_eq!(bytes[25_016 + 20 * 4], 9);
    assert_eq!(
        &bytes[25_016 + 201 * 4..25_016 + 202 * 4],
        &(-7i32).to_le_bytes()
    );
    assert_eq!(bytes[29_112 + 127], 1);
    assert_eq!(bytes[29_112 + 128], 0);
    let read = original::Shared::parse(&bytes).unwrap();
    assert_eq!(read.read.len(), 1000);
    assert_eq!(
        (read.flags[128], read.flags[129], read.flags[130]),
        (0, 1, 1)
    );
    assert!(read.seen.contains("h000000") && read.seen.contains("v099999"));
    assert!(!read.seen.contains("v100000"));
    assert!(read.replays.contains(&15));
    let again = Hand::new(&game, &disk);
    assert!(again.player.progress().read["NO_MAPPING"].contains(&17));
    assert!(again.player.progress().read["EV_0301NIGHT"].contains(&511));
    again.player.save_system().unwrap();
    assert_eq!(disk.0.lock().unwrap()["Sys.sav"], bytes);
    // A native-only copy also carries both heard pieces and the read row.
    disk.0.lock().unwrap().remove("system.json");
    let other = Hand::new(&game, &disk);
    assert_eq!(other.player.progress().flag(201), -7);
    assert_eq!(
        other
            .player
            .progress()
            .heard
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        [5, 10]
    );
    assert!(other.player.progress().read[FIRST].contains(&511));
    assert!(!other.player.progress().read.contains_key("NO_MAPPING"));
}

#[test]
fn lf_legacy_progress_migrates_and_external_replacement_is_left_alone() {
    let game = open(
        game(&[(FIRST, sdt(&[say("テスト", 1)]))])
            .with("crysirror-leaf.txt", b"music 5 10\nscripts 301\n".to_vec()),
    );
    let disk = Disk::default();
    let mut old = Hand::new(&game, &disk);
    old.player.start(None).unwrap();
    let p = &mut old.player.engine.as_mut().unwrap().progress;
    p.flags[129] = 1;
    p.heard.insert(5);
    p.flags[340] = -48;
    old.player.save_system().unwrap();
    disk.0.lock().unwrap().remove("Sys.sav");
    let migrated = Hand::new(&game, &disk);
    assert_eq!(migrated.player.progress().flag(128), 1);
    assert!(migrated.player.progress().heard.contains(&10));
    migrated.player.save_system().unwrap();
    let native = disk.0.lock().unwrap()["Sys.sav"].clone();
    assert_eq!(native.len(), 93_112);
    assert_eq!(original::Shared::parse(&native).unwrap().flags[340], -48);
    for path in ["Sys.sav", "system.json"] {
        let copy = Disk::default();
        *copy.0.lock().unwrap() = disk.0.lock().unwrap().clone();
        let mut player = Hand::new(&game, &copy).player;
        player.start(None).unwrap();
        player.engine.as_mut().unwrap().progress.flags[340] = 42;
        copy.0
            .lock()
            .unwrap()
            .insert(path.into(), b"external".to_vec());
        let before = copy.0.lock().unwrap().clone();
        assert!(
            player
                .save_system()
                .unwrap_err()
                .to_string()
                .contains("changed")
        );
        assert_eq!(*copy.0.lock().unwrap(), before);
    }
    for len in [0, 29_111, 29_113, 93_111] {
        disk.0
            .lock()
            .unwrap()
            .insert("Sys.sav".into(), native[..len].to_vec());
        assert!(
            crysirror_leaf::lf::Player::new(game.clone(), Box::new(disk.clone()), 0, false)
                .is_err()
        );
        assert_eq!(disk.0.lock().unwrap()["Sys.sav"], native[..len]);
    }
}

#[test]
fn lf_automatic_marks_publish_completed_lines_without_a_story_save() {
    let code = sdt(&[
        f("M", &[N(5)]),
        f("PlayBgmEx", &[N(1), N(10)]),
        f("VHFlag", &[N(0), N(10)]),
        f("SetReplayNo", &[N(3)]),
        f("SetFlag", &[N(81), N(1)]),
        say("一", 7),
        say("二", 8),
        say("三", 9),
    ]);
    let game = open(
        game(&[(FIRST, code)]).with("crysirror-leaf.txt", b"music 10 5\nscripts 301\n".to_vec()),
    );
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    hand.player.start(None).unwrap();
    hand.rest(1000);
    let until = |hand: &mut Hand, read_count: usize| {
        let timeout = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            hand.rest(17);
            let data = disk.0.lock().unwrap().get("Sys.sav").cloned();
            if let Some(bytes) = data {
                let decoded = original::Shared::parse(&bytes).unwrap();
                if decoded.read[0].len() == read_count && decoded.flags[81] == 1 {
                    break decoded;
                }
            }
            assert!(
                std::time::Instant::now() < timeout,
                "missing automatic LF progress"
            );
            std::thread::yield_now();
        }
    };
    let first = until(&mut hand, 0);
    assert!(first.seen.contains("v000010"));
    assert!(first.replays.contains(&3));
    assert_eq!(first.flags[80], 1);
    assert_eq!(&first.flags[128..130], &[0, 1]);
    hand.press(Input::Confirm);
    hand.rest(500);
    let second = until(&mut hand, 1);
    assert!(second.read[0].contains(&7));
    assert!(!second.read[0].contains(&8));
    assert_eq!(disk.0.lock().unwrap().len(), 1);
    hand.press(Input::Confirm);
    hand.rest(17);
    // A newer synchronous snapshot cancels any queued automatic write.
    hand.player.engine.as_mut().unwrap().progress.flags[201] = 18;
    hand.player.save_system().unwrap();
    hand.rest(500);
    let last = until(&mut hand, 2);
    assert_eq!(last.flags[201], 18);
    assert!(last.read[0].contains(&8));
    assert!(!last.read[0].contains(&9));
}

#[test]
fn lf_interrupted_system_write_preserves_the_story_slot_and_can_retry() {
    use crysirror_leaf::player::Store;
    use std::sync::Mutex;
    #[derive(Clone, Default)]
    struct FailOnce {
        disk: Disk,
        fail: Arc<Mutex<Option<&'static str>>>,
    }
    impl Store for FailOnce {
        fn read(&self, name: &str) -> anyhow::Result<Option<Vec<u8>>> {
            self.disk.read(name)
        }
        fn write(&self, name: &str, bytes: &[u8]) -> anyhow::Result<()> {
            let mut next = self.fail.lock().unwrap();
            if *next == Some(name) {
                *next = None;
                anyhow::bail!("full disk");
            }
            self.disk.write(name, bytes)
        }
    }
    let game = open(game(&[(FIRST, sdt(&[say("一", 7), say("二", 8)]))]));
    let store = FailOnce::default();
    let mut player =
        crysirror_leaf::lf::Player::new(game, Box::new(store.clone()), 7, false).unwrap();
    player.start(None).unwrap();
    for frame in 1..=60 {
        player.update(frame * 17, &[]).unwrap();
    }
    assert!(player.can_save());
    player.save(0).unwrap();
    let before = store.read("save00.json").unwrap().unwrap();
    for (i, path) in ["Sys.sav", "system.json"].into_iter().enumerate() {
        player.engine.as_mut().unwrap().progress.flags[201] = 31 + i as i32;
        *store.fail.lock().unwrap() = Some(path);
        player
            .update(1100 + i as u64 * 17, &[Input::QuickSave])
            .unwrap();
        assert!(store.fail.lock().unwrap().is_none());
        assert_eq!(store.read("save00.json").unwrap().unwrap(), before);
        assert_eq!(player.screen(), Screen::Game);
        assert!(player.can_save());
    }
    player.save(0).unwrap();
    assert_ne!(store.read("save00.json").unwrap().unwrap(), before);
    let data = store.read("Sys.sav").unwrap().unwrap();
    assert_eq!(original::Shared::parse(&data).unwrap().flags[201], 32);

    player
        .export_original(0, sample_time(), &thumbnail())
        .unwrap();
    let pc_before = store.read("save_00.sav").unwrap().unwrap();
    let mut changed = thumbnail();
    changed.rgba[0] = 1;
    for (i, path) in ["Sys.sav", "system.json", "save_00.sav"]
        .into_iter()
        .enumerate()
    {
        player.engine.as_mut().unwrap().progress.flags[201] = 41 + i as i32;
        *store.fail.lock().unwrap() = Some(path);
        let err = player
            .export_original(0, sample_time(), &changed)
            .unwrap_err();
        assert!(err.to_string().contains("full disk"), "{err:#}");
        assert_eq!(store.read("save_00.sav").unwrap().unwrap(), pc_before);
        assert_eq!(
            player.image(&Asset::Saved(0)).unwrap().unwrap(),
            thumbnail()
        );
    }
    player.export_original(0, sample_time(), &changed).unwrap();
    assert_eq!(player.image(&Asset::Saved(1)).unwrap().unwrap(), changed);
    let data = store.read("save_00.sav").unwrap().unwrap();
    assert_eq!(original::Save::parse(&data).unwrap().head.picture, changed);
}

fn sample_time() -> crysirror_core::service::CivilTime {
    crysirror_core::service::CivilTime {
        client: crysirror_core::state::ClientId(7),
        unix_ms: 0,
        utc_offset_seconds: 0,
        year: 2005,
        month: 1,
        day: 28,
        hour: 21,
        minute: 7,
        second: 30,
        millisecond: 999,
    }
}

fn thumbnail() -> crysirror_leaf::image::Image {
    crysirror_leaf::image::Image {
        width: 80,
        height: 60,
        rgba: [50, 100, 200, 255].repeat(80 * 60),
    }
}

#[test]
fn lf_native_export_reenters_the_call_with_its_stack_and_history() {
    use common::older::{i, mark};
    let code = [
        f("B", &[N(0), N(10), N(0), N(0)]),
        f("C", &[N(1), N(1), N(1)]),
        f("M", &[N(5)]),
        f("SEP", &[N(2), N(7), N(-1), N(1), N(100)]),
        f("Mov2", &[R(4), N(77)]),
        i(35, &[1]),
        f("SetFlag", &[N(60), R(4)]),
        say("戻った。", 3),
        f("GameEnd", &[]),
        mark("1"),
        say("最初。", 1),
        f("AddMessage2", &[A::S("続き。"), N(2)]),
        i(36, &[]),
    ];
    let script = sdt(&code);
    let pc = |n| place_of(&script, &code, n);
    let game = open(game(&[(FIRST, script.clone())]));
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    hand.player.start(None).unwrap();
    hand.rest(2000);
    hand.player
        .export_original(0, sample_time(), &thumbnail())
        .unwrap();
    let first = disk.0.lock().unwrap()["save_00.sav"].clone();
    let slot = original::Save::parse(&first).unwrap();
    assert_eq!(first.len(), 30952);
    assert_eq!(
        &first[8..24],
        &[213, 7, 1, 0, 5, 0, 28, 0, 21, 0, 7, 0, 30, 0, 231, 3]
    );
    assert_eq!(&first[56..59], &[200, 100, 50]);
    assert_eq!(slot.head.picture, thumbnail());
    assert_eq!(
        &first[original::HEAD..original::HEAD + 4],
        &1i32.to_le_bytes()
    );
    let block = original::HEAD + 4;
    assert_eq!(&first[block..block + 4], &(pc(10) + 1).to_le_bytes());
    let pointer = original::HEAD + 4 * (256 + 512 + 50 + 5);
    assert_eq!(&first[pointer..pointer + 8], &[0, 0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(slot.at, pc(10) as usize);
    assert_eq!(slot.blocks, [1, 0]);
    assert_eq!(slot.registers[4], 77);
    assert_eq!(slot.stack, [pc(6)]);
    assert_eq!(slot.text, "");
    assert_eq!(slot.head.line, "最初。");
    assert_eq!(slot.characters[0].pose, 1);
    assert_eq!(slot.sounds, [[2, 7, 100]]);
    assert_eq!(slot.music[0][1], 5);
    hand.player.load(100).unwrap();
    hand.rest(1000);
    assert_eq!(hand.player.engine.as_ref().unwrap().pages().len(), 1);
    hand.press(Input::Confirm);
    hand.rest(1000);
    hand.player.save(0).unwrap();
    hand.player.load(0).unwrap();
    hand.player
        .export_original(0, sample_time(), &thumbnail())
        .unwrap();
    let second = disk.0.lock().unwrap()["save_00.sav"].clone();
    let slot = original::Save::parse(&second).unwrap();
    assert_eq!(slot.at, pc(11) as usize);
    assert_eq!(slot.text, "最初。");
    let mut reopened = Hand::new(&game, &disk);
    reopened.player.load(100).unwrap();
    reopened.rest(1000);
    assert_eq!(reopened.player.engine.as_ref().unwrap().pages().len(), 1);
    assert!(reopened.text().contains("最初。続き。"));
    reopened.press(Input::Confirm);
    reopened.rest(1000);
    assert_eq!(reopened.player.progress().flag(60), 77);
    assert!(reopened.text().contains("戻った。"));
}

#[test]
fn lf_native_choices_and_scheduled_map_events_survive_reload() {
    let code = [
        f("SetMapEvent", &[N(1), N(3), N(0), A::S("MEET")]),
        say("どっち？", 1),
        f("SetSelectMes", &[A::S("右")]),
        f("SetSelectMes", &[A::S("左")]),
        f("SetSelect", &[R(4)]),
        f("SetFlag", &[N(60), R(4)]),
        f("SetFlag", &[N(4), N(1)]),
        f("SetFlag", &[N(3), N(5)]),
    ];
    let game = open(game(&[
        (FIRST, sdt(&code)),
        ("MEET", sdt(&[say("やあ。", 1)])),
    ]));
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    hand.player.start(None).unwrap();
    hand.rest(1000);
    hand.press(Input::Confirm);
    hand.rest(1000);
    hand.player
        .export_original(7, sample_time(), &thumbnail())
        .unwrap();
    let bytes = disk.0.lock().unwrap()["save_07.sav"].clone();
    let slot = original::Save::parse(&bytes).unwrap();
    assert_eq!(slot.choices.len(), 2);
    assert_eq!(slot.text, "どっち？");
    assert_eq!(slot.scheduled[0].script, "MEET.sdt");
    assert!(slot.map.is_none());
    let mut again = Hand::new(&game, &disk);
    again.press(Input::Down);
    again.press(Input::Confirm);
    assert!(again.text().contains("PC08"));
    again.player.load(100).unwrap();
    again.rest(1000);
    assert!(again.text().contains("２．左"));
    again.press(Input::Down);
    again.press(Input::Confirm);
    again.rest(5000);
    assert_eq!(again.player.progress().flag(60), 1);
    assert_eq!(again.player.engine.as_ref().unwrap().meetings().len(), 2);
    again
        .player
        .export_original(9, sample_time(), &thumbnail())
        .unwrap();
    let bytes = disk.0.lock().unwrap()["save_09.sav"].clone();
    let map = original::Save::parse(&bytes).unwrap();
    assert_eq!(map.map.unwrap().len(), 2);
    assert!(map.scheduled.is_empty());
    again.player.load(101).unwrap();
    again.rest(1000);
    again.player.engine.as_mut().unwrap().visit(0);
    again.rest(1000);
    assert!(again.text().contains("やあ。"));
}

#[test]
fn lf_native_export_preserves_installed_and_changed_or_unsupported_slots() {
    let code = [
        say("今。", 1),
        f("SetBmp", &[N(3), N(0), A::S("v000020.tga"), N(9)]),
        f("SetBmpMove", &[N(3), N(65536), N(0)]),
        say("後。", 2),
    ];
    let script = sdt(&code);
    let installed = save(&Kept {
        script: FIRST,
        at: place_of(&script, &code, 0),
        text: "",
        choices: &[],
        map: &[],
    });
    let game = open(game(&[(FIRST, script)]).with("save_00.sav", installed.clone()));
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    hand.player.start(None).unwrap();
    hand.rest(1000);
    let mut bad = thumbnail();
    bad.rgba.pop();
    assert!(hand.player.export_original(0, sample_time(), &bad).is_err());
    assert!(!disk.0.lock().unwrap().contains_key("save_00.sav"));
    hand.player
        .export_original(0, sample_time(), &thumbnail())
        .unwrap();
    assert_eq!(
        game.store.beside("save_00.sav", 1 << 20).unwrap().unwrap(),
        installed
    );
    let original = disk.0.lock().unwrap()["save_00.sav"].clone();
    disk.0
        .lock()
        .unwrap()
        .insert("save_00.sav".into(), installed.clone());
    assert!(
        hand.player
            .export_original(0, sample_time(), &thumbnail())
            .is_err()
    );
    assert!(hand.player.load(101).is_err());
    assert!(hand.text().contains("今。"));
    assert_eq!(disk.0.lock().unwrap()["save_00.sav"], installed);
    disk.0
        .lock()
        .unwrap()
        .insert("save_00.sav".into(), original.clone());
    hand.press(Input::Confirm);
    hand.rest(1000);
    assert!(hand.text().contains("後。"));
    assert!(
        hand.player
            .export_original(0, sample_time(), &thumbnail())
            .is_err()
    );
    assert_eq!(disk.0.lock().unwrap()["save_00.sav"], original);
    hand.player.save(0).unwrap();
    assert!(original::Save::parse(&original[..original.len() - 1]).is_err());
    let mut wrong = original;
    wrong.push(0);
    assert!(original::Save::parse(&wrong).is_err());
}

#[test]
fn lf_native_bitmaps_keep_script_coordinates_and_draw_parameters() {
    let code = [
        f("SetBmp", &[N(3), N(0), A::S("v000020.tga"), N(9)]),
        f(
            "SetBmpEx",
            &[N(4), N(2), A::S("v000020.tga"), N(12), N(-1), N(1)],
        ),
        f("SetBmpParam", &[N(3), N(11), N(128)]),
        f("SetBmpRevParam", &[N(3), N(0x10)]),
        f("SetBmpBright", &[N(3), N(120), N(122), N(124)]),
        f(
            "SetBmpPos",
            &[N(3), N(-5), N(11), N(1), N(2), N(200), N(210)],
        ),
        f("SetBmpZoom", &[N(3), N(-1), N(-2), N(120), N(150)]),
        f("SetBmpZoom2", &[N(3), N(11), N(12), N(32)]),
        say("重ねる。", 1),
    ];
    let game = open(game(&[(FIRST, sdt(&code))]));
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    hand.player.start(None).unwrap();
    hand.rest(1000);
    hand.player.save(5).unwrap();
    hand.player.load(5).unwrap();
    hand.player
        .export_original(0, sample_time(), &thumbnail())
        .unwrap();
    let slot = original::Save::parse(&disk.0.lock().unwrap()["save_00.sav"]).unwrap();
    assert_eq!(slot.slots.len(), 2);
    let first = &slot.slots[0];
    assert_eq!(
        (first.number, first.layer, first.depth, first.tone),
        (3, 9, 0, -1)
    );
    assert_eq!(
        (first.blend, first.light, first.mirror),
        ([11, 128], [120, 122, 124], 16)
    );
    assert_eq!(
        (first.at, first.size, first.part, first.zoom),
        ([-1, -2], [120, 150], [1, 2, 200, 210], [11, 12, 32])
    );
    let second = &slot.slots[1];
    assert_eq!((second.number, second.depth, second.tone), (4, 3, 1));
    assert_eq!(second.size, [800, 600]);
    hand.player.load(100).unwrap();
    hand.rest(1000);
    hand.player
        .export_original(1, sample_time(), &thumbnail())
        .unwrap();
    let again = original::Save::parse(&disk.0.lock().unwrap()["save_01.sav"]).unwrap();
    assert_eq!(again.slots, slot.slots);
}

#[test]
fn lf_native_script_choices_retain_flags_and_use_stems() {
    let code = [
        f(
            "SetSelectMesEx",
            &[A::S("進む"), A::S("NEXT.SDT"), N(59), N(7)],
        ),
        f("SetSelectEx", &[]),
    ];
    let game = open(game(&[
        (FIRST, sdt(&code)),
        ("NEXT", sdt(&[say("次。", 1)])),
    ]));
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    hand.player.start(None).unwrap();
    hand.rest(1000);
    hand.player
        .export_original(1, sample_time(), &thumbnail())
        .unwrap();
    let bytes = disk.0.lock().unwrap()["save_01.sav"].clone();
    let native = original::Save::parse(&bytes).unwrap();
    assert_eq!(native.choices[0].1.as_deref(), Some("NEXT"));
    assert_eq!(native.choice_flags, [[59, 7]]);
    hand.player.load(100).unwrap();
    hand.rest(500);
    hand.press(Input::Confirm);
    hand.rest(500);
    assert!(hand.text().contains("次。"));
    let mut mismatched = native;
    mismatched.at = 0;
    assert!(Engine::restore(&mismatched, &game, 3).is_err());
    let mut bad = bytes.clone();
    let pc = original::HEAD + 4 * (256 + 512 + 50);
    bad[pc + 24] = 3;
    assert!(original::Save::parse(&bad).is_err());
    // Win32 selection window starts just before its 8 strings.
    let choice = bytes
        .windows(12)
        .position(|part| part == [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0])
        .unwrap();
    let mut bad = bytes;
    bad[choice + 8] = 9;
    assert!(original::Save::parse(&bad).is_err());
}
