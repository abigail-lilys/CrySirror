//! YU-NO and SHANGRLIA, with scripts made here.

mod common;

use common::V::*;
use common::*;
use crysirror_ai5win::files::Packing;
use crysirror_ai5win::profile::Game;
use crysirror_system35::io::{SoundCommand, vk};

const WHITE: [u8; 3] = [255; 3];

#[test]
fn numbers_flags_and_jumps() {
    let s = Setup::new(Game::Yuno);
    let page = s
        .page()
        .word(0, N(40_000))
        .op(Op::Word)
        .raw(&[1])
        .two(W(0), N(3), 0xe2)
        .raw(&[0])
        .op(Op::Word)
        .raw(&[2])
        .two(N(7), N(0), 0xe3)
        .raw(&[0])
        .long(0, N(0x12345))
        .op(Op::Long)
        .raw(&[1])
        .two(L(0), N(1), 0xe1)
        .raw(&[0])
        // Two flags in one statement. Only four bits stay.
        .op(Op::FlagAt)
        .raw(&[9, 0])
        .v(N(0x1f))
        .raw(&[1])
        .v(N(4))
        .raw(&[0])
        .op(Op::Word)
        .raw(&[3])
        .two(F(9), F(10), 0xe0)
        .raw(&[0])
        .op(Op::Unless)
        .two(N(1), N(2), 0xef)
        .to("else")
        .word(4, N(1))
        .label("else")
        .op(Op::Unless)
        .two(N(2), N(2), 0xef)
        .to("end")
        .word(5, N(1))
        .label("end")
        .define(3, "over", |p| p.word(6, N(77)))
        .call(3)
        .sys(4, &[N(1), N(2)])
        .stop()
        .done();
    let p = s.profile.clone();
    let mut h = s
        .file("MES.ARC", arc(&[("START.MES", &pack(&page)), ("X", b"x")]))
        .packed(Packing {
            scripts: true,
            ..Packing::default()
        })
        .run();
    h.steps(3);
    let save = h.save("FLAG02");
    assert_eq!(save.len(), 8192);
    assert!(save.starts_with(b"START.MES\0"));
    let words: Vec<_> = (0..7).map(|i| word(&p, &save, i)).collect();
    assert_eq!(words, [40_000, 54_464, 0, 19, 0, 1, 77]);
    assert_eq!(long(&p, &save, 1), 0x12344);
    assert_eq!(h.log(), [""; 0]);
}

#[test]
fn pictures_in_columns_and_their_colors() {
    let s = Setup::new(Game::Yuno);
    let w = s.profile.words;
    let page = s
        .page()
        .set(w.surface, 2)
        .sys(8, &[S("A.GP8")])
        .sys(9, &[N(0)])
        // A part of surface 2 to the screen, by columns.
        .sys(10, &[N(0), N(1), N(2), N(1), N(9), N(2), N(5), N(20), N(0)])
        // The same without colour 9.
        .set(w.mask, 9)
        .sys(10, &[N(1), N(1), N(2), N(2), N(9), N(2), N(8), N(20), N(0)])
        .word(0, N(0))
        .sys(4, &[N(1), N(0)])
        .stop()
        .done();
    let pic = gp8(
        [8, 2, 16, 8],
        &[(5, [200, 100, 50]), (9, [1, 2, 3])],
        |x, _| if x < 8 { 5 } else { 9 },
    );
    let p = s.profile.clone();
    let mut h = s.file("START.MES", page).file("A.GP8", pic).run();
    h.steps(3);
    assert_eq!(h.pixel(40, 20), [200, 100, 50]);
    assert_eq!(h.pixel(47, 27), [200, 100, 50]);
    assert_eq!(h.pixel(48, 20), [0; 3]);
    assert_eq!(h.pixel(64, 20), [200, 100, 50]);
    assert_eq!(h.pixel(72, 20), [0; 3]);
    let save = h.save("FLAG00");
    let at = p.layout.system_words + w.picture * 2;
    // The place of the picture, in columns too.
    assert_eq!(save[at..at + 8], [1, 0, 2, 0, 2, 0, 8, 0]);
}

