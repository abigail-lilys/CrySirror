//! Small AI6WIN programs assembled here, with no installed game.
mod common;
use common::*;
use crysirror_ai5win::profile::Game;
use crysirror_system35::{Stop, io::vk};

fn lit(code: &mut Vec<u8>, n: u32) {
    code.push(0x32);
    code.extend(n.to_be_bytes());
}
fn call(code: &mut Vec<u8>, n: u32, op: u32) {
    lit(code, op);
    lit(code, n);
    code.push(0x18);
}
fn host(code: Vec<u8>) -> Host {
    let mut bytes = 1u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend(code);
    Setup::new(Game::WordsWorth).file("START.MES", bytes).run()
}

#[test]
fn relative_jump_skips_invalid_opcode_and_timer_yields() {
    let mut code = vec![0x15, 0, 0, 0, 6, 0xe0];
    lit(&mut code, 0);
    lit(&mut code, 64);
    call(&mut code, 29, 0);
    code.push(0);
    let mut h = host(code);
    h.steps(2);
    assert!(h.end.is_none(), "{:?}", h.end);
    h.steps(6);
    assert!(matches!(h.end, Some(Stop::Quit)), "{:?}", h.end);
}

#[test]
fn branch_outside_program_faults() {
    let mut h = host(vec![0x15, 0, 0, 0, 5]);
    h.steps(2);
    assert!(matches!(h.end,Some(Stop::Fault(ref message)) if message.contains("jump")));
}

#[test]
fn choice_returns_one_based_index_to_the_vm() {
    let mut code = Vec::new();
    lit(&mut code, u32::MAX);
    call(&mut code, 1, 0);
    for i in 0..2 {
        lit(&mut code, i);
        code.push(0x1a);
        code.extend((code.len() as u32 + 8).to_be_bytes());
        code.extend([10, b'A' + i as u8, 0, 0]);
    }
    call(&mut code, 31, 11);
    lit(&mut code, 2);
    code.push(0x42);
    code.push(0x14);
    code.extend((code.len() as u32 + 5).to_be_bytes());
    code.push(0);
    code.push(0xe0);
    let mut h = host(code);
    h.steps(5);
    assert!(h.end.is_none(), "{:?}", h.end);
    h.press(vk::DOWN).press(vk::RETURN);
    assert!(matches!(h.end, Some(Stop::Quit)), "{:?}", h.end);
}

#[test]
fn missing_movie_does_not_fall_through() {
    let mut code = b"3gone.vsd\0".to_vec();
    call(&mut code, 24, 0);
    code.push(0);
    let mut h = host(code);
    h.steps(4);
    assert!(matches!(h.end,Some(Stop::Fault(ref message)) if message.contains("movie")));
}

#[cfg(feature = "runtime")]
fn movie_case(vsd: Vec<u8>) -> Host {
    let mut code = vec![0; 4];
    code.extend(b"3clip.vsd\0");
    call(&mut code, 24, 0);
    call(&mut code, 24, 3);
    code.push(0);
    let movies = arc(&[("clip.vsd", &vsd), ("next.vsd", b"not part of the stream")]);
    Setup::new(Game::WordsWorth)
        .ini("[MOVIE]\nFILE=MOVIE.ARC\n")
        .file("START.MES", code)
        .file("MOVIE.ARC", movies)
        .run()
}

