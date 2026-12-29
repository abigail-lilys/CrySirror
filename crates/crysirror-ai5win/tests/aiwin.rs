//! AIWIN with 256 colours and with more, on scripts made here.

mod common;

use common::V::*;
use common::*;
use crysirror_ai5win::profile::Game;
use crysirror_system35::io::vk;

const WHITE: [u8; 3] = [255; 3];
const RED: [u8; 3] = [200, 0, 0];

/// Statements have values up to 0xff, and flags are half bytes.
trait Aiwin: Sized {
    fn st(self, op: u8, list: &[V]) -> Self;
    fn say(self, t: &str, end: u8) -> Self;
    fn set_word(self, i: u16, v: V) -> Self;
    fn plain(self, v: V) -> Self;
}
impl Aiwin for Page {
    fn st(mut self, op: u8, list: &[V]) -> Self {
        self = self.raw(&[op]);
        for v in list {
            self = match v {
                S(s) => self.raw(&[0xf5]).raw(s.as_bytes()).raw(&[0xff]),
                v => self.plain(*v),
            };
        }
        self.raw(&[0xff])
    }
    fn say(self, t: &str, end: u8) -> Self {
        self.raw(&[0]).raw(t.as_bytes()).raw(&[end])
    }
    fn set_word(self, i: u16, v: V) -> Self {
        self.raw(&[0x0a])
            .raw(&i.to_le_bytes())
            .plain(v)
            .raw(&[0xff])
    }
    fn plain(self, v: V) -> Self {
        let p = match v {
            N(n @ 0..=0x7f) => self.raw(&[n as u8]),
            N(n @ 0..=0xffff) => self.raw(&[0xf1]).raw(&(n as u16).to_le_bytes()),
            N(n) => self.raw(&[0xf2]).raw(&n.to_le_bytes()),
            W(i) => self.raw(&[0xf6, i, 0]),
            L(i) => self.raw(&[0x80 + i]),
            F(i) => self.raw(&[0xf3]).raw(&i.to_le_bytes()),
            S(_) => unreachable!(),
        };
        p.raw(&[0xff])
    }
}
fn to(p: Page, name: &'static str) -> Page {
    p.raw(&[1]).to(name)
}
fn stop(p: Page) -> Vec<u8> {
    to(p.label("stop"), "stop").done()
}
/// The colours of the script are shown, 10 as black and 20 as red.
fn colored(p: Page) -> Page {
    p.st(0x29, &[N(0), N(0), N(0), N(0)])
        .st(0x29, &[N(10), N(200), N(0), N(0)])
        .st(0x29, &[N(15), N(255), N(255), N(255)])
        .st(0x2a, &[])
}
/// A film of 4 by 2 pixels: a run of its own, one that repeats, and one that
/// comes from the row above.
fn film() -> Vec<u8> {
    let mut d = [
        &1u32.to_le_bytes()[..],
        &4u16.to_le_bytes(),
        &2u16.to_le_bytes(),
        &0u32.to_le_bytes(),
    ]
    .concat();
    let mut colors = vec![[0u8; 3]; 236];
    colors[32] = [9, 8, 7];
    d.extend(colors.concat());
    d.extend([2, 25, 42, 0x81, 0, 0x98, 2]);
    d
}

#[test]
fn values_flags_and_saves() {
    let s = Setup::new(Game::Shuusaku);
    let p = s
        .page()
        // Two flags in a byte, from the fourth on.
        .raw(&[5, 3, 0])
        .plain(N(9))
        .plain(N(70))
        .raw(&[0xff])
        .raw(&[7, 2])
        .plain(N(0x1_2345))
        .set_word(20, F(3))
        .set_word(21, F(4))
        .st(0x0f, &[N(0), N(1)])
        // The most of both flags stays in the joined save.
        .raw(&[5, 3, 0])
        .plain(N(4))
        .plain(N(2))
        .plain(N(6))
        .raw(&[0xff])
        .st(0x0f, &[N(3), N(1)])
        .set_word(20, N(500))
        .st(0x0f, &[N(4), N(1), N(20)])
        .st(0x0e, &[N(2), N(1)])
        .st(0x0f, &[N(0), N(2)]);
    let p = stop(p);
    let profile = s.profile.clone();
    let mut h = s.file("START.MES", p).run();
    h.steps(4);
    let save = h.save("FLAG1");
    assert_eq!(
        (word(&profile, &save, 20), word(&profile, &save, 21)),
        (500, 15)
    );
    assert_eq!(long(&profile, &save, 2), 0x1_2345);
    let flags = profile.layout.flags;
    let first: Vec<u8> = save[flags..flags + 3].to_vec();
    let halves: Vec<u8> = first.iter().flat_map(|b| [b & 15, b >> 4]).collect();
    let swapped: Vec<u8> = first.iter().flat_map(|b| [b >> 4, b & 15]).collect();
    let want = [0, 0, 0, 9, 15, 6];
    assert!(halves == want || swapped == want, "{first:x?}");
    assert_eq!(h.save("FLAG2")[flags..flags + 3], first);
    assert_eq!(h.save("FLAG1").len(), 3736);
}

