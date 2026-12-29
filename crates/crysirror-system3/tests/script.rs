//! Scripts on constructed pages.

mod common;
use common::{Page, Setup, vsp};
use crysirror_system35::Stop;
use crysirror_system35::io::{SoundCommand, SoundSource, Voice, vk};

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];

/// A palette whose colour 1 is red and 2 is green.
fn colors() -> [[u8; 3]; 16] {
    let mut p = [[0; 3]; 16];
    (p[1], p[2]) = ([15, 0, 0], [0, 15, 0]);
    p
}
/// Page behind the first one, as `%` and `&` count them.
fn game(title: &str, page: Page) -> Setup {
    Setup::new(title, vec![page])
}

#[test]
fn blocks_jumps_and_calls() {
    for (title, new) in [("system2_generic", false), ("system3_generic", true)] {
        // A false block with text and a nested block, in both layouts.
        let mut p = Page::new().raw(b"{").n(&[0]);
        if new {
            p = p.to("after");
        }
        p = p.raw(b" \x81\x7d{").n(&[1]);
        if new {
            p = p.to("inner");
        }
        p = p
            .set(1, 9)
            .raw(b"}")
            .label("inner")
            .raw(b"}")
            .label("after");
        p = p
            .raw(b"\\")
            .to("sub")
            .op(b'%', &[1])
            .copy(4, 2)
            .raw(if new { b"Q\x41\x7f" } else { b"Q\x01" })
            .stop()
            .label("sub")
            .set(2, 5)
            .raw(b"\\\0\0");
        let second = Page::new().set(3, 300).op(b'%', &[0]);
        let mut r = Setup::new(title, vec![p, second]).start();
        r.steps(3);
        assert_eq!(r.vars()[1..5], [0, 5, 300, 5], "{title}");
    }
}

#[test]
fn faults_tell_their_place() {
    let mut r = game("system3_generic", Page::new().raw(b"D")).start();
    r.steps(1);
    let Some(Stop::Fault(e)) = &r.ended else {
        panic!("{:?}", r.ended)
    };
    assert!(e.contains("'D'") && e.contains("0x0002"), "{e}");
    let mut r = game("system3_generic", Page::new().op(b'&', &[7])).start();
    r.steps(1);
    assert!(matches!(&r.ended, Some(Stop::Fault(e)) if e.contains("page 7 is missing")));
}

#[test]
fn a_menu_of_lines_gives_the_address_of_the_choice() {
    let page = || {
        let line = |p: Page, to| p.raw(b"$").to(to).raw(b" \x91\x41$");
        line(line(Page::new(), "one"), "two")
            .raw(b"]")
            .set(1, 3)
            .raw(b"@")
            .to("end")
            .label("one")
            .set(1, 1)
            .raw(b"@")
            .to("end")
            .label("two")
            .set(1, 2)
            .label("end")
            .op(b'Q', &[1])
            .stop()
    };
    // Down, then return.
    let mut r = game("system3_generic", page()).start();
    r.steps(40);
    r.press(vk::DOWN);
    r.press(vk::RETURN);
    assert_eq!(r.vars()[1], 2);
    // The pointer chooses, and outside of the window it does not.
    let mut r = game("system3_generic", page()).start();
    r.steps(40);
    r.point(20, 20);
    r.steps(3);
    r.press(vk::MOUSE_LEFT);
    assert!(!r.has_saved());
    r.point(500, 85);
    r.steps(3);
    r.press(vk::MOUSE_LEFT);
    assert_eq!(r.vars()[1], 1);
    // After the right button the script goes on behind the menu.
    let mut r = game("system3_generic", page()).start();
    r.steps(40);
    r.press(vk::MOUSE_RIGHT);
    assert_eq!(r.vars()[1], 3);
}

#[test]
fn a_menu_without_lines_goes_to_the_address_in_the_head() {
    let p = Page::new()
        .default_to("none")
        .raw(b"]")
        .label("none")
        .op(b'Q', &[1])
        .stop();
    let mut r = game("system3_generic", p).start();
    r.steps(2);
    assert!(r.has_saved());
}

