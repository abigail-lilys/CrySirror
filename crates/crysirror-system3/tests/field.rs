//! The two titles that walk on a map, on constructed pages.

mod common;
use common::{Page, Rig, Setup, vsp};
use crysirror_system35::io::vk;

/// The first sixteen colours are shades that tell their index.
fn shades() -> [[u8; 3]; 16] {
    std::array::from_fn(|i| [i as u8, 0, 0])
}
fn shade(i: u8) -> [u8; 3] {
    [i * 17, 0, 0]
}
/// A map whose ground is tile 0, but tile 1, a wall, at 52,50.
fn map() -> Vec<u8> {
    let mut m = vec![0; 20000];
    m[(50 * 100 + 52) * 2..][..2].copy_from_slice(&[1, 0x20]);
    m
}
/// Tiles: the first column of a bank has shade 5, the second one 9.
fn tiles() -> Vec<u8> {
    let mut d = vsp(0, 0, 8, 300, 5, shades());
    let more = vsp(0, 0, 4, 300, 9, shades());
    // Four columns of each.
    let head = 58;
    let column = (d.len() - head) / 8;
    d.truncate(head + column * 4);
    d.extend_from_slice(&more[head..]);
    d
}
/// Bits of digit one, a pointer and "push" where the programs have them.
fn program(king: bool) -> Vec<u8> {
    let mut p = vec![0; 0x9000];
    let (digits, pointer) = if king {
        (0xc98, 0x2a92 + 64)
    } else {
        (0x7f82, 0x30e3)
    };
    p[digits + 16..digits + 32].fill(0xff);
    p[pointer..pointer + 64].fill(0xff);
    if king {
        // Two titles and the lines of the credits.
        p.truncate(0x4896);
        p.extend(b"T\0U\0\x02");
        p.resize(0x4b95 - 99, b'x');
        p.resize(0x4b95, 0);
    }
    p
}
fn start(title: &str, king: bool, page: Page) -> Rig {
    let file = if king { "GAKUEN.COM" } else { "ADVT2.COM" };
    setup(title, page).file(file, &program(king)).start()
}
fn setup(title: &str, page: Page) -> Setup {
    Setup::new(title, vec![page])
        .with("AMAP.DAT", 3, map())
        .with("ACG.DAT", 1, tiles())
        .with("ACG.DAT", 2, vsp(0, 0, 32, 32, 2, shades()))
        .with("ACG.DAT", 296, vsp(13, 304, 79, 88, 6, shades()))
}
const TITLES: [(&str, bool); 2] = [("nise_naguri", false), ("gakuen_king", true)];

/// Tiles, a figure in the middle at 50,50, and the map on the screen.
fn on_map() -> Page {
    Page::new()
        .op(b'Y', &[50, 2])
        .op(b'Y', &[51, 1])
        .op(b'Y', &[55, 3])
        .op(b'T', &[50, 50, 1])
        .op(b'J', &[50, 50])
}

#[test]
fn the_map_shows_ground_things_and_the_figure() {
    for (title, king) in TITLES {
        let p = on_map()
            // Something on the ground at 49,50.
            .op(b'Z', &[49, 50, 1])
            .op(b'J', &[50, 50])
            .op(b'N', &[49, 50])
            .copy(10, 3)
            .copy(11, 4)
            .op(b'N', &[52, 50])
            .copy(12, 2)
            .op(b'Q', &[if king { 1 } else { 1000 }])
            .stop();
        let mut r = start(title, king, p);
        r.steps(40);
        assert!(r.ended.is_none(), "{:?}", r.ended);
        // The figure covers cell five, four; a wall stands two to its right.
        let at = |x: u32, y: u32| (16 + x * 32 + 4, 8 + y * 32 + 4);
        let see = |r: &Rig, (x, y): (u32, u32)| r.pixel(x, y);
        assert_eq!(see(&r, at(0, 0)), shade(5), "{title}");
        assert_eq!(see(&r, at(5, 4)), shade(2), "{title}");
        assert_eq!(see(&r, at(4, 4)), shade(9), "{title}");
        assert_eq!(see(&r, at(7, 4)), shade(9), "{title}");
        let small = |x: u32, y: u32| (392 + x * 2, 24 + y * 2);
        if king {
            // The small map only has what was near, from tiles below 256.
            assert_eq!(see(&r, small(50, 49)), shade(5));
            assert_eq!(see(&r, small(52, 50)), shade(5));
            assert_eq!(see(&r, small(60, 50)), [0; 3]);
        }
        let saves = r.saves.0.borrow();
        let (file, vars, size) = if king {
            ("ASLEEP_A.DAT", 0x94, 0x138d + 84000)
        } else {
            ("PSLEEP.DAT", 0x80, 0x1300e)
        };
        let save = &saves[file];
        let var = |i: usize| save[vars + i * 2];
        assert_eq!((save.len(), var(10), var(11), var(12)), (size, 1, 32, 1));
    }
}

