//! リフレインブルー, with scripts and fonts made here.

mod common;

use common::V::*;
use common::*;
use crysirror_ai5win::profile::Game;
use crysirror_system35::io::{Encoding, vk};

const BLACK: [u8; 3] = [0; 3];

fn words(v: &[u16]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}

#[test]
fn letters_of_its_own_fonts_and_lines_that_break() {
    let s = Setup::new(Game::RefrainBlue);
    let w = s.profile.words;
    // Two letters of 24 by 34 with four bits per pixel. The second one has
    // colour 5 in its upper half.
    let mut shapes = vec![0xff; 12 * 34];
    shapes.extend([0x55; 12 * 17]);
    shapes.extend([0; 12 * 17]);
    let page = s
        .page()
        .set(w.text + 2, 72)
        // "あいあい" in Shift JIS: three letters fit in a line.
        .raw(&[1, 0x82, 0xa0, 0x82, 0xa2, 0x82, 0xa0, 0x82, 0xa2, 0])
        .raw(&[0x11, 0])
        .sys(4, &[N(1), N(1)])
        .stop()
        .done();
    let p = s.profile.clone();
    let mut s = s
        .file("START.MES", page)
        .file(
            "FONT.TBL",
            words(&[0xa082u16.swap_bytes(), 0xa282u16.swap_bytes(), 0]),
        )
        .file("FONT.FNT", shapes);
    s.encoding = Encoding::Sjis;
    let mut h = s.run();
    h.steps(3);
    assert_eq!(h.log(), [""; 0]);
    assert_eq!(
        [h.pixel(3, 3), h.pixel(27, 3), h.pixel(27, 20)],
        [[255; 3], [85; 3], BLACK]
    );
    assert_eq!([h.pixel(3, 37), h.pixel(75, 3)], [[85; 3], BLACK]);
    let save = h.save("FLAG01");
    let flag = |i: usize| save[p.layout.flags + i];
    // Two rows, and the mark behind them.
    assert_eq!([flag(2020), flag(2021)], [2, 0xff]);
    assert_eq!(word(&p, &save, 20), 1);
}

#[test]
fn a_line_is_read_again_with_its_voice() {
    let s = Setup::new(Game::RefrainBlue);
    let w = s.profile.words;
    let page = s
        .page()
        // Lines are kept.
        .set(w.flags, 0x012f)
        .sys(19, &[N(1)])
        .util(&[N(42)])
        .sys(6, &[N(0), S("A.WAV")])
        .text("学学")
        .raw(&[0x11, 0])
        .sys(19, &[N(2)])
        .sys(19, &[N(4), N(0)])
        .set(w.flags, 0x010f)
        .word(20, N(0))
        .set(w.pen + 1, 200)
        .sys(13, &[L(18)])
        .util(&[N(16)])
        .label("round")
        .util(&[N(17)])
        .word(1, W(18))
        .sys(4, &[N(1), N(1)])
        .sys(11, &[N(4)])
        .jump("round")
        .done();
    let p = s.profile.clone();
    let mut h = s.file("START.MES", page).run();
    h.io.borrow_mut().pointer = (100, 40);
    h.steps(5);
    assert!(
        h.log().iter().all(|l| l.contains("missing")),
        "{:?}",
        h.log()
    );
    assert_eq!(word(&p, &h.save("FLAG01"), 1), 1);
    assert_eq!(h.pixel(5, 208), [255; 3]);
    h.io.borrow_mut().pointer = (320, 10);
    h.steps(3);
    assert_eq!(word(&p, &h.save("FLAG01"), 1), 100);
}

#[test]
fn slides_waves_and_dimming() {
    let s = Setup::new(Game::RefrainBlue);
    let w = s.profile.words;
    let page = s
        .page()
        .set(w.surface, 2)
        .sys(12, &[N(0xff_ffff), N(0)])
        .sys(10, &[N(2), N(0), N(0), N(639), N(479)])
        .set(w.surface, 3)
        .sys(10, &[N(2), N(0), N(0), N(639), N(479)])
        .util(&[N(13)])
        // Half as bright, then moved aside by a wave.
        .sys(
            10,
            &[
                N(15),
                N(0),
                N(0),
                N(639),
                N(479),
                N(3),
                N(0),
                N(0),
                N(4),
                N(127),
            ],
        )
        .sys(10, &[N(11), N(400), N(0), N(20), N(0), N(480), N(0)])
        .sys(10, &[N(10), N(3), N(0), N(0)])
        .stop()
        .done();
    let mut h = s.file("START.MES", page).run();
    h.steps(6);
    let half = h.pixel(320, 240)[0];
    assert!((1..255).contains(&half), "{half}");
    h.steps(20);
    assert_eq!(h.pixel(320, 240), [255; 3]);
    h.press(vk::RETURN).steps(2);
    // The highest wave is at a quarter of its length.
    assert_eq!(
        [h.pixel(18, 100), h.pixel(21, 100), h.pixel(0, 0)],
        [BLACK, [255; 3], [255; 3]]
    );
    assert_eq!([h.pixel(618, 300), h.pixel(621, 300)], [[255; 3], BLACK]);
}

#[test]
fn a_game_goes_on_with_what_was_seen() {
    let s = Setup::new(Game::RefrainBlue);
    let page = s
        .page()
        .op(Op::Unless)
        .two(F(1850), N(0), 0xef)
        .to("second")
        .flag(2060, N(1))
        .sys(4, &[N(3), N(0)])
        .flag(2060, N(0))
        .flag(2061, N(2))
        .sys(4, &[N(1), N(5)])
        .sys(4, &[N(0), N(5), N(0)])
        .raw(&[0])
        .label("second")
        .util(&[N(26), N(5)])
        .sys(4, &[N(1), N(2)])
        .stop()
        .done();
    let p = s.profile.clone();
    let mut h = s.file("START.MES", page).run();
    h.steps(4);
    let save = h.save("FLAG02");
    assert_eq!(
        [2060, 2061, 1798].map(|i: usize| save[p.layout.flags + i]),
        [1, 2, 1]
    );
    assert_eq!(h.log(), [""; 0]);
}