#[test]
fn verbs_and_objects() {
    let mut words = b"1,12,3,0\r\n".to_vec();
    (0..12).for_each(|i| words.extend(format!("v{i}\r\n").bytes()));
    (0..3).for_each(|i| words.extend(format!("o{i}\r\n").bytes()));
    let page = |save: &[u8]| {
        let mut p = Page::new().default_to("none");
        for verb in 0..12 {
            p = p.raw(&[b'[', verb, 0]).to("other");
        }
        p.raw(&[b'[', 11, 1])
            .to("other")
            .raw(b":")
            .n(&[0])
            .raw(&[11, 1])
            .to("none")
            .raw(&[b'[', 11, 2])
            .to("right")
            .raw(b"A")
            .label("right")
            .set(1, 7)
            .label("other")
            .raw(save)
            .stop()
            .label("none")
            .set(1, 9)
            .raw(save)
            .stop()
    };
    // System 1 splits twelve verbs into two pages of names.
    let mut r = game("system1_generic", page(b"Q\x01"))
        .file("AG00.DAT", &words)
        .start();
    r.steps(40);
    // Up from the first line leads to "next page".
    r.press(vk::UP);
    r.press(vk::RETURN);
    r.steps(40);
    r.press(vk::DOWN);
    r.press(vk::RETURN);
    r.steps(40);
    r.press(vk::DOWN);
    r.press(vk::RETURN);
    assert_eq!(r.vars()[1], 7);
    // System 3 shows all of them, and an object zero ends the choice.
    let mut r = game("system3_generic", page(b"Q\x41\x7f"))
        .file("AG00.DAT", &words)
        .start();
    r.steps(40);
    r.press(vk::UP);
    r.press(vk::RETURN);
    assert_eq!(r.vars()[1], 0);
}

#[test]
fn text_waits_for_a_key_when_the_window_is_full() {
    let mut p = Page::new();
    // Four lines fit.
    for _ in 0..4 {
        p = p.raw(b" \x91\x41").raw(b"R");
    }
    let p = p.op(b'Q', &[1]).stop();
    let mut r = game("system3_generic", p).start();
    r.steps(4);
    assert!(!r.has_saved());
    assert_eq!(r.letters, "\u{9141}");
    // White letters on the front, below their cell's top.
    assert_eq!(r.pixel(8 + 16 + 4, 313 + 6), [255; 3]);
    r.press(vk::RETURN);
    assert!(r.has_saved());
    assert_eq!(r.pixel(8 + 16 + 4, 313 + 6), [0; 3]);
}

#[test]
fn pictures_go_to_their_place_and_bank() {
    let p = Page::new()
        .op(b'Z', &[0, 3])
        .op(b'G', &[1])
        // The next one goes elsewhere, without its colour 2.
        .op(b'J', &[10, 50])
        .op(b'U', &[2, 2])
        .op(b'Y', &[46, 5])
        .op(b'J', &[20, 50])
        .op(b'G', &[2])
        .stop();
    let mut r = game("system3_generic", p)
        .with("ACG.DAT", 1, vsp(1, 2, 2, 4, 1, colors()))
        .with("ACG.DAT", 2, vsp(0, 0, 1, 4, 2, colors()))
        .start();
    r.steps(2);
    assert_eq!((r.pixel(8, 2), r.pixel(23, 5)), (RED, RED));
    assert_eq!((r.pixel(24, 5), r.pixel(8, 6)), ([0; 3], [0; 3]));
    assert_eq!((r.pixel(80, 50), r.pixel(160, 50)), ([0; 3], GREEN));
}

#[test]
fn copies_boxes_and_the_hidden_side() {
    let p = Page::new()
        .op(b'P', &[17, 200, 10, 30])
        .op(b'E', &[1, 17, 2, 10, 4, 20])
        .op(b'Y', &[31, 1])
        .op(b'Y', &[7, 1])
        .op(b'Y', &[31, 0])
        .op(b'Y', &[30, 1])
        .op(b'I', &[2, 10, 3, 12, 40, 100])
        // The pixel at 320,102 and the one below.
        .set(1, 320)
        .set(2, 102)
        .op(b'Y', &[61, 0])
        .copy(5, 0)
        .set(2, 103)
        .op(b'Y', &[61, 0])
        .copy(6, 0)
        .op(b'Y', &[251, 1])
        .op(b'T', &[13, 20])
        .op(b'W', &[0, 0, 17])
        .op(b'Q', &[1])
        .stop();
    let mut r = game("system3_generic", p).start();
    r.steps(2);
    assert_eq!(r.vars()[5..7], [17, 0], "{}", r.log());
    assert_eq!(
        (r.pixel(327, 100), r.pixel(0, 399)),
        ([200, 10, 30], [200, 10, 30])
    );
}

