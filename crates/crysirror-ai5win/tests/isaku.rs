//! 遺作, with scripts made here.

mod common;

use common::V::*;
use common::*;
use crysirror_ai5win::profile::Game;
use crysirror_system35::io::vk;

const RED: u16 = 0x7c00;
const GREEN: u16 = 0x03e0;

/// Walls north, east, south, west from the highest bits on, and a number.
fn map(tiles: [[(u16, u8); 3]; 2]) -> Vec<u8> {
    let mut out = vec![3, 0, 2, 0];
    for (walls, no) in tiles.into_iter().flatten() {
        out.extend(walls.to_le_bytes());
        out.extend([no, 0]);
    }
    out
}

#[test]
fn a_walk_through_the_school() {
    let s = Setup::new(Game::Isaku);
    let w = s.profile.words;
    let keep = |p: Page, to: u8| p.op(Op::Word).raw(&[to]).v(W(18)).raw(&[0]);
    let mut page = s.page().set(w.surface, 0);
    for (i, name) in ["MAP", "A.DAT", "A.PAL"].into_iter().enumerate() {
        page = page.sys(7, &[S(name), N([0x1_0000, 0x1_1000, 0x1_0800][i])]);
    }
    let data = 0x2_2000;
    page = page.sys(
        20,
        &[
            N(0),
            N(data),
            N(0),
            N(0),
            N(0),
            N(data + 0x1000),
            N(data + 0x1000),
            N(data + 0x1000),
            N(data + 0x800),
            N(0),
        ],
    );
    // Stand on the first tile and look to the east, where a door is.
    page = page.sys(20, &[N(1), N(0), N(0), N(0)]);
    page = keep(page.sys(20, &[N(3), N(0)]), 0);
    page = page.op(Op::Word).raw(&[1]).v(W(23)).raw(&[0]);
    // A wall ends the next step. Then turn to the north.
    page = keep(page.sys(20, &[N(3), N(0)]), 2);
    page = keep(page.sys(20, &[N(3), N(2)]), 4);
    page = page.op(Op::Word).raw(&[5]).v(W(3)).raw(&[0]);
    let page = page.sys(20, &[N(2)]).sys(4, &[N(1), N(0)]).stop().done();
    let tiles = map([[(0x0300, 0), (0x8900, 0), (0, 0)], [(0, 5); 3]]);
    let colors: Vec<u8> = (0..16u16)
        .flat_map(|i| (i << 10 | i).to_le_bytes())
        .collect();
    // All strips are of colour 7, so walls are only seen by their places.
    let strips = vec![0x77; 0xf0000];
    let p = s.profile.clone();
    let mut h = s
        .file("START.MES", page)
        .file("MAP", tiles)
        .file("A.DAT", strips)
        .file("A.PAL", colors)
        .run();
    h.steps(60);
    assert_eq!(h.log(), [""; 0]);
    let save = h.save("FLAG00");
    let words = [0, 1, 2, 4, 5].map(|i| word(&p, &save, i));
    // A door without a number, a wall, and the door again after a turn.
    assert_eq!(words, [0xff02, 1, 0xff01, 0xff02, 1]);
    // The ceiling and a wall in the middle are there.
    assert_eq!(h.pixel(300, 50), [56, 0, 56]);
}

#[test]
fn text_above_a_picture_and_the_items() {
    let s = Setup::new(Game::Isaku);
    let w = s.profile.words;
    let page = s
        .page()
        .set(w.surface, 0)
        .sys(8, &[S("A.G16")])
        .set(w.surface, 7)
        .sys(8, &[S("B.G16")])
        .sys(22, &[N(0)])
        .set(w.surface, 5)
        .set(w.mask, 0)
        .sys(12, &[N(0), N(0x7fff)])
        .set(w.pen + 1, 400)
        .flag(2007, N(1))
        .sys(23, &[N(0)])
        .text("あ")
        .sys(27, &[N(0)])
        .stop()
        .done();
    let mut h = s
        .file("START.MES", page)
        .file("A.G16", g16([0, 0, 640, 480], |_, _| RED))
        .file("B.G16", g16([0, 0, 320, 32], |_, _| GREEN))
        .run();
    h.steps(4);
    assert_eq!(h.log(), [""; 0]);
    let (red, green) = ([248, 0, 0], [0, 248, 0]);
    assert_eq!(h.pixel(8, 408), [248; 3]);
    assert_eq!(h.pixel(40, 408), red);
    // The items come with the space bar and go with it.
    h.press(vk::SPACE);
    assert_eq!(h.pixel(200, 230), green);
    assert_eq!(h.pixel(200, 270)[0], 53);
    h.press(vk::SPACE);
    assert_eq!(h.pixel(200, 230), red);
    // Tab hides the text until a key.
    h.press(vk::TAB);
    assert_eq!(h.pixel(8, 408), red);
    h.press(vk::RETURN);
    assert_eq!(h.pixel(8, 408), [248; 3]);
}

#[test]
fn a_text_is_measured() {
    let s = Setup::new(Game::Isaku);
    let page = s
        .page()
        .sys(7, &[S("SUB"), N(0x5000)])
        .sys(24, &[N(0x12000 + 0x5000)])
        .sys(4, &[N(1), N(0)])
        .stop()
        .done();
    let sub = s
        .page()
        .text("あいう")
        .op(Op::Wide)
        .raw(b"")
        .raw(&[0])
        .raw(&[2])
        .raw(b"ab\0")
        .raw(&[0])
        .done();
    let p = s.profile.clone();
    let mut h = s.file("START.MES", page).file("SUB", sub).run();
    h.steps(3);
    assert_eq!(h.log(), [""; 0]);
    assert_eq!(long(&p, &h.save("FLAG00"), 18), 8);
}
