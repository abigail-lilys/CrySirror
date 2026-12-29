//! 同級生2 and 下級生.

mod common;

use common::V::*;
use common::*;
use crysirror_ai5win::profile::Game;

const LOW: [u16; 4] = [0, 0, 640, 400];

#[test]
fn colors_creep_and_snow_falls_behind_people() {
    let s = Setup::new(Game::Doukyuusei2);
    let w = s.profile.words;
    let colors = [(5, [100, 20, 30]), (120, [0, 0, 0]), (200, [0, 60, 0])];
    let page = s
        .page()
        .set(w.surface, 3)
        .sys(8, &[S("FLAKES.GP8")])
        .set(w.surface, 2)
        .sys(8, &[S("LAND.GP8")])
        .set(w.surface, 1)
        .sys(8, &[S("LAND.GP8")])
        .sys(
            10,
            &[N(0), N(0), N(0), N(639), N(399), N(1), N(0), N(0), N(0)],
        )
        .sys(9, &[N(7), N(0xff)])
        .util(&[N(92)])
        .stop()
        .done();
    let mut h = s
        .file("START.MES", page)
        .file(
            "LAND.GP8",
            gp8(LOW, &colors, |x, _| if x < 12 { 5 } else { 120 }),
        )
        .file(
            "FLAKES.GP8",
            gp8(
                [0, 0, 24, 8],
                &[(5, [100, 20, 30]), (200, [0, 60, 0])],
                |_, _| 200,
            ),
        )
        .run();
    h.steps(20);
    // One step of the colours takes 20 ms.
    let early = h.pixel(4, 200);
    assert!(
        (14..18).contains(&early[0]) && early[1] == early[0],
        "{early:?}"
    );
    h.steps(140);
    assert_eq!(h.pixel(4, 200), [100, 20, 30]);
    h.steps(40);
    let white = |h: &Host| {
        (0..60)
            .flat_map(|y| (0..80).map(move |x| (x, y)))
            .filter(|&(x, y)| h.pixel(x, y) == [0, 60, 0])
            .collect::<Vec<_>>()
    };
    let flakes = white(&h);
    assert!(!flakes.is_empty());
    // Colour 5 is in front of all snow.
    assert!(flakes.iter().all(|p| p.0 >= 12));
    assert!(
        h.log().iter().all(|l| l.ends_with(".arc is missing")),
        "{:?}",
        h.log()
    );
}

#[test]
fn the_tables_of_the_program_are_missed_once() {
    let s = Setup::new(Game::Doukyuusei2);
    let page = s.page().util(&[N(96)]).util(&[N(104)]).stop().done();
    let mut h = s.file("START.MES", page).run();
    h.steps(2);
    let log = h.log();
    assert_eq!(log.len(), 5, "{log:?}");
    assert!(log[4].contains("the colours of the scenes"));
}

#[test]
fn a_choice_and_the_name_of_the_player() {
    let s = Setup::new(Game::Kakyuusei);
    let w = s.profile.words;
    let heap = s.profile.layout.heap;
    let page = s
        .page()
        .sys(7, &[S("NAME"), N(0x8000)])
        .util(&[N(107)])
        .set(w.pen, 100)
        .sys(12, &[N(0x07)])
        .text("あ")
        .sys(4, &[N(1), N(1)])
        .util(&[N(128), N(0x12), N(0x31)])
        .stop()
        .done();
    let mut name = vec![0; 8192];
    name[heap + 2880..heap + 2884].copy_from_slice(b"ab\0\0");
    s.saves.borrow_mut().insert("FLAG08".into(), name);
    let mut h = s.file("START.MES", page).file("NAME", vec![1]).run();
    h.steps(2);
    let save = h.save("FLAG01");
    assert_eq!(&save[heap + 2880..heap + 2883], b"ab\0");
    assert_eq!(h.log(), [""; 0]);
}