#[test]
fn text_breaks_and_a_choice() {
    let s = Setup::new(Game::Yuno);
    let w = s.profile.words;
    let entry = |p: Page, no: u32, end: &'static str, v: u32| {
        p.op(Op::Choice)
            .params(&[N(no)])
            .to(end)
            .word(10, N(v))
            .raw(&[0])
            .label(end)
    };
    let mut page = s
        .page()
        .sys(9, &[N(0), N(0xfff)])
        .set(w.text + 2, 10)
        .sys(12, &[N(0x0f)]);
    page = page.sys(9, &[N(0)]).text("ああああああ");
    // Procedures of the choice: Down moves on, Enter runs the entry.
    page = page.word(20, N(0));
    for (no, end) in [
        (33, "p33"),
        (34, "p34"),
        (36, "p36"),
        (37, "p37"),
        (38, "p38"),
        (39, "p39"),
    ] {
        page = page.define(no, end, |p| p);
    }
    page = page
        .define(35, "p35", |p| {
            p.op(Op::Word).raw(&[20]).two(W(20), N(1), 0xe0).raw(&[0])
        })
        .define(32, "p32", |p| {
            p.sys(15, &[W(20)]).word(11, N(1)).set(w.flags, 0x260d | 8)
        });
    page = entry(page, 4, "e1", 1);
    page = entry(page, 9, "e2", 2);
    let page = page
        .set(w.flags, 0x2605)
        .op(Op::Choose)
        .sys(4, &[N(1), N(1)])
        .stop()
        .done();
    let p = s.profile.clone();
    let mut h = s.file("START.MES", page).run();
    h.steps(3);
    // Five letters fit into ten columns.
    let front = h.pixel(70, 5);
    h.press(vk::DOWN).press(vk::RETURN).steps(3);
    let save = h.save("FLAG01");
    assert_eq!(word(&p, &save, 20), 1);
    assert_eq!(word(&p, &save, 11), 1);
    let system = |i: usize| u16::from_le_bytes([save[p.layout.system_words + i * 2], 0]);
    assert_eq!([system(w.pen), system(w.pen + 1)], [2, 16]);
    assert_eq!([system(w.menu_count), system(w.menu_no)], [2, 9]);
    assert_eq!(front, h.pixel(5, 5));
}

#[test]
fn saves_go_on_with_their_script() {
    let s = Setup::new(Game::Yuno);
    let first = s
        .page()
        .word(3, N(5))
        .op(Op::Call)
        .params(&[S("SUB.MES")])
        .sys(4, &[N(1), N(7)])
        .word(3, N(6))
        .op(Op::Go)
        .params(&[S("LAST.MES")])
        .done();
    let sub = s.page().word(4, W(3)).done();
    let last = s
        .page()
        .op(Op::Unless)
        .two(W(5), N(0), 0xef)
        .to("again")
        .word(5, N(1))
        .sys(4, &[N(1), N(8)])
        .sys(4, &[N(0), N(8)]);
    let last = last.label("again").sys(4, &[N(3), N(9)]).stop().done();
    let p = s.profile.clone();
    let mut h = s
        .file("START.MES", first)
        .file("SUB.MES", sub)
        .file("LAST.MES", last)
        .run();
    h.steps(4);
    assert_eq!(h.log(), [""; 0]);
    let save = h.save("FLAG07");
    assert!(save.starts_with(b"START.MES\0"));
    assert_eq!([word(&p, &save, 3), word(&p, &save, 4)], [5, 5]);
    let save = h.save("FLAG09");
    assert_eq!(save[0], 0);
    assert_eq!([word(&p, &save, 3), word(&p, &save, 5)], [6, 1]);
}

