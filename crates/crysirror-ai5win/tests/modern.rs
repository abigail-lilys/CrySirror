//! The titles from 1999 to 2002, with scripts made here.

mod common;

use common::V::*;
use common::*;
use crysirror_ai5win::profile::Game;
use crysirror_system35::io::{SoundCommand, vk};

const DATA: u32 = 0x1_2000;
const BLACK: [u8; 3] = [0; 3];
const WHITE: [u8; 3] = [255; 3];

/// Sound of silence, long enough to be heard for some steps.
fn wave() -> Vec<u8> {
    let mut w =
        b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data"
            .to_vec();
    w.extend(64_000u32.to_le_bytes());
    w.resize(w.len() + 64_000, 0x80);
    let size = (w.len() as u32 - 8).to_le_bytes();
    w[4..8].copy_from_slice(&size);
    w
}

#[test]
fn letters_of_the_game_are_put_together_above_the_screen() {
    let s = Setup::new(Game::AiShimai);
    let w = s.profile.words;
    // One letter of 28 by 28: grey 100, covered by half in its left part.
    let mut font = vec![1, 0];
    font.extend("あ".as_bytes()[..2].to_vec());
    font.resize(0x100, 0);
    font.extend((0..28 * 28).map(|i| if i % 28 < 14 { 8 } else { 16 }));
    let shade = 0x100 + 28 * 28;
    font.extend([100; 28 * 28]);
    let at = 0x2_0000u32;
    let page = s
        .page()
        .sys(7, &[N(0), S("FONT"), N(at)])
        .long(0, N(at))
        .long(1, N(at + 0x100))
        .long(2, N(at + shade as u32))
        .set(w.char_space, 28)
        // The screen is white.
        .sys(12, &[N(0xff_ffff), N(0)])
        .sys(10, &[N(2), N(0), N(0), N(639), N(479)])
        .flag(2001, N(1))
        .raw(&[1])
        .raw(&"あ".as_bytes()[..2])
        .raw(&[0])
        .sys(22, &[N(1)])
        .word(0, N(1))
        .sys(4, &[N(1), N(1)])
        .stop()
        .done();
    let mut s = s.file("START.MES", page).file("FONT", font);
    s.encoding = crysirror_system35::io::Encoding::Sjis;
    let mut h = s.run();
    h.steps(3);
    assert_eq!(h.log(), [""; 0]);
    // 8 of 16 parts of 100 over 255.
    let left = h.pixel(5, 340)[0];
    assert!((175..=187).contains(&left), "{left}");
    assert_eq!(h.pixel(20, 340), [100; 3]);
    assert_eq!(h.pixel(29, 340), WHITE);
    assert_eq!(h.pixel(5, 330), WHITE);
}

#[test]
fn a_translation_uses_the_letters_of_the_host() {
    let s = Setup::new(Game::AiShimai);
    let w = s.profile.words;
    let page = s
        .page()
        .set(w.char_space, 28)
        .flag(2001, N(1))
        .text("学")
        .sys(22, &[N(1)])
        .stop()
        .done();
    let mut h = s.file("START.MES", page).run();
    h.steps(4);
    assert_eq!(h.pixel(10, 346), WHITE);
    assert_eq!(h.pixel(10, 400), BLACK);
    assert_eq!(h.pixel(10, 10), BLACK);
}