#[test]
#[cfg(feature = "runtime")]
fn vsd_waits_for_completion_or_a_fresh_click_and_bounds_reader_to_member() {
    for pad in [0, 1024] {
        let mut vsd = b"VSD1\x03\0\0\0abc".to_vec();
        vsd.resize(vsd.len() + pad, 0);
        vsd.extend([0, 0, 1, 0xba, 9, 8, 7]);
        let mut h = movie_case(vsd);
        h.io.borrow_mut().keys.0[vk::MOUSE_LEFT] = true;
        h.steps(3);
        assert!(h.end.is_none(), "{:?}", h.end);
        let reader = h.io.borrow_mut().movie.take().unwrap();
        assert_eq!(reader.len().unwrap(), 7);
        let mut bytes = [0; 12];
        assert_eq!(reader.read_at(0, &mut bytes).unwrap(), 7);
        assert_eq!(bytes[..7], [0, 0, 1, 0xba, 9, 8, 7]);
        h.io.borrow_mut().keys.0[vk::MOUSE_LEFT] = false;
        h.steps(2);
        if pad == 0 {
            h.io.borrow_mut().movie_playing = false;
            h.steps(2);
        } else {
            h.press(vk::MOUSE_LEFT);
        }
        assert!(matches!(h.end, Some(Stop::Quit)), "{:?}", h.end);
        assert!(!h.io.borrow().movie_playing);
    }
}

#[test]
#[cfg(feature = "runtime")]
fn invalid_vsd_header_and_padding_fault_without_publishing() {
    for data in [
        &b"VSD1\xff\xff\xff\xff"[..],
        b"VSD1\0\0\0\0!\0\0\x01\xba",
        b"bad!\0\0\0\0\0\0\x01\xba",
    ] {
        let mut h = movie_case(data.to_vec());
        h.steps(3);
        assert!(
            matches!(h.end,Some(Stop::Fault(ref message)) if message.contains("VSD1")),
            "{:?}",
            h.end
        );
        assert!(h.io.borrow().movie.is_none());
    }
}

#[test]
fn panel_cancel_and_empty_load_return_to_the_script() {
    for op in [17, 18] {
        let mut code = vec![];
        lit(&mut code, 0);
        call(&mut code, 31, op);
        code.push(0x14);
        code.extend((code.len() as u32 + 5).to_be_bytes());
        code.push(0xe0);
        code.push(0);
        let mut h = host(code);
        h.steps(6);
        if op == 18 {
            h.press(vk::RETURN);
            assert!(h.end.is_none());
        }
        h.press(vk::ESCAPE);
        assert!(matches!(h.end, Some(Stop::Quit)), "{:?}", h.end);
        assert!(h.saves.borrow().is_empty());
    }
}
#[test]
fn checkpoint_restarts_page_with_saved_flags_and_typed_variables() {
    let mut code = vec![];
    lit(&mut code, 17);
    code.extend([4, 0x14]);
    let fresh = code.len();
    code.extend([0; 4]);
    // Loaded page must see a nonzero flag and the saved string.
    lit(&mut code, 2);
    code.push(2);
    lit(&mut code, 9);
    code.push(4);
    code.extend_from_slice(b"3name\0");
    code.extend([0x42, 0x3a, 0x14]);
    code.extend((code.len() as u32 + 4 + 1).to_be_bytes());
    code.push(0);
    code.push(0xe0);
    let offset = code.len() as u32;
    code[fresh..fresh + 4].copy_from_slice(&offset.to_be_bytes());
    lit(&mut code, 1);
    lit(&mut code, 2);
    code.push(0x0c);
    code.extend_from_slice(b"3name\0");
    lit(&mut code, 9);
    code.push(0x0e);
    lit(&mut code, 0);
    call(&mut code, 31, 17);
    call(&mut code, 14, 2);
    lit(&mut code, 0);
    lit(&mut code, 2);
    code.push(0x0c);
    lit(&mut code, 0);
    lit(&mut code, 9);
    code.push(0x0e);
    lit(&mut code, 1);
    call(&mut code, 14, 1);
    code.push(0xe0);
    let mut h = host(code);
    h.steps(5).press(vk::RETURN).steps(6);
    assert!(matches!(h.end, Some(Stop::Quit)), "{:?}", h.end);
    assert!(h.save("WWPAGE001").windows(4).any(|s| s == b"name"));
}

