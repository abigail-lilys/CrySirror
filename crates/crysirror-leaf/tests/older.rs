// SPDX-License-Identifier: MPL-2.0
//! The older generation on constructed scripts.
mod common;

use common::older::{
    A, A::F, A::N, A::R, Disk, Hand, S, drawn, engine, f, flat, game as folder, go, i, mark, names,
    open, pass, say, sdt, settle, text, when,
};
use crysirror_leaf::{
    engine::{Request, Skip, Voice},
    host::Story,
    lf::{
        Game,
        engine::{Engine, Progress, Wait},
        functions,
        player::Screen,
        program::Program,
        survey,
        vm::{Event, Machine},
    },
    player::{Input, Order},
    scene::{Asset, Layer, Paint},
};
use std::sync::Arc;

const FIRST: &str = "EV_0301MORNING";

/// A game whose first day begins with this script.
fn game(code: &[Vec<S>]) -> Arc<Game> {
    open(folder(&[(FIRST, sdt(code))]))
}

/// The flags that a script sets, one after the other.
fn flags(code: &[Vec<S>]) -> Vec<(i32, i32)> {
    let program = Program::parse("a", &sdt(code)).unwrap();
    let mut machine = Machine::new(&program, 1).unwrap();
    let mut out = Vec::new();
    loop {
        match machine.run(&program).unwrap() {
            Event::End => return out,
            Event::Call(number, arguments, _) => {
                assert_eq!(functions::by_number(number).unwrap().name, "SetFlag");
                let value = |index: usize| match &arguments[index] {
                    crysirror_leaf::lf::program::Argument::Number(source) => {
                        machine.number(*source)
                    }
                    crysirror_leaf::lf::program::Argument::Formula(text) => {
                        machine.formula(text).unwrap()
                    }
                    other => panic!("{other:?}"),
                };
                out.push((value(0), value(1)));
            }
            Event::Frames(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

fn set(register: u8, value: i32) -> Vec<S> {
    i(3, &[&[register][..], &value.to_le_bytes()].concat())
}

fn flag(index: i32, value: A) -> Vec<S> {
    f("SetFlag", &[N(index), value])
}

#[test]
fn programs_calculate_and_jump() {
    let mut looped = i(10, &[2]);
    looped.push(S::To("again"));
    let code = [
        set(1, 7),
        set(2, 3),
        flag(1, F("(Reg1 + 2) * reg2 - -4 % 3")),
        // 7 * 3 + 5, the way the compiler writes it: 13 bytes, two registers, "multiply",
        // a value, "add".
        i(32, &[3, 13, 0, 1, 1, 1, 2, 2, 8, 0, 5, 0, 0, 0, 2, 6]),
        flag(7, R(3)),
        mark("again"),
        flag(2, R(2)),
        looped,
        i(35, &[9]),
        flag(3, R(1)),
        when(1, 8, "done"),
        flag(4, N(0)),
        mark("done"),
        i(33, &[]),
        set(1, 1),
        i(34, &[]),
        flag(5, R(1)),
        i(15, &[1]),
        flag(6, R(1)),
        go("end"),
        mark("9"),
        i(12, &[1]),
        i(36, &[]),
        mark("end"),
    ];
    let wanted = [
        (1, 28),
        (7, 26),
        (2, 3),
        (2, 2),
        (2, 1),
        (2, 0),
        (3, 8),
        (5, 8),
        (6, -8),
    ];
    assert_eq!(flags(&code), wanted);
}

#[test]
fn broken_programs_do_not_crash() {
    let code = [
        set(1, 7),
        f("B", &[N(1), N(10)]),
        say("ああ\\kいい", 1),
        f("C", &[N(1), N(1), N(1)]),
        f("SetSelectMes", &[A::S("はい")]),
        f("SetSelect", &[R(1)]),
        when(1, 0, "x"),
        mark("x"),
    ];
    let good = sdt(&code);
    for cut in [0, 3, 700, 1031, good.len() - 1] {
        let parsed = Program::parse("a", &good[..cut]);
        assert!(parsed.is_err() || cut + 1 == good.len(), "{cut}");
    }
    let unknown = [f("K", &[]), i(9999, &[])];
    let game = game(&unknown);
    let mut engine = engine(&game);
    settle(&mut engine, &game);
    engine.go_on();
    let error = engine.update(&game, 17).unwrap_err();
    assert!(format!("{error:#}").contains("function 9999"), "{error:#}");
    // Any byte may be wrong.
    let base = folder(&[]);
    for at in 1032..good.len() {
        for value in [0, 1, 0x7f, 0xff] {
            let mut bad = good.clone();
            bad[at] = value;
            let mut files = base.clone();
            let name = format!("{FIRST}.sdt");
            let scripts = common::older::kcap(&[(&name, &bad, false)]);
            files.data.insert("sdt.pak".to_owned(), scripts);
            let game = open(files);
            let mut engine = Engine::new(&game, None, Progress::default(), 1).unwrap();
            for _ in 0..40 {
                if engine.ended() || engine.update(&game, 100).is_err() {
                    break;
                }
                engine.go_on();
                engine.choose(0);
                engine.visit(0);
                engine.movie_done();
                let _ = engine
                    .stage()
                    .layers(engine.now(), &|_| Some([800.0, 600.0]));
            }
        }
    }
}

#[test]
fn a_page_is_typed_and_goes_on() {
    let game = game(&[
        f("VV", &[N(2), N(-1), N(-1), N(1)]),
        say("*nf君、\\kおはよう。", 1),
        f("AddMessage2", &[A::S("さて。"), N(2)]),
        say("二", 2),
    ]);
    let mut engine = engine(&game);
    settle(&mut engine, &game);
    let voice = Voice {
        scene: 301,
        line: 1,
        who: 2,
    };
    let requests = engine.take_requests();
    assert!(
        matches!(&requests[..], [Request::Voice(speech)] if speech.voice == voice),
        "{requests:?}"
    );
    assert_eq!(Game::voice_name(voice), "K000000301_001002");
    assert!(engine.mark().is_none());
    engine.go_on();
    let first = text(&engine);
    assert!(engine.mark().is_some());
    assert_eq!(first, "貴明君、", "the usual name, and the rest waits");
    engine.go_on();
    pass(&mut engine, &game, 60);
    assert!(text(&engine).ends_with("おはよう。"));
    engine.go_on();
    settle(&mut engine, &game);
    pass(&mut engine, &game, 60);
    assert!(
        text(&engine).ends_with("おはよう。さて。"),
        "{}",
        text(&engine)
    );
    assert_eq!(engine.pages().len(), 1);
    assert_eq!(engine.pages()[0].voices, [voice]);
    engine.go_on();
    settle(&mut engine, &game);
    assert!(engine.progress.read[FIRST].contains(&1));
    // What was read is skipped, the rest is not.
    let progress = std::mem::take(&mut engine.progress);
    let mut again = Engine::new(&game, None, progress, 1).unwrap();
    again.skip = Skip::Read;
    settle(&mut again, &game);
    pass(&mut again, &game, 10);
    assert_eq!(text(&again).chars().next(), Some('二'));
    // The last text of a script counts as well once the script is over.
    again.go_on();
    again.go_on();
    settle(&mut again, &game);
    assert!(again.progress.read[FIRST].contains(&2));
}

#[test]
fn days_go_by_with_calendar_and_map() {
    let morning = [say("朝。", 1), flag(4, N(1)), flag(3, N(4))];
    let after = [
        f("SetMapEvent", &[N(1), N(3), N(0), A::S("MEET")]),
        flag(4, N(1)),
    ];
    let meet = [say("やあ。", 1), flag(4, N(1))];
    let night = [f("SkipDate", &[N(3), N(4)]), flag(4, N(1))];
    let game = open(folder(&[
        (FIRST, sdt(&morning)),
        ("EV_0301AFTER_SCHOOL", sdt(&after)),
        ("MEET", sdt(&meet)),
        ("EV_0301NIGHT", sdt(&night)),
        ("EV_0304MORNING", sdt(&[say("四日。", 1), flag(4, N(1))])),
    ]));
    let mut engine = engine(&game);
    settle(&mut engine, &game);
    engine.go_on();
    engine.go_on();
    settle(&mut engine, &game);
    assert_eq!(engine.wait(), Some(&Wait::Map));
    assert!(engine.clock().is_some(), "the clock turns first");
    let people = |engine: &Engine| {
        let meetings = engine.meetings().iter();
        meetings.map(|one| (one.who, one.place)).collect::<Vec<_>>()
    };
    assert_eq!(people(&engine), [(1, 3), (0, 0)]);
    assert!(engine.can_save());
    let saved = engine.save().unwrap();
    pass(&mut engine, &game, 300);
    assert!(engine.clock().is_none());
    engine.visit(5);
    engine.visit(0);
    settle(&mut engine, &game);
    pass(&mut engine, &game, 60);
    assert_eq!(text(&engine), "やあ。");
    engine.go_on();
    settle(&mut engine, &game);
    // Home, the night, and the day that the night's script names.
    let card = engine.calendar().unwrap().date;
    assert_eq!((card.month, card.day), (3, 4));
    engine.go_on();
    settle(&mut engine, &game);
    pass(&mut engine, &game, 60);
    assert_eq!(text(&engine), "四日。");
    engine.go_on();
    // That day has nothing but the way home.
    settle(&mut engine, &game);
    assert_eq!(people(&engine), [(0, 0)]);
    engine.visit(0);
    settle(&mut engine, &game);
    assert!(engine.ended(), "no script follows");

    // Going home leads to the night, too.
    let mut engine = Engine::load(&saved, &game, Progress::default()).unwrap();
    assert_eq!(people(&engine), [(1, 3), (0, 0)]);
    engine.visit(1);
    settle(&mut engine, &game);
    assert_eq!(engine.wait(), Some(&Wait::Calendar));
}

#[test]
fn choices_flags_and_saves() {
    let code = [
        f("M", &[N(5)]),
        f("SEP", &[N(2), N(7), N(-1), N(1), N(100)]),
        say("どっち？", 1),
        f("SetSelectMes", &[A::S("右"), N(-1), N(-1), N(-1)]),
        f("SetSelectMes", &[A::S("左"), N(-1), N(-1), N(-1)]),
        f("SetSelect", &[R(4)]),
        when(4, 1, "left"),
        say("右です。", 2),
        go("end"),
        mark("left"),
        f("SetFlag", &[N(81), N(1)]),
        f("SetSelectMesEx", &[A::S("次"), A::S("NEXT.sdt")]),
        f("SetSelectEx", &[]),
        mark("end"),
    ];
    let game = open(folder(&[
        (FIRST, sdt(&code)),
        ("NEXT", sdt(&[say("次の本。", 1), f("GameEnd", &[])])),
    ]));
    let mut engine = engine(&game);
    settle(&mut engine, &game);
    let sound = Request::Sound {
        channel: Some(2),
        sound: 7,
        volume: 100,
        fade: 0,
        looping: true,
    };
    let music = Request::Music {
        piece: 5,
        volume: 255,
        fade: 0,
        looping: true,
    };
    assert_eq!(engine.take_requests(), [music.clone(), sound.clone()]);
    engine.go_on();
    engine.go_on();
    settle(&mut engine, &game);
    let texts = |engine: &Engine| -> Vec<String> {
        let choices = engine.choices().iter();
        choices.map(|choice| choice.text.clone()).collect()
    };
    assert_eq!(texts(&engine), ["右", "左"]);
    let saved = engine.save().unwrap();
    engine.choose(0);
    settle(&mut engine, &game);
    pass(&mut engine, &game, 60);
    assert_eq!(text(&engine), "右です。");

    let mut engine = Engine::load(&saved, &game, Progress::default()).unwrap();
    assert_eq!(engine.take_requests(), [music, sound]);
    assert_eq!(texts(&engine), ["右", "左"]);
    engine.choose(9);
    engine.choose(1);
    settle(&mut engine, &game);
    assert_eq!(texts(&engine), ["次"]);
    assert_eq!(engine.progress.endings(), 1, "all stories share it");
    engine.choose(0);
    settle(&mut engine, &game);
    pass(&mut engine, &game, 60);
    assert_eq!(text(&engine), "次の本。");
    engine.go_on();
    settle(&mut engine, &game);
    assert!(engine.ended());
    for cut in [0, 10, saved.len() / 2, saved.len() - 1] {
        assert!(Engine::load(&saved[..cut], &game, Progress::default()).is_err());
    }
}

#[test]
fn pictures_and_characters_change_over_time() {
    let game = game(&[
        f("CW", &[N(2), N(1), N(2)]),
        f("B", &[N(1), N(10), N(0), N(20)]),
        say("一", 1),
        f("C", &[N(1), N(1), N(0), N(1), N(-1), N(-1), N(-1), N(10)]),
        f("CP", &[N(1), N(2)]),
        f("CL", &[N(1), N(1), N(10)]),
        f("CR", &[N(2)]),
        say("二", 2),
        f("V", &[N(128 + 5), N(1), N(0), N(20)]),
        f("SetBmp", &[N(3), N(0), A::S("v000020.tga"), N(9)]),
        f("SetBmpZoom", &[N(3), N(64), N(0), N(320), N(224)]),
        f("SetBmpParam", &[N(3), N(11), N(128)]),
        f("Z", &[N(200), N(150), N(400), N(300), N(20), N(0)]),
        say("三", 3),
    ]);
    let mut engine = engine(&game);
    pass(&mut engine, &game, 10);
    // Both pictures are there while one becomes the other; the character comes along.
    let layers = drawn(&engine, &game);
    let all = flat(&layers);
    assert!(names(&all).contains(&"b010000.bmp".to_owned()), "{all:?}");
    assert!(names(&all).contains(&"c00200001.tga".to_owned()));
    settle(&mut engine, &game);
    assert_eq!(engine.progress.seen.len(), 0);
    engine.go_on();
    engine.go_on();
    pass(&mut engine, &game, 12);
    let moving = drawn(&engine, &game);
    let place = |layers: &[Layer], name: &str| {
        let all = flat(layers);
        let named = |layer: &&&Layer| names(&[**layer]) == [name];
        all.iter().find(named).map(|layer| layer.rect[0])
    };
    let first = place(&moving, "c00100001.tga").unwrap();
    assert!((-500.0..100.0).contains(&first), "{first}");
    settle(&mut engine, &game);
    let there = drawn(&engine, &game);
    assert_eq!(place(&there, "c00100002.tga"), Some(300.0), "in the middle");
    assert_eq!(place(&there, "c00100001.tga"), None);
    assert_eq!(place(&there, "c00200001.tga"), None, "it has gone");
    engine.go_on();
    engine.go_on();
    pass(&mut engine, &game, 10);
    let changing = drawn(&engine, &game);
    let masks = |layers: &[Layer]| {
        flat(layers)
            .iter()
            .any(|layer| layer.filter.pattern.is_some())
    };
    assert!(masks(&changing), "a pattern leads the change");
    settle(&mut engine, &game);
    assert!(engine.progress.seen.contains("v000010"));
    let last = drawn(&engine, &game);
    assert!(!masks(&last));
    let all = flat(&last);
    assert_eq!(names(&all), ["v000010.tga", "v000020.tga"]);
    let part = all.iter().find_map(|layer| match &layer.paint {
        Paint::Image { part, .. } => Some(*part),
        _ => None,
    });
    assert_eq!(part, Some([200.0, 150.0, 400.0, 300.0]));
    let slot = all.last().unwrap();
    assert_eq!(slot.rect, [80.0, 0.0, 400.0, 300.0]);
    assert!((slot.opacity - 0.5).abs() < 0.01);
    let problems: Vec<_> = engine.problems.iter().collect();
    assert_eq!(problems, ["SetBmpParam is not quite the original's"]);
}

#[test]
fn effects_take_their_time() {
    let game = game(&[
        f("B", &[N(0), N(10), N(0), N(0)]),
        f("Q", &[N(1), N(16), N(10), N(0)]),
        f("F", &[N(255), N(255), N(255), N(5), N(5)]),
        f("FO", &[]),
        f("FI", &[]),
        f("PFO", &[N(5), N(10)]),
        f("PFI", &[N(5), N(10)]),
        f("SetNoise", &[N(1), N(64), N(10)]),
        f("LF", &[N(1), N(0), N(30)]),
        f("SetSakura", &[N(32), N(1), N(1)]),
        f("WaitFrame", &[N(30)]),
        f("StopSakura", &[]),
        f("SetTextFormat", &[N(0), N(20), N(100), N(100), N(300)]),
        f("SetTextEx", &[A::S("手紙")]),
        f("SetTextEx", &[A::S("つづき")]),
        f("SetWarp", &[N(1), N(1), N(10), N(1)]),
        f("SetMovie", &[N(2)]),
        f("SetAvi", &[N(0), N(4), N(400), N(300), A::S("small.avi")]),
        f("WaitAvi", &[]),
        say("終", 1),
    ]);
    let mut engine = engine(&game);
    let mut brightest = 0;
    let mut waits = std::collections::BTreeSet::new();
    for _ in 0..3000 {
        pass(&mut engine, &game, 1);
        let sizes = |asset: &Asset| (*asset != Asset::Flake).then_some([800.0, 600.0]);
        let layers = engine.stage().layers(engine.now(), &sizes).concat();
        brightest = brightest.max(layers.len());
        match engine.wait() {
            Some(Wait::Note(..)) => engine.go_on(),
            Some(Wait::Movie) => {
                waits.insert("movie");
                engine.movie_done();
            }
            Some(Wait::Film(number)) => {
                waits.insert("film");
                let number = *number;
                engine.films.remove(&number);
            }
            Some(Wait::Weather) => {
                waits.insert("weather");
            }
            Some(Wait::Page) => break,
            _ => {}
        }
    }
    assert_eq!(engine.wait(), Some(&Wait::Page));
    assert_eq!(
        waits.into_iter().collect::<Vec<_>>(),
        ["film", "movie", "weather"]
    );
    assert!(brightest >= 3);
    let notes: Vec<_> = engine.notes().map(|note| (&*note.text, note.at)).collect();
    assert_eq!(notes[0], ("手紙", [100.0, 100.0]));
    assert!(notes[1].0 == "つづき" && notes[1].1[1] > 100.0);
    assert!(engine.stage().weather.is_none());
    let problems: Vec<_> = engine.problems.iter().map(String::as_str).collect();
    assert_eq!(problems, ["SetWarp is not quite the original's"]);
}

#[test]
fn every_screen_opens_and_closes() {
    let code = [
        f("M", &[N(5)]),
        f("V", &[N(0), N(1), N(0), N(0)]),
        f("SetFlag", &[N(81), N(1)]),
        f("SetReplayNo", &[N(1)]),
        say("一行目。", 1),
        say("二行目。", 2),
        f("GameEnd", &[]),
    ];
    let scene = [say("思い出。", 1)];
    let game = open(folder(&[
        (FIRST, sdt(&code)),
        ("800000010", sdt(&scene)),
        ("800000020", sdt(&scene)),
    ]));
    let disk = Disk::default();
    let mut hand = Hand::new(&game, &disk);
    assert!(hand.text().contains("ToHeart2"));
    assert!(!hand.text().contains("おまけ"), "nothing was seen yet");
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Names);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Game);
    hand.rest(2000);
    assert!(hand.text().contains("一行目。"));
    // Menu, saving over what is there, and back.
    hand.press(Input::Cancel);
    assert_eq!(hand.player.screen(), Screen::Menu);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Save(0));
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert!(hand.text().contains("セーブしました"));
    assert!(hand.text().contains("3月1日"));
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Ask(1, true));
    hand.press(Input::Cancel);
    hand.press(Input::Cancel);
    assert_eq!(hand.player.screen(), Screen::Menu);
    hand.press(Input::Cancel);
    hand.press(Input::Confirm);
    hand.rest(2000);
    assert!(hand.text().contains("二行目。"));
    // Older pages.
    hand.press(Input::Up);
    hand.press(Input::Up);
    assert_eq!(hand.player.screen(), Screen::Log(1));
    assert!(hand.text().contains("一行目。"));
    hand.press(Input::Cancel);
    // Loading goes back to the first line.
    hand.press(Input::Cancel);
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Load(0));
    // The newest one is selected.
    hand.press(Input::Confirm);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Game);
    hand.rest(2000);
    assert!(hand.text().contains("一行目。"));
    hand.press(Input::HideText);
    assert!(!hand.text().contains("一行目。"));
    hand.press(Input::Confirm);
    hand.press(Input::Confirm);
    hand.rest(2000);
    hand.press(Input::Confirm);
    hand.rest(2000);
    assert_eq!(hand.player.screen(), Screen::Title, "the story is over");

    // What was seen outlives the session.
    let mut hand = Hand::new(&game, &disk);
    assert!(hand.text().contains("おまけ"));
    hand.press(Input::Down);
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Settings);
    for _ in 0..8 {
        hand.press(Input::Confirm);
        hand.press(Input::Down);
    }
    hand.press(Input::Cancel);
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Extras);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Album(0));
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::View(0, 0));
    hand.press(Input::Confirm);
    assert_eq!(
        hand.player.screen(),
        Screen::Album(0),
        "one version was seen"
    );
    hand.press(Input::Cancel);
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Music);
    hand.player.take_orders();
    hand.press(Input::Confirm);
    let orders = hand.player.take_orders();
    let plays = |order: &Order| matches!(order, Order::Play(Request::Music { piece: 5, .. }));
    assert!(orders.iter().any(plays));
    hand.press(Input::Cancel);
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Replays);
    assert!(hand.text().contains("シーン 1") && hand.text().contains("？？？"));
    hand.press(Input::Confirm);
    assert_eq!(hand.player.screen(), Screen::Game);
    hand.rest(1000);
    assert!(!hand.player.can_save());
    hand.press(Input::Confirm);
    hand.rest(500);
    assert_eq!(hand.player.screen(), Screen::Replays);
    hand.press(Input::Cancel);
    hand.press(Input::Cancel);
    assert_eq!(hand.player.screen(), Screen::Title);
    hand.player.take_orders();
    hand.press(Input::Up);
    hand.press(Input::Confirm);
    let orders = hand.player.take_orders();
    assert!(orders.iter().any(|order| matches!(order, Order::Quit)));
}