#[test]
fn a_name_is_written_and_places_have_numbers() {
    let s = Setup::new(Game::AiShimai);
    let at = 0x3_0000 + DATA;
    let page = s
        .page()
        .sys(23, &[N(0)])
        .label("wait")
        .sys(23, &[N(7)])
        .sys(11, &[N(4)])
        .sys(23, &[N(7)])
        .op(Op::Unless)
        .two(W(18), N(2), 0xef)
        .to("wait")
        .sys(23, &[N(3), N(at), N(6)])
        .word(1, W(18))
        .sys(23, &[N(1)])
        .sys(7, &[N(0), S("PLACE"), N(0x3_1000)])
        .util(&[N(4), N(1), N(0x3_1000 + DATA)])
        .word(2, W(18))
        .util(&[N(2), N(at + 0x100), N(at)])
        .sys(21, &[N(at + 0x100)])
        .long(1, L(18))
        .sys(4, &[N(1), N(1)])
        .stop()
        .done();
    let p = s.profile.clone();
    let mut h = s
        .file("START.MES", page)
        .file("PLACE", "*校舎の屋上\0".into())
        .run();
    h.steps(3);
    assert!(h.io.borrow().text_field.is_some());
    h.io.borrow_mut().typed.push_str("aｱb");
    h.steps(10);
    let save = h.save("FLAG01");
    // Two letters of three bytes each fit.
    assert_eq!([1, 2].map(|i| word(&p, &save, i)), [6, 3]);
    assert_eq!(long(&p, &save, 1), 6);
    assert!(h.io.borrow().text_field.is_none());
}

#[test]
fn beyond_layers_voices_and_its_choice_of_saves() {
    let s = Setup::new(Game::Beyond);
    let w = s.profile.words;
    let page = s
        .page()
        // Surface 5 is white with a hole of the mask colour.
        .set(w.surface, 5)
        .sys(12, &[N(0x3e0), N(0)])
        .sys(10, &[N(2), N(0), N(0), N(639), N(479)])
        .sys(12, &[N(0x7fff), N(0)])
        .sys(10, &[N(2), N(10), N(10), N(29), N(29)])
        .set(w.surface, 0)
        .sys(22, &[N(0), N(2), N(5)])
        .sys(22, &[N(1), N(2), N(0), N(0), N(20), N(480)])
        .sys(6, &[N(6), S("V")])
        .set(w.flags, 0x10f)
        .sys(6, &[N(7)])
        .word(11, W(18))
        .sys(6, &[N(7)])
        .word(12, W(18))
        .flag(300, N(4))
        .flag(1100, N(6))
        .sys(4, &[N(1), N(0)])
        .util(&[N(11), N(0), N(2)])
        .util(&[N(12)])
        .word(14, W(0))
        .sys(4, &[N(1), N(3)])
        .sys(6, &[N(8)])
        .stop()
        .done();
    let p = s.profile.clone();
    let mut h = s.file("START.MES", page).file("V", wave()).run();
    h.steps(4);
    assert_eq!(h.pixel(15, 15), [248; 3]);
    assert_eq!(h.pixel(25, 15), BLACK);
    assert_eq!(h.pixel(5, 5), BLACK);
    let save = h.save("FLAG03");
    assert_eq!([11, 12, 14].map(|i| word(&p, &save, i)), [1, 0, 2]);
    assert_eq!(
        h.sounds
            .iter()
            .filter(|c| matches!(c, SoundCommand::Play(_)))
            .count(),
        1
    );
    assert_eq!(h.log(), [""; 0]);
}

#[test]
fn beyond_keeps_what_was_seen_when_a_game_is_loaded() {
    let s = Setup::new(Game::Beyond);
    let page = s
        .page()
        .op(Op::Unless)
        .two(F(300), N(0), 0xef)
        .to("second")
        .flag(300, N(5))
        .flag(1100, N(5))
        .sys(4, &[N(1), N(0)])
        .flag(300, N(1))
        .flag(1100, N(1))
        .sys(4, &[N(1), N(1)])
        .sys(4, &[N(0), N(1)])
        .raw(&[0])
        .label("second")
        .sys(4, &[N(1), N(2)])
        .stop()
        .done();
    let p = s.profile.clone();
    let mut h = s.file("START.MES", page).run();
    h.steps(4);
    let save = h.save("FLAG02");
    let flag = |i: usize| save[p.layout.flags + i];
    assert_eq!([flag(300), flag(1100), flag(2015)], [5, 1, 1]);
}