#[test]
fn columns_colors_and_calls() {
    let s = Setup::new(Game::Shuusaku);
    let sub = s.page().set_word(30, N(5)).raw(&[0xff]).done();
    let p = colored(s.page())
        .st(0x16, &[N(0x000a)])
        // The area is two letters wide.
        .set_word(40, N(1))
        .raw(&[0x0d])
        .plain(N(2))
        .plain(N(10))
        .plain(N(100))
        .plain(N(2))
        .plain(N(200))
        .raw(&[0xff])
        .raw(&[0x0d])
        .plain(N(0))
        .plain(N(10))
        .plain(N(100))
        .raw(&[0xff])
        .say("ああ", 0xff)
        .st(0x27, &[N(0), N(0), N(1), N(9)])
        .st(4, &[S("SUB.MES")])
        .set_word(31, W(30))
        .st(0x0f, &[N(0), N(1)]);
    let p = stop(p);
    let profile = s.profile.clone();
    let empty = || gpx([0, 0, 8, 8], &[], |_, _| 10);
    let s = s.file("SELWAKU.GPX", empty()).file("BLL.GPX", empty());
    let mut h = s.file("START.MES", p).file("SUB.MES", sub).run();
    h.steps(6);
    assert_eq!(h.log(), [""; 0]);
    // The second letter goes to the next line, 18 rows further down.
    assert_eq!(h.pixel(86, 108), RED);
    assert_eq!(h.pixel(86, 126), RED);
    assert_ne!(h.pixel(102, 108), RED);
    let save = h.save("FLAG1");
    assert_eq!([30, 31].map(|i| word(&profile, &save, i)), [5, 5]);
}

/// A menu with two entries, whose texts are code.
fn menu(p: Page, end: u8) -> Page {
    // The table comes behind the code of the entries.
    let p = p.raw(&[0x13]).plain(N(0)).to("table");
    p.label("no")
        .plain(N(0))
        .label("one")
        .say("ああ", end)
        .raw(&[0xff])
        .label("two")
        .say("いい", end)
        .raw(&[0xff])
        .label("table")
        .raw(&[3])
        .raw(&[0; 4])
        .to("one")
        .to("no")
        .to("one")
        .raw(&[0; 4])
        .to("two")
}

#[test]
fn a_menu_is_drawn_with_the_frames_of_the_game() {
    let s = Setup::new(Game::Shuusaku);
    let colors = [(20, RED), (25, WHITE), (34, [0, 0, 90])];
    // All frames are red.
    let frames = gpx([0, 0, 160, 34], &colors, |x, y| {
        if (8..24).contains(&(x % 32)) && (8..26).contains(&y) {
            10
        } else {
            20
        }
    });
    let p = menu(s.page(), 0xff)
        .st(0x29, &[N(24 - 10), N(0), N(0), N(90)])
        .set_word(110, N(20))
        .set_word(111, N(200))
        .set_word(112, N(10))
        .st(0x14, &[N(0), N(2)])
        .set_word(1, L(21))
        .st(0x0f, &[N(0), N(1)]);
    let p = stop(p);
    let profile = s.profile.clone();
    let mut h = s.file("START.MES", p).file("SELWAKU.GPX", frames).run();
    h.steps(3);
    // The menu begins at row 200 - 34 - 52.
    assert_eq!(h.pixel(161, 114 + 34 + 2), RED);
    assert_ne!(h.pixel(161, 114 + 34 + 52 * 2 + 2), RED);
    h.press(vk::DOWN).press(vk::DOWN).press(vk::RETURN);
    assert_eq!(word(&profile, &h.save("FLAG1"), 1), 3);
    assert_ne!(h.pixel(161, 114 + 34 + 2), RED);
}

