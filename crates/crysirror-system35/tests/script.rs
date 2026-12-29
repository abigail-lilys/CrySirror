//! Scenario commands on constructed pages.

mod common;
use common::*;
use crysirror_system35::Stop;
use crysirror_system35::io::{Kind, SoundCommand, Voice, vk};

fn page() -> Page {
    Page::new(b"S350")
}

#[test]
fn arithmetic_saturates() {
    let p = page()
        .set(1, 10)
        .raw(&[0x10, 0x81])
        .n(&[5])
        .set(2, 3)
        .raw(&[0x11, 0x82])
        .n(&[9])
        .set(3, 0x3000)
        .raw(&[0x12, 0x83])
        .n(&[100])
        // (2 + 3) * 4
        .raw(&[b'!', 0x84, 0x42, 0x43, 0x79, 0x44, 0x77, 0x7f])
        // 7 >= 7, then 5 mod 3
        .raw(&[b'!', 0x85, 0x47, 0x47, 0xc0, 4, 0x7f])
        .raw(&[b'!', 0x86, 0x45, 0x43, 0xc0, 2, 0x7f])
        .dump();
    let mut r = Setup::pages(vec![p]).start();
    r.steps(3);
    assert_eq!(r.vars()[1..7], [15, 0, 65535, 20, 1, 2]);
}

#[test]
fn loops_calls_and_conditions() {
    let (mut exit, mut sub, mut skip) = (0, 0, 0);
    let p = page().set(1, 1).set(2, 0);
    // for var1 = 1 to 5: var2 += var1
    let head = p.0.len() as u32;
    let first = p
        .raw(b"<\x00\x01\x00")
        .hole(&mut exit)
        .v(&[1])
        .n(&[5, 1, 1]);
    let body = first.raw(&[0x10, 0x82, 0x81, 0x7f]);
    // The loop end jumps back to the second form of the head.
    let mut p = body.raw(b">");
    let at = p.0.len();
    p = p.raw(&[0; 4]);
    let again = p.0.len();
    p = p.raw(b"<\x01");
    let exit2 = p.0.len();
    p = p
        .raw(&[0; 4])
        .v(&[1])
        .n(&[5, 1, 1])
        .raw(&[0x10, 0x82, 0x81, 0x7f, b'>'])
        .raw(&(again as u32).to_le_bytes());
    p.0[at..at + 4].copy_from_slice(&(again as u32).to_le_bytes());
    p = p.fill(exit).fill(exit2);
    let _ = head;
    p = p
        .raw(b"\\")
        .hole(&mut sub)
        .raw(b"{")
        .n(&[0])
        .hole(&mut skip)
        .set(3, 9)
        .fill(skip);
    p = p.raw(b"%").n(&[1]).dump();
    p = p.fill(sub).set(4, 7).raw(b"\\\0\0\0\0");
    let second = page().set(5, 8).raw(b"%").n(&[0]);
    let mut r = Setup::pages(vec![p, second]).start();
    r.steps(3);
    assert_eq!(r.vars()[1..6], [6, 15, 0, 7, 8]);
}

#[test]
fn arrays_and_bulk_numbers() {
    let p = page()
        // Page 1 holds 8 values, bound to variable 30 with variable 1 as index.
        .raw(b"DC")
        .n(&[1, 7, 1])
        .raw(b"DS")
        .v(&[1, 30])
        .n(&[0, 1])
        .set(1, 3)
        .set(30, 77)
        .set(1, 0)
        .raw(&[b'!', 0x82, 0xc0, 1, 0, 30, 0x43, 0x7f, 0x7f])
        .raw(b"DI")
        .n(&[1])
        .v(&[3, 4])
        .set(5, 1)
        .set(6, 2)
        .raw(b"N+")
        .v(&[5])
        .n(&[10, 2])
        .raw(b"NO\0")
        .v(&[7, 5])
        .n(&[2])
        .raw(b"NP")
        .v(&[5, 5])
        .n(&[2])
        .v(&[8])
        .dump();
    let mut r = Setup::pages(vec![p]).start();
    r.steps(3);
    assert_eq!(r.vars()[2..9], [77, 1, 8, 11, 12, 0x8000, 1]);
}