#[test]
fn yukinojou_changes_a_picture_row_by_row() {
    let s = Setup::new(Game::Yukinojou);
    let w = s.profile.words;
    // Row 0 shows the first picture, row 1 the second, row 2 both.
    let mut table = vec![0; 768];
    (table[256 + 3], table[512 + 3]) = (255, 128);
    let fill = |p: Page, to: u32, c: u32| {
        p.set(w.surface, to)
            .sys(12, &[N(c), N(0)])
            .sys(10, &[N(2), N(0), N(0), N(9), N(9)])
    };
    let page = fill(fill(s.page(), 1, 0xff), 2, 0xff_0000)
        .set_long(19, 3)
        .util(&[N(84), S("TABLE"), N(0x60_0000)])
        .util(&[
            N(80),
            N(0),
            N(0),
            N(9),
            N(2),
            N(1),
            N(0),
            N(0),
            N(2),
            N(20),
            N(30),
            N(0),
        ])
        .util(&[N(81), N(10), N(3), N(0x60_0000)])
        .stop()
        .done();
    let mut h = s.file("START.MES", page).file("TABLE", table).run();
    h.steps(3);
    assert_eq!(
        [h.pixel(20, 30), h.pixel(29, 31)],
        [[255, 0, 0], [0, 0, 255]]
    );
    let [r, _, b] = h.pixel(25, 32);
    assert!((126..130).contains(&r) && (126..130).contains(&b));
    assert_eq!(h.pixel(30, 31), BLACK);
    assert_eq!(h.log(), [""; 0]);
}

#[test]
fn hyakki_choice_with_arrows_that_repeat() {
    let s = Setup::new(Game::Hyakki);
    let page = s
        .page()
        .word(0, N(0))
        .define(0x23, "a", |p| {
            p.op(Op::Word).raw(&[0]).two(W(0), N(1), 0xe0).raw(&[0])
        })
        .define(0x20, "b", |p| {
            p.raw(&[7]).v(N(2)).raw(&[0]).v(N(4)).raw(&[0])
        })
        .op(Op::Choice)
        .params(&[N(3)])
        .to("c")
        .word(5, N(1))
        .raw(&[0])
        .label("c")
        .op(Op::Choose)
        .sys(4, &[N(1), N(1)])
        .stop()
        .done();
    let p = s.profile.clone();
    let mut h = s.file("START.MES", page).run();
    h.steps(3);
    h.io.borrow_mut().keys.0[vk::DOWN] = true;
    // Once at first, again after 250 and then each 120 milliseconds.
    h.steps(26);
    h.io.borrow_mut().keys.0[vk::DOWN] = false;
    h.steps(2).press(vk::RETURN).steps(2);
    assert_eq!(word(&p, &h.save("FLAG01"), 0), 3);
}

#[test]
fn many_animations_of_a_file_of_their_own() {
    let s = Setup::new(Game::Datsuijan2);
    let w = s.profile.words;
    let mut file = vec![1, 0];
    let code = 1282 + 17;
    let mut place = vec![0; 1280];
    // Group 1, number 2.
    place[(32 + 2) * 4..][..4].copy_from_slice(&(code as u32).to_le_bytes());
    file.extend(place);
    // Copy 8 by 8 pixels from surface 11 to the screen at (40, 50).
    let v = [0u16, 0, 8, 8, 40, 50, 0, 0];
    file.push(0x12);
    file.extend(v.iter().flat_map(|v| v.to_le_bytes()));
    file.extend([5u16, 2, 20, 6, 4].iter().flat_map(|v| v.to_le_bytes()));
    let page = s
        .page()
        .sys(11, &[N(18), N(11), N(0), N(0), N(9), N(9), N(0x7fff)])
        .sys(3, &[N(0), N(0), S("A.A")])
        .sys(3, &[N(2), N(0), N(1), N(2)])
        .sys(3, &[N(7)])
        .sys(13, &[N(31), N(0), N(0), N(0), N(0), N(31)])
        .set(w.surface, 0)
        .sys(4, &[N(1), N(1)])
        .stop()
        .done();
    let mut h = s.file("START.MES", page).file("A.A", file).run();
    h.steps(8);
    assert_eq!(h.save("FLAG01").len(), 0x1_2000);
    assert_eq!(
        [h.pixel(40, 50), h.pixel(47, 57), h.pixel(48, 50)],
        [[248; 3], [248; 3], BLACK]
    );
    assert_eq!(h.log(), [""; 0]);
}