#[test]
fn an_animation_runs_by_itself() {
    let s = Setup::new(Game::Yuno);
    let w = s.profile.words;
    // One stream: draw cell 0, wait, draw cell 1, end.
    let mut file = vec![1, 0, 0];
    let cell = |x: u8| {
        let mut c = vec![0x12, x, 0, 0, x, 7, 0, 2, 16, 0];
        c.resize(33, 0);
        c
    };
    file.extend(cell(0));
    file.extend(cell(1));
    file[1] = file.len() as u8;
    file.extend([20, 2, 5, 21, 4]);
    let pic = gp8([0, 0, 16, 8], &[(5, [9, 9, 9]), (6, WHITE)], |x, _| {
        if x < 8 { 5 } else { 6 }
    });
    let page = s
        .page()
        .set(w.surface, 1)
        .sys(8, &[S("A.GP8")])
        .sys(9, &[N(0)])
        .set_long(s.profile.longs.data, 0x40000)
        .sys(7, &[N(0), S("A.S4"), N(0x40000)])
        .sys(3, &[N(0), N(2), N(0)])
        .sys(3, &[N(1), N(2)])
        .stop()
        .done();
    let mut h = s
        .file("START.MES", page)
        .file("A.GP8", pic)
        .file("A.S4", file)
        .run();
    h.steps(4);
    assert_eq!(h.pixel(16, 16), [9, 9, 9]);
    h.steps(9);
    assert_eq!(h.pixel(16, 16), WHITE);
    assert_eq!(h.pixel(24, 16), [0; 3]);
    assert_eq!(h.log(), [""; 0]);
}

#[test]
fn colors_change_slowly_and_music_fades() {
    let s = Setup::new(Game::Yuno);
    let page = s
        .page()
        .sys(5, &[N(0), S("A.WAV")])
        .sys(9, &[N(1), N(0x5a3)])
        .sys(5, &[N(7), N(0), N(0), N(1)])
        .stop()
        .done();
    let mut h = s
        .file("START.MES", page)
        .file("A.OGG", b"OggS".to_vec())
        .run();
    h.steps(8);
    let half = h.pixel(0, 0);
    h.steps(12);
    // Four bits per part: green, red, blue.
    assert_eq!(h.pixel(0, 0), [0xaa, 0x55, 0x33]);
    assert!(half[0] > 30 && half[0] < 140);
    assert_eq!(&h.played()[0][..], b"OggS");
    let level = |c: &SoundCommand| matches!(c, SoundCommand::Gain { gain, .. } if *gain < 0.5);
    assert!(!h.sounds.iter().any(level));
    h.steps(220);
    assert!(h.sounds.iter().any(level));
    assert!(matches!(h.sounds.last(), Some(SoundCommand::Stop { .. })));
}

#[test]
fn unknown_calls_are_named() {
    let s = Setup::new(Game::Shangrlia);
    let page = s
        .page()
        .word(18, N(5))
        .sys(99, &[N(1)])
        .util(&[N(77)])
        .sys(4, &[N(1), N(0)])
        .stop()
        .done();
    let p = s.profile.clone();
    let mut h = s.file("START.MES", page).run();
    h.steps(2);
    assert_eq!(word(&p, &h.save("FLAG00"), 18), 0);
    let log = h.log();
    assert!(log[0].starts_with("System 99 at START.MES:"), "{log:?}");
    assert!(log[1].starts_with("Util 77 at"), "{log:?}");
}

#[test]
fn yuno_palette_switch_affects_reads_loads_and_solid_fades() {
    // Load a GP8 before/after enabling grayscale, then apply its stored palette
    // before/after disabling it. Neither switch repaints the current frame.
    for (load_gray, apply_gray, expected) in [
        (false, false, [200, 100, 50]),
        (true, false, [100; 3]),
        (false, true, [100; 3]),
    ] {
        let s = Setup::new(Game::Yuno);
        let page = s
            .page()
            .util(&[N(100), N(u32::from(load_gray))])
            .sys(8, &[S("A.GP8")])
            .util(&[N(100), N(if apply_gray { 2 } else { 0 })])
            .sys(9, &[N(0)])
            .util(&[N(100), N(0)])
            .stop()
            .done();
        let pic = gp8([0, 0, 8, 2], &[(5, [200, 100, 50])], |_, _| 5);
        let mut h = s.file("START.MES", page).file("A.GP8", pic).run();
        h.steps(3);
        assert_eq!(h.pixel(0, 0), expected);
        assert!(h.log().is_empty());
    }
    for args in [
        vec![N(0), N(0xa32)],
        vec![N(1), N(0xa32)],
        vec![N(2), N(1), N(0xa32)],
    ] {
        let s = Setup::new(Game::Yuno);
        let page = s.page().util(&[N(100), N(1)]).sys(9, &args).stop().done();
        let mut h = s.file("START.MES", page).run();
        h.steps(22);
        assert_eq!(h.pixel(0, 0), [0xaa; 3]);
        assert!(h.log().is_empty());
    }
}