#[test]
fn text_and_strings() {
    let p = page()
        .raw(b"MS")
        .n(&[1])
        .raw(b"abc:MS")
        .n(&[2])
        .raw(b"cd:MA")
        .n(&[1, 2])
        .raw(b"ML")
        .v(&[1])
        .n(&[1])
        .raw(b"MF")
        .v(&[2])
        .n(&[1, 2, 0])
        .raw(b"MC")
        .n(&[1, 1])
        .raw(&[b'!', 0x83, 0x80, 0x7f])
        .raw(b"MH")
        .n(&[3, 3, 42])
        .raw(b"MN\0")
        .n(&[3])
        .v(&[4])
        .dump();
    let mut r = Setup::pages(vec![p]).start();
    r.steps(3);
    // The number is right-aligned in full-width cells.
    assert_eq!(r.vars()[1..8], [5, 3, 1, 0x4081, 0x5382, 0x5182, 0]);
}

#[test]
fn drawing_reaches_the_frame() {
    let p = page()
        .raw(b"PS")
        .n(&[20, 200, 100, 50])
        .raw(b"CF")
        .n(&[10, 10, 20, 20, 20])
        .raw(b"CC")
        .n(&[10, 10, 5, 5, 100, 100])
        .raw(b"PT\x00")
        .v(&[1])
        .n(&[12, 12])
        .raw(b"PT\x01")
        .v(&[2, 3, 4])
        .n(&[102, 102])
        .dump();
    let mut r = Setup::pages(vec![p]).start();
    r.steps(3);
    assert_eq!((r.frame.width, r.frame.height), (640, 480));
    assert_eq!(r.pixel(29, 29), [200, 100, 50]);
    assert_eq!(r.pixel(30, 30), [0; 3]);
    assert_eq!(r.pixel(104, 104), [200, 100, 50]);
    assert_eq!(r.vars()[1..5], [20, 200, 100, 50]);
}

#[test]
fn pictures_keep_origin_and_palette() {
    let cg = picture(
        3,
        4,
        2,
        2,
        &[(17, [255, 0, 0]), (18, [0, 255, 0])],
        &[17, 18, 18, 17],
        None,
    );
    let p = page()
        .raw(b"G\0")
        .n(&[1])
        .raw(b"J\0")
        .n(&[50, 60])
        .raw(b"G\0")
        .n(&[1])
        .dump();
    let mut r = Setup::pages(vec![p]).with(Kind::Graphics, 0, cg).start();
    r.steps(3);
    assert_eq!([r.pixel(3, 4), r.pixel(4, 4)], [[255, 0, 0], [0, 255, 0]]);
    assert_eq!(
        [r.pixel(50, 60), r.pixel(51, 60)],
        [[255, 0, 0], [0, 255, 0]]
    );
}

#[test]
fn transitions_take_their_time() {
    let p = page()
        .raw(b"WW")
        .n(&[640, 960, 24])
        .raw(b"PS")
        .n(&[20, 255, 255, 255])
        .raw(b"CF")
        .n(&[0, 480, 640, 480, 20])
        .raw(b"CE")
        .n(&[0, 480, 640, 480, 0, 0, 31, 1, 0])
        .dump();
    let mut r = Setup::pages(vec![p]).start();
    r.steps(8);
    let half = r.pixel(5, 5)[0];
    assert!((60..200).contains(&half), "crossfade is at {half}");
    assert!(r.saves.0.borrow().is_empty());
    r.steps(12);
    assert_eq!(r.pixel(5, 5), [255; 3]);
    assert_eq!(r.vars().len(), 21);
}

#[test]
fn every_transition_ends_on_the_new_picture() {
    for no in (1..=53).chain([54]).filter(|n| ![43].contains(n)) {
        let p = page()
            .raw(b"WW")
            .n(&[640, 960, 16])
            .raw(b"PS")
            .n(&[20, 248, 252, 248])
            .raw(b"CF")
            .n(&[0, 480, 640, 480, 20])
            .raw(b"CE")
            .n(&[0, 480, 320, 200, 32, 16, no, 1, 1])
            .dump();
        let mut r = Setup::pages(vec![p]).start();
        r.steps(400);
        let want = if no == 29 { [0; 3] } else { [255; 3] };
        assert_eq!(r.pixel(40, 40), want, "transition {no}");
        assert_eq!(r.pixel(5, 5), [0; 3], "transition {no} left its area");
        r.vars();
    }
}