fn store(code: &mut Vec<u8>, op: u8, i: u32, n: u32) {
    lit(code, n);
    lit(code, i);
    code.push(op);
}
fn expect_true(code: &mut Vec<u8>) {
    // False goes to an invalid instruction, true skips over it.
    code.push(0x14);
    code.extend((code.len() as u32 + 9).to_be_bytes());
    code.push(0x15);
    code.extend((code.len() as u32 + 5).to_be_bytes());
    code.push(0xe0);
}
fn expect_at(code: &mut Vec<u8>, op: u8, i: u32, n: u32) {
    lit(code, i);
    code.push(op);
    lit(code, n);
    code.push(0x42);
    expect_true(code);
}
fn assert_run(mut code: Vec<u8>) {
    code.push(0);
    let mut h = host(code);
    h.steps(24);
    assert!(matches!(h.end, Some(Stop::Quit)), "{:?}", h.end);
}

#[test]
fn distinct_memory_widths_and_typed_params() {
    let mut c = Vec::new();
    for (op, n) in [
        (12, 0x1234),
        (13, 0x13456),
        (14, 37),
        (17, 0x125),
        (18, 0x16789),
        (19, 0xfedcba98),
    ] {
        store(&mut c, op, 7, n);
    }
    c.extend(b"3v\0");
    lit(&mut c, u32::MAX);
    c.push(0x34);
    lit(&mut c, 7);
    c.push(15);
    for (op, n) in [
        (2, 0x34),
        (3, 0x3456),
        (4, 37),
        (7, 0x25),
        (8, 0x6789),
        (9, 0xfedcba98),
    ] {
        expect_at(&mut c, op, 7, n);
    }
    lit(&mut c, 7);
    c.push(5);
    c.extend(b"3v-1\0");
    c.push(0x42);
    expect_true(&mut c);
    assert_run(c)
}

fn procedure(code: &mut Vec<u8>, id: u32, body: impl FnOnce(&mut Vec<u8>)) {
    lit(code, 1);
    lit(code, id);
    code.push(0x16);
    let p = code.len();
    code.extend([0; 4]);
    body(code);
    let dest = code.len() as u32;
    code[p..p + 4].copy_from_slice(&dest.to_be_bytes());
}
#[test]
fn library_returns_preserve_values_and_isolate_arguments() {
    let mut c = vec![];
    procedure(&mut c, 1, |c| {
        lit(c, 0);
        c.push(6);
        lit(c, 1);
        c.push(0x34);
        lit(c, 0);
        c.push(0x10);
        lit(c, 0);
        c.extend([6, 1]); // no immediate or padding after RETURN
    });
    procedure(&mut c, 2, |c| {
        lit(c, 0);
        c.push(6);
        lit(c, 1);
        c.push(0x17);
        lit(c, 0);
        c.extend([6, 0x34, 0]);
    });
    lit(&mut c, 10);
    lit(&mut c, 20);
    lit(&mut c, 2);
    c.extend([0x17, 0x34]);
    lit(&mut c, 51);
    c.push(0x42);
    expect_true(&mut c);
    assert_run(c)
}

#[test]
fn supplementary_text_escapes_and_markers() {
    let mut c = vec![];
    for (i, v) in [(42, 11), (43, 25), (31, 17)] {
        store(&mut c, 14, i, v);
    }
    c.extend(b"\x0bextra\0\x1b\x01");
    expect_at(&mut c, 4, 46, 11);
    expect_at(&mut c, 4, 47, 25);
    c.extend([0x1b, 0, 0x19, 0, 0, 1, 2]);
    expect_at(&mut c, 4, 47, 42);
    expect_at(&mut c, 4, 48, 258);
    lit(&mut c, 1);
    for i in 0..4 {
        lit(&mut c, i);
    }
    c.extend([0x1c, 0x1d, 0xfa, 0xfb, 0xfc, 0xfd, 0xfe, 0xff]);
    expect_true(&mut c);
    assert_run(c)
}

#[test]
fn rand_consumes_one_signed_bound() {
    let mut c = vec![];
    for n in [0, u32::MAX, 1, 5, 8] {
        lit(&mut c, n);
        c.push(0x39);
        lit(&mut c, if n == 5 || n == 8 { n } else { 1 });
        c.push(0x3e);
        expect_true(&mut c);
    }
    assert_run(c)
}