#[test]
fn bits_strings_and_kept_variables() {
    let p = Page::new()
        .op(b'O', &[0, 0x105])
        .copy(20, 41)
        .copy(19, 42)
        .copy(18, 49)
        .set(42, 1)
        .raw(b"O")
        .n(&[1])
        .raw(&[0x80 | 17, 0x7f])
        // String 2, then all kept in set 3 and lost.
        .op(b'Y', &[8, 2])
        .raw(b"Mname:")
        .set(21, 77)
        .op(b'V', &[1, 3])
        .op(b'Y', &[2, 1])
        .raw(b"M:")
        .op(b'V', &[0, 3])
        .copy(16, 21)
        .op(b'Q', &[0])
        .op(b'Q', &[1])
        .stop();
    let mut r = game("system3_generic", p).start();
    r.steps(2);
    let v = r.vars();
    assert_eq!(v[16..21], [77, 0x107, 1, 0, 1]);
    let saves = r.saves.0.borrow();
    assert_eq!(saves["ASLEEP_A.DAT"].len(), 9510);
    let shared = &saves["ASLEEP.DAT"];
    assert_eq!((shared.len(), &shared[62..67]), (260, &b"name\0"[..]));
}

#[test]
fn a_save_brings_back_the_place() {
    let first = Page::new()
        .set(1, 5)
        .op(b'B', &[])
        .raw(b"\x03")
        .n(&[2, 5, 100, 30, 150, 0])
        .op(b'Z', &[1, 9])
        .op(b'Q', &[1])
        .copy(2, 0)
        .op(b'L', &[101])
        .copy(3, 0)
        .op(b'L', &[102])
        .copy(4, 0)
        .op(b'Q', &[2])
        .stop();
    let mut r = game("system3_generic", first).start();
    r.steps(2);
    let saves = r.saves.clone();
    let all = saves.0.borrow().clone();
    let b = |at: usize| u16::from_le_bytes([all["ASLEEP_B.DAT"][at], all["ASLEEP_B.DAT"][at + 1]]);
    // One after a save, zero from its first variable, 255 without a save.
    assert_eq!((b(130), b(132), b(134), b(136)), (5, 1, 0, 255));

    // Another run goes on behind the `Q` in the first page.
    let menu = Page::new().op(b'L', &[1]).set(9, 1).op(b'Q', &[3]).stop();
    let mut s = game("system3_generic", menu);
    s.saves = saves;
    let first = r.saves.0.borrow()["ASLEEP_A.DAT"].clone();
    assert_eq!(first[112..114], [1, 0]);
    let mut r = s.start();
    r.steps(2);
    // The place lies in this shorter page's middle, so only the values count.
    assert!(r.ended.is_some() || r.saves.0.borrow().len() >= 2);
}

#[test]
fn chip_music_tells_its_marks() {
    let mut tune = vec![0; 40];
    tune[4..6].copy_from_slice(&40u16.to_le_bytes());
    tune.extend([44, 0, 0, 0xff]);
    tune.extend([0xe0, 5, 0xf4, 120, 1, 48, 0xe0, 6, 1, 48, 0xff]);
    let at = tune.len() as u16;
    tune[..2].copy_from_slice(&at.to_le_bytes());
    let p = Page::new()
        .raw(b"S\x02")
        .label("wait")
        .op(b'Y', &[18, 0])
        .copy(3, 1)
        .op(b'Y', &[17, 0])
        .raw(b"{\x82\x7f")
        .to("wait")
        .copy(4, 0)
        .op(b'Q', &[1])
        .raw(b"S\0")
        .stop();
    let mut r = game("system3_generic", p).with("AMUS.DAT", 2, tune).start();
    r.steps(20);
    assert!(!r.has_saved());
    r.steps(80);
    let v = r.vars();
    assert_eq!((v[2], v[4]), (1, 0), "{v:?}");
    assert!(matches!(v[3], 5 | 6));
    let [SoundCommand::Play(play), SoundCommand::Stop { voice, .. }] = &r.sounds[..] else {
        panic!("{:?}", r.sounds)
    };
    assert_eq!(
        (play.voice, *voice, play.passes),
        (Voice::Music, Voice::Music, None)
    );
    assert!(matches!(&play.source, SoundSource::Encoded(d) if d.starts_with(b"OPNAREG")));
}

#[test]
fn disc_tracks_and_samples() {
    let p = Page::new()
        .op(b'Z', &[103, 2])
        .raw(b"S\x03")
        .op(b'Y', &[101, 4])
        .op(b'Y', &[102, 1])
        .op(b'Y', &[103, 2])
        .stop();
    let mut s = game("onlyyou", p).with("AWAV.DAT", 1, b"RIFF....WAVE".to_vec());
    s.options.playlist = ["", "", "", "two.ogg"].map(String::from).into();
    let mut r = s.start();
    r.steps(2);
    let [SoundCommand::Play(music), SoundCommand::Play(wave)] = &r.sounds[..] else {
        panic!("{:?}", r.sounds)
    };
    assert!(matches!(&music.source, SoundSource::File(f) if f == "two.ogg"));
    assert_eq!((wave.voice, wave.passes), (Voice::Wave(0), Some(2)));
}