#[test]
fn messages_wait_for_a_key() {
    let p = page()
        .raw(b"PS")
        .n(&[255, 255, 255, 255])
        .raw(b"B\x03")
        .n(&[1, 100, 300, 400, 90, 1])
        .raw(b"B\x04")
        .n(&[1, 0, 0, 1, 0, 0])
        .raw(&[0x82, 0xa0, 0x82, 0xa2])
        .raw(b"A")
        .dump();
    let mut r = Setup::pages(vec![p]).start();
    r.steps(20);
    assert!(r.saves.0.borrow().is_empty(), "the script did not wait");
    let lit = (0..90)
        .flat_map(|y| (0..60).map(move |x| (x, y)))
        .filter(|&(x, y)| r.pixel(100 + x, 300 + y) == [255; 3])
        .count();
    assert!(lit > 100, "no text on the window ({lit})");
    r.press(vk::RETURN);
    r.vars();
}

#[test]
fn choices_jump_to_their_label() {
    let (mut one, mut two) = (0, 0);
    let p = page()
        .raw(b"$")
        .hole(&mut one)
        .raw(&[0x82, 0xa0])
        .raw(b"$")
        .raw(b"$")
        .hole(&mut two)
        .raw(&[0x82, 0xa2])
        .raw(b"$")
        .raw(b"]")
        .fill(one)
        .set(1, 1)
        .dump()
        .fill(two)
        .set(1, 2)
        .dump();
    let mut r = Setup::pages(vec![p]).start();
    r.steps(30);
    r.press(vk::DOWN);
    r.press(vk::RETURN);
    r.steps(10);
    assert_eq!(r.vars()[1], 2);
}

#[test]
fn saves_restore_everything() {
    let p = page()
        .set(1, 5)
        .raw(b"MS")
        .n(&[7])
        .raw(b"kept:QD")
        .n(&[1])
        .raw(&[b'!', 0x82, 0x80, 0x7f])
        // After loading, the script goes on behind QD with a result of one.
        .raw(b"ML")
        .v(&[4])
        .n(&[7])
        .raw(&[b'{', 0x82, 0x41, 0x7b, 0x7f]);
    let mut over = 0;
    let p = p
        .hole(&mut over)
        .dump()
        .fill(over)
        .set(1, 6)
        .raw(b"MS")
        .n(&[7])
        .raw(b"x:LD")
        .n(&[1])
        .set(9, 9)
        .dump();
    use crysirror_system35::SaveFormat;
    for format in [
        SaveFormat::System36,
        SaveFormat::System38,
        SaveFormat::XSystem35,
    ] {
        let mut setup = Setup::pages(vec![p.clone()]);
        setup.options.save_format = format;
        let mut r = setup.start();
        r.steps(5);
        let v = r.vars();
        assert_eq!((v[1], v[4]), (5, 4));
    }
}

#[test]
fn polling_loops_give_up_the_step() {
    let mut p = page();
    let top = p.0.len() as u32;
    p = p.raw(b"IK\x06@").raw(&top.to_le_bytes());
    let mut r = Setup::pages(vec![p]).start();
    r.steps(50);
    let n = r.io.borrow().report.commands;
    assert!((100..5000).contains(&n), "{n} commands in 50 steps");
}

fn short_wave() -> Vec<u8> {
    let mut d = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    d.extend(1000u32.to_le_bytes());
    d.extend(1000u32.to_le_bytes());
    d.extend([1, 0, 8, 0]);
    d.extend(b"data");
    d.extend(500u32.to_le_bytes());
    d.extend([128; 500]);
    d
}

#[test]
fn sound_commands() {
    let wave = short_wave();
    let p = page()
        .raw(b"SP")
        .n(&[1, 1])
        .raw(b"/\x30")
        .n(&[0])
        .v(&[2])
        .raw(b"/\x0a")
        .n(&[0, 1])
        .raw(b"/\x30")
        .n(&[0])
        .v(&[3])
        .dump();
    let mut r = Setup::pages(vec![p]).with(Kind::Wave, 0, wave).start();
    r.steps(3);
    assert!(
        matches!(&r.sounds[0], SoundCommand::Play(p) if p.voice == Voice::Wave(0) && p.passes == Some(1))
    );
    assert_eq!(r.vars()[2..4], [0, 500]);
}