#[test]
fn choices_and_the_map_are_picked_by_hand() {
    let morning = [
        f("SetSelectMes", &[A::S("行く"), N(-1), N(-1), N(-1)]),
        f("SetSelectMes", &[A::S("行かない"), N(-1), N(-1), N(-1)]),
        f("SetSelect", &[R(4)]),
        f("SetMapEvent", &[N(1), N(3), N(0), A::S("MEET")]),
        flag(4, N(1)),
        flag(3, N(5)),
    ];
    let game = open(folder(&[
        (FIRST, sdt(&morning)),
        ("MEET", sdt(&[say("やあ。", 1)])),
    ]));
    let mut hand = Hand::new(&game, &Disk::default());
    hand.press(Input::Confirm);
    hand.press(Input::Confirm);
    hand.rest(200);
    let text = hand.text();
    assert!(
        text.contains("１．行く") && text.contains("２．行かない"),
        "{text}"
    );
    hand.press(Input::Down);
    hand.press(Input::Confirm);
    hand.rest(400);
    let time = hand.text();
    assert!(time.contains(':'), "the clock: {time}");
    hand.rest(4000);
    assert!(hand.text().contains("帰宅"));
    assert!(hand.player.can_save());
    hand.player.save(2).unwrap();
    hand.press(Input::Point([60.0, 150.0]));
    hand.press(Input::Click([60.0, 150.0]));
    hand.rest(1000);
    assert!(hand.text().contains("やあ。"));
    hand.player.load(2).unwrap();
    hand.rest(4000);
    assert!(hand.text().contains("帰宅"));
}