#[test]
fn flag_range_writes_preserve_sibling_banks() {
    let mut c = vec![];
    for (write, op, n) in [(12, 7, 24), (13, 8, 520), (17, 9, 7), (15, 10, 3456)] {
        store(&mut c, write, 2, n);
        for i in [1, 2, 4] {
            lit(&mut c, i);
        }
        call(&mut c, 14, op);
        store(&mut c, write, 2, 0);
    }
    for (read, op, n) in [(2, 3, 24), (3, 4, 520), (7, 5, 7), (5, 6, 3456)] {
        for i in [1, 2, 4] {
            lit(&mut c, i);
        }
        call(&mut c, 14, op);
        expect_at(&mut c, read, 2, n);
    }
    assert_run(c)
}

#[test]
fn read_marks_are_bit_packed_and_reload_after_clear() {
    let mut c = vec![];
    lit(&mut c, 17);
    call(&mut c, 25, 0);
    for i in [0, 7, 8, 16, 17] {
        lit(&mut c, i);
        call(&mut c, 25, 4);
    }
    call(&mut c, 25, 3);
    call(&mut c, 25, 1);
    lit(&mut c, 7);
    call(&mut c, 25, 5);
    lit(&mut c, 0);
    c.push(0x42);
    expect_true(&mut c);
    call(&mut c, 25, 2);
    for i in [0, 1, 7, 8, 15, 16, 17] {
        lit(&mut c, i);
        call(&mut c, 25, 5);
        lit(&mut c, u32::from(matches!(i, 0 | 7 | 8 | 16)));
        c.push(0x42);
        expect_true(&mut c);
    }
    assert_run(c);
}
#[test]
fn ini_fallback_and_numeric_and_string_updates() {
    let mut c = vec![];
    for op in [0, 1, 0, 3, 2] {
        if op >= 2 {
            c.extend(b"\x33value\0");
        } else {
            lit(&mut c, if op == 1 { u32::MAX } else { 42 });
        }
        c.extend(b"\x33KEY\0\x33SECTION\0");
        call(&mut c, 26, op);
    }
    c.extend(b"\x33value\0");
    c.push(0x42);
    expect_true(&mut c);
    for v in [u32::MAX, 42] {
        lit(&mut c, v);
        c.push(0x42);
        expect_true(&mut c);
    }
    assert_run(c);
}

#[test]
fn cursor_globals_preserve_each_out_of_bounds_coordinate() {
    let mut c = vec![];
    for (x, y) in [(80, 100), (640, 240), (u32::MAX, 480)] {
        lit(&mut c, y);
        lit(&mut c, x);
        call(&mut c, 12, 3);
    }
    call(&mut c, 12, 2);
    expect_at(&mut c, 4, 27, 80);
    expect_at(&mut c, 4, 28, 240);
    for (group, selector, arg) in [(27, 1, 256), (15, 7, 0), (16, 8, 0), (17, 8, 0)] {
        lit(&mut c, arg);
        call(&mut c, group, selector);
        lit(&mut c, 0);
        c.push(0x42);
        expect_true(&mut c);
    }
    assert_run(c);
}