#[test]
fn wave_wait_observes_rendered_passes_even_with_late_or_unknown_duration() {
    for repeat in [0, 1, 3] {
        for data in [short_wave(), b"unknown".to_vec()] {
            let p = page()
                .raw(b"/\x0a")
                .n(&[0, 1])
                .raw(b"/\x0b")
                .n(&[0, repeat])
                .raw(b"/\x2f")
                .n(&[0])
                // An already completed first pass must not wait for another loop.
                .raw(b"/\x2f")
                .n(&[0])
                .raw(b"/\x2e")
                .n(&[0])
                .v(&[1])
                .dump();
            let mut r = Setup::pages(vec![p]).with(Kind::Wave, 0, data).start();
            r.steps(100);
            assert!(!r.saves.0.borrow().contains_key("vars"));
            {
                let mut io = r.io.borrow_mut();
                let v = io.voices.get_mut(&Voice::Wave(1)).unwrap();
                v.first_pass_complete = true;
                v.elapsed_ms = 743;
                v.position_ms = 243;
            }
            r.steps(3);
            if repeat != 0 {
                assert!(!r.saves.0.borrow().contains_key("vars"));
                r.io.borrow_mut().voices.remove(&Voice::Wave(1));
                r.steps(3);
            }
            assert_eq!(r.vars()[1], if repeat == 0 { 743 } else { 0 });
        }
    }
}

#[test]
fn wave_status_uses_the_mixer_clock_and_the_native_sentinel() {
    for (elapsed, position, playing) in [(0, 1, 1), (29, 29, 1), (80000, 65535, 0)] {
        let p = page()
            .raw(b"/\x0a")
            .n(&[0, 1])
            .raw(b"/\x0b")
            .n(&[0, 0])
            .raw(b"/\x2d")
            .n(&[0, 32])
            .raw(b"/\x2e")
            .n(&[0])
            .v(&[1])
            .raw(b"/\x0e")
            .n(&[0])
            .v(&[2])
            .dump();
        let mut r = Setup::pages(vec![p])
            .with(Kind::Wave, 0, short_wave())
            .start();
        r.steps(1);
        r.io.borrow_mut()
            .voices
            .get_mut(&Voice::Wave(1))
            .unwrap()
            .elapsed_ms = elapsed;
        r.steps(4);
        assert_eq!(r.vars()[1..3], [position, playing]);
    }
}

#[test]
fn paired_effect_keeps_the_position_of_the_surviving_half() {
    let p = page()
        .raw(b"SQ")
        .n(&[1, 2, 1])
        .raw(b"/\x0a")
        .n(&[0, 1])
        .raw(b"/\x0b")
        .n(&[0, 1])
        .raw(b"/\x2d")
        .n(&[0, 32])
        .raw(b"/\x20")
        .v(&[1])
        .dump();
    let mut r = Setup::pages(vec![p])
        .with(Kind::Wave, 0, short_wave())
        .with(Kind::Wave, 1, short_wave())
        .start();
    r.steps(1);
    r.io.borrow_mut().voices.remove(&Voice::Wave(0));
    r.io.borrow_mut()
        .voices
        .get_mut(&Voice::WaveRight(0))
        .unwrap()
        .elapsed_ms = 123;
    r.steps(4);
    assert_eq!(r.vars()[1], 123);
}

#[test]
fn midi_flags_steer_the_tune() {
    let var = |n: u32| {
        let mut b = vec![(n & 0x7f) as u8];
        if n > 0x7f {
            b.insert(0, 0x80 | (n >> 7) as u8);
        }
        b
    };
    let command = |what: u8, a: u8, b: u8| {
        let mut out = Vec::new();
        for (c, v) in [
            (0x65, 0x64),
            (0x64, what),
            (6, a),
            (0x26, b),
            (0x65, 0x7f),
            (0x64, 0x7f),
        ] {
            out.extend([0, 0xb0, c, v]);
        }
        out
    };
    let mut t = command(0, 1, 0);
    t.extend([0, 0x90, 60, 100]);
    t.extend(var(480));
    t.extend([0x80, 60, 0]);
    t.extend(command(3, 5, 2));
    t.extend(command(1, 1, 0));
    t.extend(command(0, 2, 0));
    t.extend([0, 0x90, 72, 100, 0, 0xff, 0x2f, 0]);
    let mut d = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
    d.extend((t.len() as u32).to_be_bytes());
    d.extend(t);
    let mut p = page()
        .raw(b"SG\x01")
        .n(&[1])
        .raw(b"ZT\x14")
        .n(&[1100])
        .raw(b"SG\x05")
        .n(&[5, 1]);
    p = p.raw(b"ZT\x14").n(&[600]).raw(b"SR\0").v(&[1]).dump();
    let mut r = Setup::pages(vec![p]).with(Kind::Midi, 0, d).start();
    r.steps(140);
    let notes: Vec<u8> = r
        .sounds
        .iter()
        .filter_map(|s| match s {
            SoundCommand::MidiSend(m) => Some(m),
            _ => None,
        })
        .flatten()
        .filter(|m| m[0] == 0x90)
        .map(|m| m[1])
        .collect();
    // Two passes, then the flag leads to the other note. The tune repeats.
    assert_eq!(notes[..4], [60, 60, 60, 72]);
}