#[test]
fn a_survey_names_what_is_left_out() {
    let code = [
        f("B", &[N(0), N(20), N(0), N(0)]),
        f("SetMatrix", &[N(1)]),
        f("SetSelectMes", &[A::S("行く"), N(-1), N(-1), N(-1)]),
        f("SetSelectMes", &[A::S("行かない"), N(-1), N(-1), N(-1)]),
        f("SetSelect", &[R(4)]),
        when(4, 1, "end"),
        f("SE", &[N(77)]),
        mark("end"),
        say("終わり。", 1),
        f("GameEnd", &[]),
    ];
    let mut long = sdt(&code);
    long.extend([0; 7]);
    let game = open(folder(&[(FIRST, long), ("BROKEN", sdt(&[i(999, &[])]))]));
    let all = survey::scripts(&game);
    assert_eq!((all.scripts, all.broken.len()), (2, 1));
    assert!(all.broken[0].contains("BROKEN at 0x2"), "{:?}", all.broken);
    let mut text = String::new();
    all.write(&mut text).unwrap();
    assert!(
        text.contains("SetMatrix LEFT OUT 1 EV_0301MORNING"),
        "{text}"
    );
    assert!(!text.contains("行く"));
    let (count, failed) = crysirror_leaf::survey::images(&game.store);
    assert!(count > 8 && failed.is_empty(), "{failed:?}");
    let mut progress = Progress::default();
    for (round, sound) in [(0, true), (1, false)] {
        let played = survey::play(&game, round, &mut progress).unwrap();
        assert_eq!((played.stopped, played.choices), (None, 1));
        let has = |problem: &str| played.problems.contains(problem);
        assert!(has("missing: bak/b020000.bmp"), "{:?}", played.problems);
        assert_eq!(has("missing: sound 77"), sound);
    }
}

fn installed() -> Game {
    let folder = std::env::var_os("CRYSIRROR_LEAF_OLDER_GAME").expect("CRYSIRROR_LEAF_OLDER_GAME");
    let folder = crysirror_leaf::files::Folder::open(folder).unwrap();
    Game::open(Box::new(folder)).unwrap().unwrap()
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
    let (count, failed) = crysirror_leaf::survey::images(&game.store);
    assert!(count > 0 && failed.is_empty(), "{failed:?}");
}

#[test]
#[ignore = "needs an owned game"]
fn installed_game_plays() {
    let game = installed();
    let mut progress = Progress::default();
    for round in 0..4 {
        let played = survey::play(&game, round, &mut progress).unwrap();
        println!("{played:#?}");
        assert_eq!(played.stopped, None);
    }
}