#[test]
fn operators_preserve_signed_order_and_native_wraparound() {
    let mut c = vec![];
    let cases: [(u8, i32, i32, i32); 23] = [
        (0x34, i32::MAX, 1, i32::MIN),
        (0x35, -5, 7, -12),
        (0x36, -7, -6, 42),
        (0x37, -7, 2, -3),
        (0x37, i32::MIN, -1, i32::MIN),
        (0x37, 5, 0, 0),
        (0x38, -7, 2, -1),
        (0x38, 5, 0, 0),
        (0x3a, 2, 4, 1),
        (0x3a, -1, 0, 0),
        (0x3b, 0, -2, 1),
        (0x3b, 0, 0, 0),
        (0x3c, 12, 10, 8),
        (0x3d, 12, 10, 14),
        (0x3e, -1, 1, 1),
        (0x3f, -1, 1, 0),
        (0x40, 1, 1, 1),
        (0x41, 1, 1, 1),
        (0x40, 2, -1, 0),
        (0x41, -2, -1, 0),
        (0x42, 0, 0, 1),
        (0x43, -2, -2, 0),
        (0x43, 1, 0, 1),
    ];
    for (op, left, right, expected) in cases {
        lit(&mut c, left as u32);
        lit(&mut c, right as u32);
        c.push(op);
        lit(&mut c, expected as u32);
        c.push(0x42);
        expect_true(&mut c);
    }
    c.extend(b"\x33id=\0");
    lit(&mut c, (-5i32) as u32);
    c.extend(b"\x34\x33id=-5\0\x42");
    expect_true(&mut c);
    assert_run(c);
}

#[test]
fn malformed_native_slot_is_not_an_empty_page() {
    let mut c = vec![];
    lit(&mut c, 1);
    call(&mut c, 14, 1);
    let mut page = vec![1, 0, 0, 0, 0, 0, 0, 0];
    page.extend(c);
    let mut h = Setup::new(Game::WordsWorth)
        .file("START.MES", page)
        .file("save/FLAG001", vec![0; 259])
        .run();
    h.steps(4);
    assert!(
        matches!(h.end,Some(Stop::Fault(ref msg)) if msg.contains("truncated FLAG")),
        "{:?}",
        h.end
    );
}

#[test]
fn quit_requires_confirmation_and_cancel_resumes() {
    let mut c = vec![];
    call(&mut c, 31, 26);
    c.push(0xe0);
    for cancel in [true, false] {
        let mut h = host(c.clone());
        h.steps(8);
        assert!(h.end.is_none());
        if cancel {
            h.press(vk::ESCAPE);
            assert!(matches!(h.end, Some(Stop::Fault(_))));
        } else {
            h.press(vk::DOWN).press(vk::RETURN);
            assert!(matches!(h.end, Some(Stop::Quit)));
        }
    }
}

#[test]
fn gallery_view_separates_exit_advance_and_next_item() {
    for (key, expected) in [(vk::ESCAPE, 0), (vk::RETURN, 1), (vk::RIGHT, 2)] {
        let mut c = vec![];
        call(&mut c, 31, 39);
        lit(&mut c, expected);
        c.push(0x42);
        expect_true(&mut c);
        c.push(0);
        let mut h = host(c);
        h.steps(8);
        assert!(h.end.is_none());
        h.press(key);
        assert!(matches!(h.end, Some(Stop::Quit)), "{:?}", h.end);
    }
}

#[test]
fn inline_name_reaches_the_message_wait() {
    let mut c = vec![];
    lit(&mut c, 0);
    call(&mut c, 31, 14);
    call(&mut c, 23, 3);
    c.push(0);
    let mut h = host(c);
    h.steps(8);
    assert!(h.end.is_none());
    h.press(vk::RETURN);
    assert!(matches!(h.end, Some(Stop::Quit)));
}

#[test]
fn music_room_uses_the_archive_and_returns_on_cancel() {
    let mut c = vec![0; 4];
    call(&mut c, 31, 35);
    c.push(0);
    let mut h = Setup::new(Game::WordsWorth)
        .file("START.MES", c)
        .file(
            "MUSIC.ARC",
            arc(&[("TEST.WAV", b"test sound"), ("OTHER.WAV", b"second sound")]),
        )
        .run();
    h.steps(8).press(vk::RETURN).steps(6);
    assert_eq!(h.played().len(), 1, "{:?} {:?}", h.end, h.log());
    assert_eq!(&*h.played()[0], b"test sound");
    h.press(vk::ESCAPE);
    assert!(matches!(h.end, Some(Stop::Quit)), "{:?}", h.end);
}