#[test]
fn a_step_slides() {
    let p = on_map().op(b'T', &[51, 50, 8]).op(b'J', &[50, 50]).stop();
    let mut r = start("nise_naguri", false, p);
    // The first showing takes nine refreshes.
    r.steps(14);
    let row = 8 + 4 * 32 + 16;
    let left = 16 + 5 * 32;
    let x = (left..left + 64).find(|&x| r.pixel(x, row) == shade(2));
    let x = x.expect("the figure") - left;
    assert!((3..30).contains(&x), "{x}");
    r.steps(20);
    assert_eq!(r.pixel(left + 31, row), shade(5));
    assert_eq!(r.pixel(left + 32, row), shade(2));
}

#[test]
fn walking_by_keys_and_by_a_click() {
    for (title, king) in TITLES {
        let save = if king { 1 } else { 1000 };
        let p = on_map()
            .raw(b"K\x01")
            .copy(20, 1)
            .op(b'J', &[50, 50])
            .raw(b"K\x01")
            .copy(21, 1)
            .op(b'T', &[50, 49, 1])
            .raw(b"K\x01")
            .copy(22, 1)
            .op(b'Q', &[save])
            .stop();
        let mut r = start(title, king, p);
        r.steps(20);
        r.press(vk::LEFT);
        r.steps(10);
        // A cell two up and one right of the figure.
        r.point(16 + 6 * 32 + 16, 8 + 2 * 32 + 16);
        r.steps(2);
        r.press(vk::MOUSE_LEFT);
        if !king {
            r.press(vk::MOUSE_LEFT);
        }
        let saves = r.saves.0.borrow();
        let (file, vars) = if king {
            ("ASLEEP_A.DAT", 0x94)
        } else {
            ("PSLEEP.DAT", 0x80)
        };
        let save = saves
            .get(file)
            .unwrap_or_else(|| panic!("{title}: {}", r.log()));
        assert_eq!([20, 21].map(|i| save[vars + i * 2]), [4, 1], "{title}");
        // Gakuen King goes on by itself to where the click was.
        assert_eq!(save[vars + 22 * 2], 1, "{title}");
    }
}

#[test]
fn a_direction_is_chosen_on_the_arrows() {
    let p = Page::new()
        .raw(b"K\x02")
        .copy(20, 1)
        .op(b'Q', &[1000])
        .stop();
    let mut r = start("nise_naguri", false, p);
    r.steps(3);
    assert_eq!(r.pixel(16 + 8, 304 + 60), shade(6));
    r.point(16 + 80, 304 + 44);
    r.steps(2);
    r.press(vk::RETURN);
    assert_eq!(r.saves.0.borrow()["PSLEEP.DAT"][0x80 + 40], 8);
}

#[test]
fn icons_are_chosen_by_keys_and_pointer() {
    // Gakuen King: the entry right of and below the first one.
    let p = Page::new()
        .op(b'I', &[1, 0, 9])
        .op(b'I', &[2, 1, 2])
        .copy(20, 0)
        .op(b'I', &[2, 1, 2])
        .copy(21, 0)
        .op(b'I', &[2, 2, 2])
        .copy(22, 0)
        .op(b'Q', &[1])
        .stop();
    let mut r = start("gakuen_king", true, p);
    r.steps(3);
    // The game's own pointer in the middle of the first card.
    assert_eq!(r.pixel(393, 24), shade(15));
    r.press(vk::RIGHT);
    r.press(vk::DOWN);
    assert_eq!(r.pixel(393, 24), shade(0));
    r.press(vk::RETURN);
    r.point(376 + 6 * 32 + 3, 8 + 8 * 32 + 5);
    r.steps(2);
    r.press(vk::MOUSE_LEFT);
    r.press(vk::MOUSE_RIGHT);
    let saves = r.saves.0.borrow();
    let save = &saves["ASLEEP_A.DAT"];
    assert_eq!([20, 21, 22].map(|i| save[0x94 + i * 2]), [9, 63, 80]);
    drop(saves);

    // Nise Naguri: things that are not there cannot be chosen.
    let p = Page::new()
        .op(b'I', &[1, 0, 255])
        .op(b'I', &[1, 13, 12])
        .op(b'I', &[2, 4, 0])
        .copy(20, 0)
        .op(b'Q', &[1000])
        .stop();
    let mut r = start("nise_naguri", false, p);
    r.steps(3);
    r.press(vk::RETURN);
    assert!(r.saves.0.borrow().is_empty());
    r.press(vk::RIGHT);
    r.press(vk::RETURN);
    assert_eq!(r.saves.0.borrow()["PSLEEP.DAT"][0x80 + 40], 12);
}

