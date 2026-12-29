//! 同級生: the town, the text box, and the voices.

mod common;

use common::V::*;
use common::*;
use crysirror_ai5win::profile::Game;
use crysirror_system35::io::vk;

const LAND: u32 = 0x3_e000;
const FOLK: u32 = 0x3_4000;

/// 60×40 tiles of ground 1. The tiles in column 10 are walls of tile 2.
fn land() -> Vec<u8> {
    let mut out = vec![60, 0, 40, 0];
    for i in 0..60 * 40 {
        let wall = i % 60 == 10;
        out.extend([if wall { 2 } else { 1 }, 0, 0xff, 0xff, wall.into()]);
    }
    out
}
/// One player of 3×3 tiles whose script reads the keys.
fn folk() -> Vec<u8> {
    let mut out = vec![0; 8];
    let mut at = |i: usize, out: &mut Vec<u8>| {
        let n = out.len() as u16;
        out[i * 2..i * 2 + 2].copy_from_slice(&n.to_le_bytes());
    };
    at(0, &mut out);
    out.extend([0x71, 0, 3, 3, 5, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0xff]);
    at(1, &mut out);
    let script = out.len() as u16 + 2;
    out.extend(script.to_le_bytes());
    out.extend([0xe1, 0]);
    // Camera and player when the town is entered.
    at(2, &mut out);
    out.extend([0, 0, 5, 5]);
    at(3, &mut out);
    out.extend((0..4 * 12 * 9u16).flat_map(|_| 3u16.to_le_bytes()));
    out
}
/// Tiles of 16×16 in rows from below: tile `n` has the colour `n`.
fn sheet(w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0; w * h];
    for (i, c) in out.iter_mut().enumerate() {
        let (x, y) = (i % w, h - 1 - i / w);
        *c = if y < 16 { (x / 16) as u8 } else { 0 };
    }
    out
}
fn colors(list: &[u16]) -> Vec<u8> {
    let mut out: Vec<u8> = list.iter().flat_map(|c| c.to_le_bytes()).collect();
    out.resize(512, 0);
    out
}
/// Settings of the map: the camera sees 40×30 tiles.
fn settings(mut page: Page) -> Page {
    for (i, v) in [(1, 0), (2, 0), (7, 40), (8, 30), (9, 20), (10, 12)] {
        // Through variable 0, which is number 1 here.
        page = page.raw(&[8]).v(N(i)).raw(&[1]).v(N(v)).raw(&[0]);
    }
    page
}

#[test]
fn people_walk_in_the_town() {
    let s = Setup::new(Game::Doukyuusei);
    let l = s.profile.longs;
    let mut page = s
        .page()
        .set_long(l.map, LAND)
        .set_long(l.sprites, FOLK)
        .sys(7, &[S("LAND.MPX"), N(LAND)])
        .sys(7, &[S("FOLK.CCD"), N(FOLK)])
        // Variable 0 points at the settings of the map.
        .op(Op::Long)
        .raw(&[0, l.map_data as u8, 0xf5, 0, 0xff, 0]);
    page = settings(page);
    let page = page
        .sys(17, &[N(25), S("LAND.BMP"), N(0), N(0), N(0)])
        .sys(17, &[N(25), S("FOLK.BMP"), N(0), N(0), N(3)])
        .sys(17, &[N(24), S("LAND.PAL"), N(0)])
        .sys(17, &[N(24), S("FOLK.PAL"), N(1)])
        .sys(17, &[N(0)])
        .sys(17, &[N(4)])
        .sys(17, &[N(1), N(0), N(0), N(3)])
        .label("walk")
        .sys(17, &[N(8)])
        .sys(4, &[N(1), N(1)])
        .jump("walk")
        .done();
    let p = s.profile.clone();
    let mut h = s
        .file("START.MES", page)
        .file("LAND.MPX", land())
        .file("FOLK.CCD", folk())
        .file("LAND.BMP", sheet(1280, 960))
        .file("FOLK.BMP", sheet(640, 192))
        .file("LAND.PAL", colors(&[0, 0x001f, 0x7c00]))
        .file("FOLK.PAL", colors(&[0, 0, 0, 0x03e0]))
        .run();
    h.steps(3);
    assert_eq!(h.log(), [""; 0]);
    // The first picture shows the ground, a wall and the player.
    h.io.borrow_mut().keys.0[vk::RIGHT] = true;
    h.steps(6);
    assert_eq!(h.pixel(8, 8), [0, 0, 248]);
    assert_eq!(h.pixel(168, 8), [248, 0, 0]);
    // The wall ends the way right of tile 9, so the player slides up.
    h.steps(60);
    assert_eq!(h.pixel(7 * 16 + 8, 8), [0, 248, 0]);
    assert_eq!(h.pixel(6 * 16 + 8, 8), [0, 0, 248]);
    h.io.borrow_mut().keys.0[vk::RIGHT] = false;
    h.steps(6);
    assert_eq!(word(&p, &h.save("FLAG01"), 18), 0);
}