#[test]
fn unknown_commands_stop_the_game() {
    let mut r = Setup::pages(vec![page().raw(b"C?")]).start();
    r.steps(2);
    assert!(
        matches!(&r.ended, Some(Stop::Fault(e)) if e.contains("C3f")),
        "{:?}",
        r.ended
    );
}

#[test]
fn damaged_slots_resume_after_load_without_replacing_the_live_state() {
    use crysirror_system35::SaveFormat;
    let script = page().set(1, 11).raw(b"QD").n(&[1]).dump();
    for format in [
        SaveFormat::System36,
        SaveFormat::System38,
        SaveFormat::XSystem35,
    ] {
        let mut setup = Setup::pages(vec![script.clone()]);
        setup.options.save_format = format;
        let mut writer = setup.start();
        writer.steps(3);
        let slot = writer.saves.0.borrow()["asleep.asd"].clone();
        let word = |at: usize| u32::from_le_bytes(slot[at..at + 4].try_into().unwrap()) as usize;
        let stack = word(2144);
        let strings = word(2148);
        let vars = word(2160);
        for (at, value) in [
            (84, u32::MAX),
            (80, 999),
            (2144, u32::MAX),
            (stack, 1),
            (strings, 1),
            (strings + 4, u32::MAX),
            (vars, 3),
            (vars + 4, 1),
        ] {
            let mut bad = slot.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            let load = page().set(1, 42).raw(b"LD").n(&[1]).dump();
            let setup = Setup::pages(vec![load]);
            setup.saves.0.borrow_mut().insert("asleep.asd".into(), bad);
            let mut rig = setup.start();
            rig.steps(3);
            assert_eq!(&rig.vars()[..2], &[255, 42], "{format:?} damaged at {at}");
        }
    }
}

#[test]
fn system39_numeric_qe_updates_only_the_prefix_and_le_reads_the_preserved_words() {
    for command in [&b"QE\0data:"[..], &b"/\x2a\0data\0"[..]] {
        for installed in [false, true] {
            let p = Page::new(b"S380")
                .set(1, 0x1234)
                .raw(command)
                .v(&[1])
                .n(&[1])
                .raw(b"LE\0data:")
                .v(&[4])
                .n(&[3])
                .dump();
            let mut setup = Setup::pages(vec![p]).symbols(&[]);
            let old = vec![1, 2, 3, 4, 5, 6, 7];
            if installed {
                setup.files.loose.insert("data".into(), old.into());
            } else {
                setup.saves.0.borrow_mut().insert("data".into(), old);
            }
            let mut rig = setup.start();
            rig.steps(14);
            assert_eq!(rig.saves.0.borrow()["data"], [0x34, 0x12, 3, 4, 5, 6, 7]);
            assert_eq!(&rig.vars()[4..7], &[0x1234, 0x0403, 0x0605]);
        }
    }
}

#[test]
fn qe_preserves_legacy_replacement_and_extends_a_short_39_file() {
    for s39 in [false, true] {
        let p = Page::new(b"S380")
            .set(1, 21)
            .set(2, 22)
            .raw(b"QE\0long:")
            .v(&[1])
            .n(&[1])
            .raw(b"QE\0short:")
            .v(&[1])
            .n(&[2])
            .raw(b"QE\0new:")
            .v(&[1])
            .n(&[1])
            .dump();
        let mut setup = Setup::pages(vec![p]);
        if s39 {
            setup = setup.symbols(&[]);
        }
        setup
            .saves
            .0
            .borrow_mut()
            .insert("long".into(), vec![1, 2, 3, 4]);
        setup.saves.0.borrow_mut().insert("short".into(), vec![1]);
        let mut rig = setup.start();
        rig.steps(16);
        assert_eq!(rig.vars()[0], 0);
        let files = rig.saves.0.borrow();
        assert_eq!(
            files["long"],
            if s39 { vec![21, 0, 3, 4] } else { vec![21, 0] }
        );
        assert_eq!(files["short"], [21, 0, 22, 0]);
        assert_eq!(files["new"], [21, 0]);
    }
}