#[test]
fn numbers_come_from_the_program_file() {
    let p = Page::new()
        .set(57, 1011)
        .set(71, 10)
        .op(b'Y', &[11, 0])
        .stop();
    let mut r = start("gakuen_king", true, p);
    r.steps(3);
    // Three digits hold at most 999, whose digit is blank here.
    assert_eq!(r.pixel(433, 250), r.pixel(449, 250));
    // Ten: blank, blank, blank, one, zero.
    let see = |x: u32| r.pixel(464 + x * 8 + 1, 274);
    assert_ne!(see(3), see(2));
    assert_eq!(see(4), see(2));
}

#[test]
fn soldiers_move_until_one_is_left() {
    let p = Page::new()
        .set(59, 8)
        .set(61, 20)
        .set(62, 15)
        .op(b'Y', &[12, 0])
        .op(b'Q', &[1])
        .stop();
    let mut r = start("gakuen_king", true, p);
    r.steps(3);
    let vars = |r: &Rig| {
        let saves = r.saves.0.borrow();
        [59, 60, 62].map(|i| saves["ASLEEP_A.DAT"][0x94 + i * 2])
    };
    // The pointer starts on "one more", with ten above it.
    r.press(vk::RETURN);
    r.press(vk::LEFT);
    r.press(vk::RETURN);
    r.steps(12);
    r.press(vk::DOWN);
    r.press(vk::RETURN);
    r.steps(12);
    r.press(vk::MOUSE_RIGHT);
    // One and ten more, but ten less again.
    assert_eq!(vars(&r), [9, 9, 14]);
}

#[test]
fn saves_come_back_with_calls_and_maps() {
    for (title, king) in TITLES {
        let n = if king { 1 } else { 1000 };
        // Without a save the script goes on and makes one inside a call.
        let page = Page::new()
            .op(b'L', &[n])
            .op(b'Y', &[51, 1])
            .op(b'Y', &[55, 3])
            .op(b'W', &[1, 1, 7])
            .raw(b"\\")
            .to("sub")
            .op(b'Y', &[3, 30])
            .op(b'N', &[52, 50])
            .copy(12, 2)
            .op(b'N', &[1, 1])
            .copy(13, 3)
            .op(b'Q', &[if king { 2 } else { 1000 }])
            .stop()
            .label("sub")
            .set(9, 77)
            .op(b'Q', &[n])
            .raw(b"\\\0\0");
        let mut r = setup(title, page.clone()).start();
        r.steps(3);
        assert_eq!(r.saves.0.borrow().len(), 1, "{title}: {}", r.log());
        let mut again = setup(title, page);
        again.saves = r.saves;
        let mut r = again.start();
        r.steps(3);
        assert_eq!(r.io.borrow().report.commands, 3, "{title}");
        r.steps(40);
        let saves = r.saves.0.borrow();
        let (file, vars) = if king {
            ("ASLEEP_B.DAT", 0x94)
        } else {
            ("PSLEEP.DAT", 0x80)
        };
        // Things on the map are only in a save of Nise Naguri.
        let thing = if king { 0 } else { 7 };
        let save = &saves[file];
        assert_eq!([9, 12, 13].map(|i| save[vars + i * 2]), [77, 1, thing]);
    }
}

#[test]
fn battles_dissolves_and_credits_run() {
    let mut table = vec![0; 16];
    (0..6606u32).for_each(|i| table.extend(((i * 7 % 50000) as u16).to_le_bytes()));
    let p = Page::new()
        .op(b'Y', &[80, 1])
        .op(b'Y', &[80, 7])
        .op(b'Y', &[80, 4])
        .op(b'Y', &[84, 1])
        .op(b'Q', &[1])
        .op(b'Y', &[81, 0])
        .stop();
    let mut s = setup("gakuen_king", p).with("ACG.DAT", 197, table);
    s = s.file("GAKUEN.COM", &program(true));
    let mut r = s.start();
    // The points take two hundred refreshes.
    r.steps(180);
    assert!(!r.has_saved());
    // A held key makes the credits fast.
    r.key(vk::RETURN, true);
    r.steps(250);
    assert!(r.has_saved() && r.ended.is_none(), "{:?}", r.ended);
    assert_eq!(r.letters, "ＴUｘ");
}