#[test]
fn yuno_menu_pause_yields_until_reentry_and_can_be_disabled() {
    let s = Setup::new(Game::Yuno);
    let page = s
        .page()
        .util(&[N(213), N(1)])
        .util(&[N(16), N(1)])
        .sys(4, &[N(1), N(1)])
        .util(&[N(213), N(0)])
        .util(&[N(16), N(4)])
        .sys(4, &[N(1), N(2)])
        .stop()
        .done();
    let mut h = s.file("START.MES", page).run();
    h.io.borrow_mut().pointer = (20, -3);
    h.steps(6);
    assert!(h.saves.borrow().is_empty());
    assert!(h.end.is_none());
    h.io.borrow_mut().pointer = (20, 0);
    h.steps(1);
    assert!(h.saves.borrow().contains_key("FLAG01"));
    h.io.borrow_mut().pointer = (20, -3);
    h.steps(6);
    assert!(h.saves.borrow().contains_key("FLAG02"));
    assert!(h.log().is_empty());
}

#[test]
fn yuno_missing_pointer_does_not_pause_simulation() {
    let s = Setup::new(Game::Yuno);
    let page = s
        .page()
        .util(&[N(213), N(1)])
        .util(&[N(16), N(1)])
        .sys(4, &[N(1), N(1)])
        .stop()
        .done();
    let mut h = s.file("START.MES", page).run();
    h.io.borrow_mut().pointer = (-1, -1);
    h.steps(4);
    assert!(h.saves.borrow().contains_key("FLAG01"));
    assert!(h.log().is_empty());
}

#[test]
fn yuno_area_pointer_is_composited_without_writing_the_scene() {
    let s = Setup::new(Game::Yuno);
    let sheet = gp8(
        [0, 0, 96, 64],
        &[
            (0, [0; 3]),
            (1, [180, 30, 30]),
            (2, [10, 200, 20]),
            (8, WHITE),
        ],
        |x, y| {
            if x == 65 {
                8
            } else if x >= 64 && y >= 32 {
                2
            } else {
                1
            }
        },
    );
    let areas = [0x0102u16, 20, 30, 50, 50, 0xffff]
        .map(u16::to_le_bytes)
        .concat();
    let page = s
        .page()
        .set(s.profile.words.surface, 4)
        .sys(8, &[S("ICON.GP8")])
        .sys(9, &[N(0)])
        .sys(7, &[N(0), S("AREAS.BIN"), N(0x40000)])
        .set_long(6, 0x40000)
        .sys(22, &[N(0), N(0), N(0)])
        .util(&[N(101), N(20), N(30), N(1)])
        .sys(11, &[N(0)])
        .util(&[N(101), N(639), N(399), N(2)])
        .util(&[N(101), N(639), N(399), N(2)])
        .sys(22, &[N(2), N(0), N(0), N(0), N(640), N(400)])
        .stop()
        .done();
    let mut host = s
        .file("START.MES", page)
        .file("ICON.GP8", sheet)
        .file("AREAS.BIN", areas)
        .run();
    host.steps(3);
    assert_eq!(host.pixel(20, 30), [10, 200, 20]);
    assert_eq!(host.pixel(21, 30), [0; 3]);
    host.press(vk::RETURN);
    assert_eq!(host.pixel(20, 30), [0; 3]);
    // Repeating the position holds the pointer for 32 ticks of 15 ms.
    host.steps(21);
    assert_eq!(host.pixel(639, 399), [180, 30, 30]);
    host.steps(9);
    assert_eq!(host.pixel(639, 399), [0; 3]);
    assert!(host.log().is_empty(), "{:?}", host.log());
}