#[test]
fn films_and_the_clock() {
    let s = Setup::new(Game::Shuusaku);
    let p = colored(s.page())
        .st(0x33, &[S("A.MDD")])
        // Sunday, 0:00, which goes on by a quarter of an hour.
        .raw(&[7, 4])
        .plain(N(0))
        .raw(&[7, 19])
        .plain(N(2345))
        .st(2, &[N(1), N(1)])
        .st(2, &[N(1), N(2)])
        .st(2, &[N(1), N(2)])
        .st(2, &[N(3), N(1), N(4)]);
    let p = stop(p);
    let mut h = s.file("START.MES", p).file("A.MDD", film()).run();
    h.steps(12);
    assert_eq!(
        h.log().iter().filter(|l| l.contains("A.MDD")).count(),
        0,
        "{:?}",
        h.log()
    );
    assert_eq!(h.pixel(56, 72), WHITE);
    assert_eq!(h.pixel(57, 72), [9, 8, 7]);
    assert_eq!(h.pixel(59, 72), [9, 8, 7]);
    assert_eq!(h.pixel(56, 73), WHITE);
}

#[test]
fn later_titles_count_pixels() {
    for (game, white) in [
        (Game::Kisaku, [248; 3]),
        (Game::Hagesaku, [248; 3]),
        (Game::Kawarazakike, WHITE),
    ] {
        let s = Setup::new(game);
        let deep = game == Game::Kawarazakike;
        let color = |r: u32, g: u32, b: u32| {
            if deep {
                r << 19 | g << 11 | b << 3
            } else {
                r << 10 | g << 5 | b
            }
        };
        let p = s
            .page()
            .raw(&[0x0d])
            .plain(N(0))
            .plain(N(100))
            .plain(N(50))
            .plain(N(100))
            .plain(N(50))
            .plain(N(131))
            .plain(N(90))
            .raw(&[0xff])
            .say("あああ", 0)
            .st(0x16, &[N(0), N(color(31, 0, 0))])
            .st(0x27, &[N(0), N(0), N(9), N(9)])
            .st(0x24, &[N(0), N(0), N(4), N(4), N(0), N(20), N(20), N(0)])
            // Bytes and words of the free part.
            .raw(&[8, 26])
            .plain(N(4))
            .plain(N(7))
            .plain(N(1))
            .raw(&[0xff, 0x0a, 1, 0, 4, 0xba + 26 - 26 + 6, 0xff, 0xff])
            .raw(&[0x0a, 2, 0, 2, 0xda, 0xff, 0xff])
            .st(0x0f, &[N(0), N(3)]);
        let p = stop(p);
        let profile = s.profile.clone();
        let mut h = s.file("START.MES", p).run();
        h.steps(6);
        assert_eq!(h.pixel(108, 58), white, "{:?}", h.log());
        assert_eq!(h.pixel(124, 58), white);
        assert_eq!(h.pixel(108, 78), white);
        assert_eq!(h.pixel(140, 58), [0; 3]);
        assert_eq!(h.pixel(22, 22), h.pixel(2, 2));
        assert!(h.pixel(2, 2)[0] >= 248 && h.pixel(2, 2)[1] == 0);
        let save = h.save("FLAG0003");
        let _ = word(&profile, &save, 1);
    }
}

#[test]
fn later_menus_are_a_page_of_ours() {
    let s = Setup::new(Game::Kisaku);
    let p = menu(s.page(), 0)
        .st(0x14, &[N(0), N(1)])
        .set_word(1, L(21))
        .st(0x0f, &[N(0), N(1)]);
    let p = stop(p);
    let profile = s.profile.clone();
    let mut h = s.file("START.MES", p).run();
    h.steps(4).press(vk::DOWN).press(vk::DOWN).press(vk::RETURN);
    assert_eq!(h.log(), [""; 0]);
    assert!([1, 3].contains(&word(&profile, &h.save("FLAG0001"), 1)));
}