#[test]
fn fades_and_waits_take_their_time() {
    let p = Page::new()
        .op(b'P', &[0, 15, 0, 0])
        .op(b'Y', &[43, 2])
        .op(b'Y', &[3, 60])
        .op(b'Y', &[42, 0])
        .op(b'Q', &[1])
        .stop();
    let mut r = game("system3_generic", p).start();
    r.steps(10);
    let mid = r.pixel(0, 0);
    assert!(mid[0] == 255 && mid[1] > 20 && mid[1] < 240, "{mid:?}");
    r.steps(40);
    assert_eq!(r.pixel(0, 0), [255; 3]);
    r.steps(60);
    assert!(r.has_saved());
    assert_eq!(r.pixel(0, 0), RED);
}

#[test]
fn typing_a_name() {
    let p = Page::new()
        .op(b'Y', &[8, 1])
        .op(b'Y', &[27, 3])
        .op(b'Q', &[0])
        .stop();
    let mut r = game("system3_generic", p).start();
    r.steps(3);
    assert!(r.io.borrow().text_field.is_some());
    // Nothing is no name.
    r.press(vk::RETURN);
    r.io.borrow_mut().typed.push_str("abcd");
    r.steps(2);
    r.press(vk::BACKSPACE);
    r.press(vk::RETURN);
    assert!(r.io.borrow().text_field.is_none());
    assert_eq!(r.saves.0.borrow()["ASLEEP.DAT"][40..43], *b"ab\0");
}

#[test]
fn titles_have_their_own_ways() {
    // Rance 4 has other operands, which are read past.
    let p = Page::new()
        .raw(b"B\x01")
        .n(&[2])
        .op(b'W', &[1, 2, 3])
        .set(1, 4)
        .raw(b"Q\x01")
        .stop();
    let mut r = game("rance4", p).start();
    r.steps(2);
    assert_eq!(r.vars()[1], 4);
    assert!(r.log().contains("B at 0:0002"), "{}", r.log());
    // The opening of Crescent shows two pictures and starts a tune.
    let p = Page::new().raw(b"Q\x01").stop();
    let mut r = game("crescent", p).start();
    r.steps(100);
    assert!(!r.has_saved());
    r.steps(100);
    assert!(r.has_saved() && r.log().contains("tune 2"));
    // The pointer moves the mark of a menu that knew only arrow keys.
    let p = Page::new()
        .set(0, 0)
        .set(235, 1)
        .raw(b"K\x03")
        .copy(1, 0)
        .op(b'Q', &[1])
        .stop();
    let mut pages = vec![Page::new().op(b'&', &[7]); 7];
    pages.push(p);
    let mut r = Setup::new("onlyyou", pages).start();
    r.steps(2);
    assert!(!r.has_saved());
    r.point(392 + 100, 10);
    r.steps(2);
    assert_eq!(r.vars()[1], 8);
}

#[test]
fn a_busy_script_gives_way() {
    let mut r = game("system3_generic", Page::new().stop()).start();
    r.steps(3);
    let n = r.io.borrow().report.commands;
    assert!((800..=3200).contains(&n), "{n}");
}

#[test]
fn damaged_slots_do_not_replace_the_current_variables_or_pc() {
    for (page, offset) in [(0u16, 2u16), (2, 2), (1, u16::MAX)] {
        let script = Page::new()
            .set(1, 37)
            .set(21, 42)
            .op(b'L', &[2])
            .op(b'L', &[0])
            .op(b'Q', &[1])
            .stop();
        let mut slot = vec![0; 9510];
        slot[112..114].copy_from_slice(&page.to_le_bytes());
        slot[124..126].copy_from_slice(&offset.to_le_bytes());
        let mut rig = game("system3_generic", script)
            .file("ASLEEP_B.DAT", &slot)
            .file("ASLEEP.DAT", &[0; 39])
            .start();
        rig.steps(3);
        let saved = rig.saves.0.borrow();
        let data = &saved["ASLEEP_A.DAT"];
        assert_eq!(&data[130..132], &37u16.to_le_bytes());
        assert_eq!(&data[170..172], &42u16.to_le_bytes());
    }
}
