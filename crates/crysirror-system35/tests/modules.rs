//! Extension modules on constructed pages.

mod common;
use common::*;
use crysirror_system35::io::{Kind, SoundCommand, SoundSource, Voice, vk};

/// Two titles never carry all of these. The numbers are what matters.
const M: Symbols = &[
    (
        "SACT",
        &[
            ("Init", &[]),
            ("CG_Create", &[]),
            ("CG_CreateText", &[]),
            ("CreateSprite", &[]),
            ("CreateTextSprite", &[]),
            ("SetPos", &[]),
            ("SetBlendRate", &[]),
            ("SetShow", &[]),
            ("SetMove", &[]),
            ("SetMoveTime", &[]),
            ("Draw", &[]),
            ("DrawEffect", &[]),
            ("WaitKeySprite", &[]),
            ("WaitKeyMessage", &[]),
            ("MessageOutput", &[1; 10]),
            ("MessageIsEmpty", &[]),
            ("MenuAdd", &[]),
            ("MenuOpen", &[]),
            ("NumToStr", &[]),
            ("Encrypt", &[1, 0, 1]),
            ("QuerySpritePos", &[]),
            ("SoundPlay", &[]),
            ("MusicGetPos", &[]),
            ("MusicGetLength", &[]),
            ("MusicPlay", &[]),
            ("MusicWait", &[]),
            ("MusicStop", &[]),
        ],
    ),
    (
        "Gpx",
        &[
            ("Init", &[]),
            ("Create", &[]),
            ("CreateAMapOnly", &[]),
            ("IsAlpha", &[]),
            ("GetWidth", &[]),
            ("Free", &[]),
            ("Fill", &[]),
            ("FillAMap", &[]),
            ("Blend", &[]),
            ("BlendAMap", &[]),
            ("Copy", &[]),
            ("CopyAMap", &[]),
            ("CopyBright", &[]),
            ("CopyStretch", &[]),
            ("BlendScreenWDS", &[]),
            ("EffectCopy", &[]),
            ("LoadCG", &[]),
        ],
    ),
    (
        "ShArray",
        &[
            ("GetAtArray", &[]),
            ("AddAtArray", &[]),
            ("SetRangeArray", &[]),
            ("EnumEquArray", &[]),
            ("OrEquArray", &[]),
            ("GrepEquNotArray2", &[]),
            ("GrepLowOrderArray", &[]),
            ("ChangeSecretArray", &[]),
            ("CopyArrayToRect", &[]),
        ],
    ),
    (
        "ShCalc",
        &[
            ("SetIntNumBase", &[]),
            ("SetIntNum32", &[]),
            ("AddIntNum16", &[]),
            ("GetIntNum32", &[]),
            ("CmpIntNum32", &[]),
            ("NumToRate", &[]),
            ("BitToNum", &[]),
        ],
    ),
    (
        "ShString",
        &[
            ("SetStringNum16", &[]),
            ("ExchangeString", &[]),
            ("SetWindowTitle", &[]),
        ],
    ),
    (
        "ShSound",
        &[
            ("wavLoadMemory", &[]),
            ("wavFadeVolumeMemory", &[]),
            ("wavReversePanMemory", &[]),
            ("wavSendMemory", &[]),
            ("wavPlay", &[]),
        ],
    ),
    (
        "ShPort",
        &[
            ("InitKeyStatus", &[]),
            ("SetKeyStatus", &[]),
            ("GetKeyStatus", &[]),
        ],
    ),
    (
        "ShGraph",
        &[
            ("ResetAnimeData", &[]),
            ("SetAnimeRect", &[]),
            ("SetAnimeBack", &[]),
            ("SetAnimeSrc", &[]),
            ("SetAnimeDst", &[]),
            ("AddAnimeData", &[]),
            ("PlayAnimeData", &[]),
        ],
    ),
    ("tDemo", &[("Init", &[]), ("Run", &[])]),
    (
        "dDemo",
        &[("Init", &[]), ("SetKeyCancelFlag", &[]), ("Run", &[])],
    ),
    (
        "S3xMusic",
        &[
            ("Prepare", &[]),
            ("FadePlay", &[]),
            ("WaitEnd", &[1, 1]),
            ("IsPlay", &[]),
            ("GetPlayPos", &[]),
            ("FadeVolume", &[]),
            ("Stop", &[]),
            ("Unprepare", &[]),
        ],
    ),
    (
        "oujimisc",
        &[
            ("TempMapCreateShadow", &[]),
            ("TempMapFileSave", &[]),
            ("TempMapFileLoad", &[]),
            ("TempMapLoadToShadow", &[]),
            ("CalcMoveDiffer", &[]),
        ],
    ),
];

fn page() -> Page {
    Page::new(b"S380").raw(b"WW").n(&[640, 480, 24])
}
fn run(p: Page) -> Rig {
    Setup::pages(vec![p]).symbols(M).start()
}
fn no_gaps(r: &Rig) {
    let io = r.io.borrow();
    assert!(
        io.report.missing_functions.is_empty(),
        "{:?}",
        io.report.missing_functions
    );
    assert!(io.report.warnings.is_empty(), "{:?}", io.report.warnings);
}

fn sact(p: Page, name: &str) -> Page {
    p.call(M, "SACT", name)
}
/// A red square of 100 at 50,60 and a green one at 300,60.
fn squares(p: Page) -> Page {
    let p = sact(p, "Init").n(&[0]);
    let p = sact(p, "CG_Create").n(&[2000, 100, 100, 255, 0, 0, 255]);
    let p = sact(p, "CG_Create").n(&[2001, 100, 100, 0, 255, 0, 255]);
    let p = sact(p, "CreateSprite").n(&[10, 2000, 0, 0, 0]);
    let p = sact(p, "SetPos").n(&[10, 50, 60]);
    let p = sact(p, "CreateSprite").n(&[11, 2001, 2000, 0, 1]);
    sact(p, "SetPos").n(&[11, 300, 60])
}

#[test]
fn sprites_are_painted_in_order() {
    let p = squares(page());
    let p = sact(p, "CreateSprite").n(&[12, 2001, 0, 0, 0]);
    let p = sact(p, "SetPos").n(&[12, 100, 60]);
    let p = sact(p, "SetBlendRate").n(&[12, 1, 128]);
    let p = sact(p, "Draw");
    let mut r = run(p.dump());
    r.steps(4);
    r.vars();
    no_gaps(&r);
    assert_eq!(r.pixel(60, 70), [255, 0, 0]);
    let [red, green, _] = r.pixel(120, 70);
    assert!(
        (126..=128).contains(&red) && (127..=129).contains(&green),
        "{red} {green}"
    );
    assert_eq!(r.pixel(310, 70), [0, 255, 0]);
    assert_eq!(r.pixel(20, 20), [0, 0, 0]);
}

#[test]
fn sprites_move_with_time_and_change_with_an_effect() {
    let p = squares(page());
    let p = sact(p, "Draw");
    let p = sact(p, "SetMoveTime").n(&[10, 50]);
    let p = sact(p, "SetMove").n(&[10, 50, 260]);
    let p = sact(p, "Draw").set(20, 7);
    let p = sact(p, "SetShow").n(&[11, 1, 0]);
    let p = sact(p, "DrawEffect").n(&[1, 40, 0]);
    let mut r = run(p.dump());
    r.steps(18);
    assert_eq!(r.pixel(60, 70), [0, 0, 0], "on its way");
    assert_eq!(r.pixel(60, 200), [255, 0, 0], "on its way");
    r.steps(28);
    assert_eq!(r.pixel(60, 350), [255, 0, 0], "arrived");
    let green = r.pixel(310, 70)[1];
    assert!(green > 20 && green < 235, "half faded, {green}");
    r.steps(40);
    assert_eq!(r.pixel(310, 70), [0, 0, 0]);
    r.vars();
    no_gaps(&r);
}

#[test]
fn a_click_on_a_sprite_answers_with_its_number() {
    let p = squares(page());
    let p = sact(p, "WaitKeySprite").v(&[1, 2, 3, 4]);
    let mut r = run(p.dump());
    r.steps(10);
    r.io.borrow_mut().pointer = (320, 80);
    r.io.borrow_mut().input_changed = true;
    r.steps(3);
    assert_eq!(
        r.pixel(310, 70),
        [255, 0, 0],
        "the switch shows its second picture"
    );
    r.press(vk::MOUSE_LEFT);
    r.steps(5);
    assert_eq!(r.vars()[1..5], [1, 11, 0, 0]);
    no_gaps(&r);
}

#[test]
fn messages_go_to_a_text_sprite() {
    let p = sact(page(), "Init").n(&[0]);
    let p = sact(p, "CreateTextSprite").n(&[20, 100, 100, 300, 100]);
    let p = p.raw(b"/|").raw(&[]).0;
    // A message command stores its text for the module.
    let mut p = Page(p[..p.len() - 2].to_vec());
    p = p.raw(b"MS").n(&[1]).raw(b"AB:X").n(&[1]);
    let p = sact(p, "MessageIsEmpty").v(&[2]);
    let p = sact(p, "MessageOutput")
        .n(&[20, 32, 255, 255, 0, 0, 0, 0, 0])
        .v(&[3]);
    let p = sact(p, "MessageIsEmpty").v(&[4]);
    let p = sact(p, "Draw");
    let p = sact(p, "WaitKeyMessage").n(&[0, 0, 0]).set(5, 1);
    let mut r = run(p.dump());
    r.steps(20);
    let lit = (100..140).any(|x| (100..140).any(|y| r.pixel(x, y) == [255, 255, 0]));
    assert!(lit, "text is on the screen");
    r.press(vk::RETURN);
    r.steps(5);
    let v = r.vars();
    assert_eq!((v[2], v[4], v[5]), (0, 1, 1));
    no_gaps(&r);
}

#[test]
fn a_menu_gives_the_line_under_the_pointer() {
    let p = squares(page())
        .raw(b"MS")
        .n(&[1])
        .raw(b"One:MS")
        .n(&[2])
        .raw(b"Two:");
    let p = sact(p, "MenuAdd").n(&[1, 1]);
    let p = sact(p, "MenuAdd").n(&[2, 2]);
    let p = sact(p, "MenuOpen").v(&[6]).n(&[10, 20, 5, 4, 0, 0]);
    let mut r = run(p.dump());
    r.steps(12);
    r.io.borrow_mut().pointer = (80, 60 + 5 + 24 + 6);
    r.io.borrow_mut().input_changed = true;
    r.steps(3);
    r.press(vk::MOUSE_LEFT);
    r.steps(5);
    assert_eq!(r.vars()[6], 2);
    no_gaps(&r);
}

#[test]
fn unknown_functions_are_skipped_and_reported() {
    let p = sact(page().set(1, 5), "Encrypt")
        .n(&[3])
        .v(&[1])
        .n(&[4])
        .set(2, 9);
    let mut r = run(p.dump());
    r.steps(3);
    assert_eq!(r.vars()[1..3], [0, 9]);
    assert_eq!(
        r.io.borrow().report.missing_functions.get("sact.Encrypt"),
        Some(&1)
    );
}

#[test]
fn work_surfaces_blend_and_copy() {
    let g = |p: Page, name: &str| p.call(M, "Gpx", name);
    let p = g(page(), "Init").n(&[0]);
    let p = g(p, "Create").v(&[1]).n(&[20, 10, 24]);
    let p = g(p, "Create").v(&[2]).n(&[20, 10, 24]);
    let p = g(p, "CreateAMapOnly").v(&[3]).n(&[20, 10]);
    let p = g(p, "IsAlpha").n(&[3]).v(&[4]);
    let p = g(p, "GetWidth").n(&[2]).v(&[5]);
    let p = g(p, "Fill").n(&[1, 0, 0, 20, 10, 200, 100, 0]);
    let p = g(p, "Fill").n(&[2, 0, 0, 20, 10, 0, 100, 200]);
    let p = g(p, "FillAMap").n(&[3, 0, 0, 10, 10, 128]);
    let p = g(p, "CopyAMap").n(&[2, 0, 0, 3, 0, 0, 20, 10]);
    // Surface 1 gets half of surface 2 on its left side.
    let p = g(p, "BlendAMap").n(&[1, 0, 0, 2, 0, 0, 20, 10]);
    let p = g(p, "Copy").n(&[0, 100, 100, 1, 0, 0, 20, 10]);
    let p = g(p, "CopyBright").n(&[0, 200, 100, 1, 10, 0, 10, 10, 127]);
    let p = g(p, "CopyStretch").n(&[0, 300, 100, 40, 40, 1, 10, 0, 10, 10]);
    // The top one is added over the lower one, half covered.
    let p = g(p, "BlendScreenWDS").n(&[0, 400, 100, 2, 0, 0, 1, 10, 0, 10, 10]);
    let p = g(p, "Free").n(&[2]);
    let p = g(p, "Create").v(&[6]).n(&[8, 8, 24]);
    let p = p.raw(b"ZR").n(&[0]).v(&[20]);
    let mut p = Page(p.0);
    p.0.truncate(p.0.len() - 6);
    let mut r = run(p.raw(b"CC").n(&[0, 0, 640, 480, 0, 0]).dump());
    r.steps(4);
    assert_eq!(r.vars()[1..7], [1, 2, 3, 1, 20, 2]);
    no_gaps(&r);
    let near = |p: [u8; 3], q: [u8; 3]| p.iter().zip(q).all(|(a, b)| a.abs_diff(b) < 3);
    assert!(
        near(r.pixel(105, 105), [100, 100, 100]),
        "{:?}",
        r.pixel(105, 105)
    );
    assert!(near(r.pixel(115, 105), [200, 100, 0]));
    assert!(near(r.pixel(205, 105), [100, 50, 0]));
    assert!(near(r.pixel(335, 135), [200, 100, 0]));
    assert!(
        near(r.pixel(405, 105), [100, 200, 255]),
        "{:?}",
        r.pixel(405, 105)
    );
}

#[test]
fn a_surface_effect_ends_on_the_new_picture() {
    let g = |p: Page, name: &str| p.call(M, "Gpx", name);
    let p = g(page(), "Create").v(&[1]).n(&[100, 100, 24]);
    let p = g(p, "Create").v(&[2]).n(&[100, 100, 24]);
    let p = g(p, "Fill").n(&[2, 0, 0, 100, 100, 0, 0, 250]);
    let p = g(p, "EffectCopy")
        .n(&[1, 10, 10, 1, 0, 0, 2, 0, 0, 100, 100, 320])
        .v(&[9]);
    let mut r = run(p.dump());
    r.steps(11);
    let blue = r.pixel(50, 50)[2];
    assert!(blue > 60 && blue < 200, "{blue}");
    r.steps(15);
    assert_eq!(r.pixel(50, 50), [0, 0, 250]);
    assert_eq!(r.pixel(5, 5), [0, 0, 0]);
    r.vars();
}

#[test]
fn arrays_and_wide_numbers() {
    let a = |p: Page, name: &str| p.call(M, "ShArray", name);
    let c = |p: Page, name: &str| p.call(M, "ShCalc", name);
    let mut p = page();
    for (i, v) in [5, 9, 5, 2].into_iter().enumerate() {
        p = p.set(1 + i as u8, v);
    }
    let p = a(p, "GetAtArray").v(&[1]).n(&[4, 1]).v(&[5]);
    let p = a(p, "SetRangeArray").v(&[1]).n(&[4, 2, 9]).v(&[6]);
    let p = a(p, "EnumEquArray").v(&[1]).n(&[4, 5]).v(&[10]);
    let p = a(p, "OrEquArray").v(&[1]).n(&[4, 9]).v(&[6]);
    let p = a(p, "GrepEquNotArray2")
        .v(&[1, 6])
        .n(&[4, 5, 1])
        .v(&[11, 12]);
    let p = a(p, "GrepLowOrderArray")
        .v(&[1])
        .n(&[4, 0, 100])
        .v(&[21, 13, 14]);
    let p = a(p, "GrepLowOrderArray")
        .v(&[1])
        .n(&[4, 0, 100])
        .v(&[21, 15, 14]);
    // Coding twice in the two directions gives the array back.
    let p = a(p, "ChangeSecretArray").v(&[1]).n(&[4, 2]).v(&[16]);
    let p = a(p, "ChangeSecretArray").v(&[1]).n(&[4, 3]).v(&[17]);
    // 0x0002_0001 + 0xffff
    let p = p
        .set(30, 1)
        .set(31, 2)
        .set(32, 0x3fff)
        .raw(&[0x12, 0x80 | 32])
        .n(&[4])
        .raw(&[0x10, 0x80 | 32])
        .n(&[3]);
    let p = c(p, "SetIntNumBase").n(&[10]);
    let p = c(p, "SetIntNum32").v(&[30]);
    let p = c(p, "AddIntNum16").v(&[32]);
    let p = c(p, "GetIntNum32").v(&[18]);
    let p = c(p, "CmpIntNum32").v(&[18]).n(&[1]).v(&[20]);
    let mut r = run(p.dump());
    r.steps(4);
    let v = r.vars();
    assert_eq!(v[1..5], [5, 9, 5, 2]);
    assert_eq!(v[5], 21);
    assert_eq!(v[6..10], [1, 1, 1, 0]);
    assert_eq!(v[10], 2);
    assert_eq!(v[12], 0, "every five has its mark");
    assert_eq!((v[13], v[14], v[15]), (3, 1, 0));
    assert_eq!(v[16], v[17]);
    assert_eq!(v[18..21], [0, 3, 1]);
    no_gaps(&r);
}

#[test]
fn strings_keys_and_sound() {
    let s = |p: Page, name: &str| p.call(M, "ShString", name);
    let p = page()
        .raw(b"MS")
        .n(&[1])
        .raw(b"1\x82\x5123:MS")
        .n(&[2])
        .raw(b"2:MS")
        .n(&[3])
        .raw(b"9:");
    let p = s(p, "SetStringNum16").n(&[1]).v(&[1]);
    let p = s(p, "ExchangeString").n(&[1, 2, 3]);
    let p = s(p, "SetWindowTitle").n(&[1, 0]);
    let p = p.call(M, "ShPort", "InitKeyStatus").n(&[1]);
    let p = p.call(M, "ShPort", "SetKeyStatus").n(&[1, 65, 4]);
    let p = p.call(M, "ShPort", "SetKeyStatus").n(&[1, 66, 8]);
    let p = p.call(M, "ShPort", "GetKeyStatus").n(&[1]).v(&[2]);
    let h = |p: Page, name: &str| p.call(M, "ShSound", name);
    let p = h(p, "wavLoadMemory").n(&[1]);
    let p = h(p, "wavFadeVolumeMemory").n(&[1, 1]);
    let p = h(p, "wavReversePanMemory");
    let p = h(p, "wavSendMemory").n(&[4]);
    let p = h(p, "wavPlay").n(&[4, 1]);
    // Three hundredths of a second at 1 kHz, left 1000 and right 0.
    let mut wave = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\xe8\x03\0\0\xa0\x0f\0\0\x04\0\x10\0data\x78\0\0\0".to_vec();
    (0..30).for_each(|_| wave.extend([0xe8, 0x03, 0, 0]));
    let mut r = Setup::pages(vec![p.dump()])
        .symbols(M)
        .with(Kind::Wave, 0, wave)
        .start();
    r.key(66, true);
    r.steps(3);
    assert_eq!(r.vars()[1..3], [1223, 8]);
    assert_eq!(r.io.borrow().title.as_deref(), Some("1\u{ff12}93"));
    no_gaps(&r);
    let play = r
        .sounds
        .iter()
        .find_map(|s| {
            if let SoundCommand::Play(p) = s {
                Some(p)
            } else {
                None
            }
        })
        .expect("a sound");
    assert_eq!((play.voice, play.passes), (Voice::Wave(5), None));
    let SoundSource::Encoded(d) = &play.source else {
        panic!("not in memory")
    };
    let sample = |frame: usize, side: usize| {
        let at = 44 + frame * 4 + side * 2;
        i16::from_le_bytes([d[at], d[at + 1]])
    };
    assert_eq!(
        [sample(5, 0), sample(5, 1), sample(15, 1), sample(25, 1)],
        [0, 1000, 500, 0]
    );
}

#[test]
fn strip_animation_runs_through_its_pictures() {
    let g = |p: Page, name: &str| p.call(M, "ShGraph", name);
    let gpx = |p: Page, name: &str| p.call(M, "Gpx", name);
    // Two pictures of ten dots side by side at 0,400, black is clear.
    let p = gpx(page(), "Fill").n(&[0, 0, 400, 10, 10, 255, 0, 0]);
    let p = gpx(p, "Fill").n(&[0, 10, 400, 10, 10, 0, 255, 0]);
    let p = gpx(p, "Fill").n(&[0, 320, 400, 100, 50, 0, 0, 90]);
    let p = p.set(1, 5).set(2, 5).set(3, 0);
    let p = g(p, "ResetAnimeData").n(&[0]);
    let p = g(p, "SetAnimeRect").n(&[200, 200, 100, 50]);
    let p = g(p, "SetAnimeBack").n(&[320, 400, 100, 50, 200, 200]);
    let p = g(p, "SetAnimeSrc").n(&[1, 0, 400, 10, 10, 2, 1]).v(&[25]);
    let p = g(p, "SetAnimeDst")
        .n(&[1])
        .v(&[1, 2])
        .n(&[10000, 10000, 10020, 10000]);
    let p = g(p, "AddAnimeData").n(&[1, 1, 1, 3]).v(&[3]).n(&[0]);
    let p = g(p, "PlayAnimeData").n(&[0, 10, 0, 0, 0, 0]);
    let mut r = run(p.dump());
    r.steps(3);
    assert_eq!(r.pixel(207, 207), [255, 0, 0]);
    assert_eq!(r.pixel(250, 207), [0, 0, 90]);
    r.steps(7);
    assert_eq!(r.pixel(207, 207), [0, 0, 90]);
    assert_eq!(r.pixel(227, 207), [0, 255, 0]);
    r.steps(14);
    assert_eq!(r.pixel(247, 207), [255, 0, 0]);
    r.steps(8);
    assert_eq!(r.vars()[1..4], [65, 5, 1]);
    no_gaps(&r);
}

fn flat(w: u8, h: u8, c: [u8; 3]) -> Vec<u8> {
    picture(
        0,
        0,
        w,
        h,
        &[(40, c)],
        &vec![40; usize::from(w) * usize::from(h)],
        None,
    )
}

#[test]
fn a_film_shows_its_frames_in_time() {
    let p = page()
        .call(M, "tDemo", "Init")
        .n(&[0, 0, 0])
        .v(&[1])
        .call(M, "tDemo", "Run")
        .set(2, 3)
        .dump();
    let frames: Vec<_> = (0..30).map(|i| flat(200, 100, [i * 8, 0, 0])).collect();
    let mut s = Setup::pages(vec![p]).symbols(M);
    s.files
        .demos
        .insert("tDEMO.alk".into(), Demo(frames).into());
    let mut r = s.start();
    r.steps(32);
    // About half a second in, so near frame fifteen.
    let red = r.pixel(10, 10)[0];
    assert!((13 * 8..=16 * 8).contains(&red), "{red}");
    r.steps(40);
    assert_eq!(r.vars()[1..3], [1, 3]);
    no_gaps(&r);
}

#[test]
fn every_scene_of_the_staged_demo_draws() {
    let p = page()
        .call(M, "dDemo", "Init")
        .n(&[0, 0, 0])
        .v(&[1])
        .call(M, "dDemo", "Run")
        .set(2, 3)
        .dump();
    let pictures: Vec<_> = (0..86u8).map(|i| flat(64, 48, [i, 255 - i, 40])).collect();
    let mut s = Setup::pages(vec![p]).symbols(M);
    s.files
        .demos
        .insert("dDEMO.ALK".into(), Demo(pictures).into());
    let mut r = s.start();
    let mut seen = std::collections::HashSet::new();
    // Long host steps keep the two and a half minutes short.
    for _ in 0..400 {
        r.steps(1);
        r.io.borrow_mut().now_ms += 400;
        if !r.frame.rgba.is_empty() {
            seen.insert(r.pixel(320, 240));
        }
    }
    assert_eq!(r.vars()[1..3], [1, 3]);
    assert!(seen.len() > 50, "{}", seen.len());
    no_gaps(&r);
}

#[test]
fn music_channel_and_field_maps() {
    let p = page().call(M, "S3xMusic", "Prepare").n(&[0, 2]).v(&[1]);
    let p = p.call(M, "S3xMusic", "FadePlay").n(&[0, 100, 80, 0]);
    let p = p.call(M, "oujimisc", "TempMapCreateShadow");
    let p = p
        .raw(b"DC")
        .n(&[1, 7, 1])
        .raw(b"DS")
        .v(&[30, 40])
        .n(&[0, 1]);
    let p = p.call(M, "oujimisc", "TempMapFileSave").n(&[3]);
    let p = p.set(10, 0);
    let p = p
        .call(M, "oujimisc", "CalcMoveDiffer")
        .v(&[4, 5])
        .n(&[0, 0, 16, 0])
        .v(&[6])
        .n(&[4]);
    let map: Vec<u8> = (0..128 * 128 * 3u32)
        .flat_map(|i| (i as u16).to_le_bytes())
        .collect();
    let mut r = Setup::pages(vec![p.dump()])
        .symbols(M)
        .with(Kind::Music, 1, b"OggS".to_vec())
        .with(Kind::Data, 0, map.clone())
        .start();
    r.steps(3);
    let v = r.vars();
    assert_eq!((v[1], v[4], v[5], v[6]), (1, 0, 0, 0));
    let play = r
        .sounds
        .iter()
        .find_map(|s| {
            if let SoundCommand::Play(p) = s {
                Some(p)
            } else {
                None
            }
        })
        .expect("music");
    assert_eq!(
        (play.voice, play.passes, play.fade_in_ms),
        (Voice::Music, None, 1000)
    );
    let saves = r.saves.0.borrow();
    let kept = saves.get("王子_M3.asd").expect("the map file");
    assert_eq!(kept[4..8], [0; 4]);
    assert_eq!(kept[9..], map[..]);
}

#[test]
fn a_missing_frame_holds_the_picture_without_shortening_the_film() {
    let p = page().call(M, "tDemo", "Run").set(2, 3).dump();
    let mut setup = Setup::pages(vec![p]).symbols(M);
    let first = flat(16, 16, [255, 0, 0]);
    let last = flat(16, 16, [0, 255, 0]);
    setup.files.demos.insert(
        "tDemo.alk".into(),
        Demo(vec![first, vec![], last, vec![]]).into(),
    );
    let mut run = setup.start();
    run.steps(5);
    assert_eq!(run.pixel(4, 4), [255, 0, 0]);
    run.steps(3);
    assert_eq!(run.pixel(4, 4), [0, 255, 0]);
    assert!(run.saves.0.borrow().is_empty());
    run.steps(8);
    assert_eq!(run.vars()[2], 3);
    assert_eq!(run.io.borrow().report.warnings.len(), 1);
}

#[test]
fn a_held_key_delays_the_opening_until_release_then_a_new_press_cancels() {
    let p = page().call(M, "tDemo", "Run").set(2, 7).dump();
    let mut setup = Setup::pages(vec![p]).symbols(M);
    let frames = vec![flat(16, 16, [0, 255, 0]); 30];
    setup
        .files
        .demos
        .insert("tDemo.alk".into(), Demo(frames).into());
    let mut run = setup.start();
    run.key(vk::RETURN, true);
    run.steps(80);
    assert!(run.saves.0.borrow().is_empty());
    run.key(vk::RETURN, false);
    run.steps(1);
    assert_eq!(run.pixel(4, 4), [0, 255, 0]);
    run.key(vk::SPACE, true);
    run.steps(3);
    assert_eq!(run.vars()[2], 7);
    no_gaps(&run);
}

fn bgm(p: Page) -> Setup {
    Setup::pages(vec![p.dump()])
        .symbols(M)
        .with(Kind::Music, 0, vec![0])
        .with(Kind::Music, 1, vec![1])
}

#[test]
fn music_preparing_another_number_does_not_redirect_controls_to_the_live_track() {
    for action in ["Stop", "Unprepare"] {
        let p = page()
            .call(M, "S3xMusic", "Prepare")
            .n(&[0, 1])
            .v(&[1])
            .call(M, "S3xMusic", "FadePlay")
            .n(&[0, 0, 100, 0])
            .raw(b"ZT\x14")
            .n(&[32])
            .call(M, "S3xMusic", "GetPlayPos")
            .n(&[0])
            .v(&[2, 3, 4, 5])
            .call(M, "S3xMusic", "Prepare")
            .n(&[0, 2])
            .v(&[6])
            .call(M, "S3xMusic", "WaitEnd")
            .n(&[0, 0])
            .call(M, "S3xMusic", "IsPlay")
            .n(&[0])
            .v(&[7])
            .call(M, "S3xMusic", "GetPlayPos")
            .n(&[0])
            .v(&[8, 9, 10, 11])
            .call(M, "S3xMusic", "FadeVolume")
            .n(&[0, 100, 20, 0])
            .call(M, "S3xMusic", "FadeVolume")
            .n(&[0, 100, 0, 1])
            .call(M, "S3xMusic", action)
            .n(&[0]);
        let p = sact(p, "MusicGetPos").n(&[1]).v(&[12]);
        let mut r = bgm(p).start();
        r.steps(1);
        r.io.borrow_mut()
            .voices
            .get_mut(&Voice::Music)
            .unwrap()
            .elapsed_ms = 62_349;
        r.steps(5);
        let vars = r.vars();
        assert_eq!(&vars[1..7], &[1, 0, 1, 2, 340, 1]);
        assert_eq!(&vars[7..12], &[0; 5]);
        assert_eq!(vars[12], 6234);
        assert_eq!(r.sounds.len(), 1);
        no_gaps(&r);
    }
}

#[test]
fn music_length_is_the_requested_table_entry_even_when_other_music_plays() {
    let p = sact(page(), "MusicPlay")
        .n(&[1, 0, 100])
        .raw(b"ZT\x14")
        .n(&[32]);
    let p = sact(p, "MusicGetLength").n(&[1]).v(&[1]);
    let p = sact(p, "MusicGetLength").n(&[2]).v(&[2]);
    let p = sact(p, "MusicGetLength").n(&[3]).v(&[3]);
    let mut setup = bgm(p);
    setup.options.loop_table = Some("music.bgi".into());
    let table: Vec<u8> = b"2,1,120,44540,-1\r\n3,2,0,0,-1\n"
        .iter()
        .map(|n| n.rotate_left(4))
        .collect();
    setup.files.loose.insert("music.bgi".into(), table.into());
    let mut r = setup.start();
    r.steps(1);
    r.io.borrow_mut()
        .voices
        .get_mut(&Voice::Music)
        .unwrap()
        .length_ms = 2500;
    r.steps(5);
    assert_eq!(r.vars()[1..4], [0, 100, 0]);
    no_gaps(&r);
}

#[test]
fn music_archived_cd_uses_the_cd_selection_and_ten_ms_ticks() {
    for (elapsed, expected) in [(9, [999; 4]), (29, [1, 0, 0, 1]), (61_249, [1, 1, 1, 18])] {
        let p = page()
            .raw(b"SS")
            .n(&[1])
            .raw(b"ZT\x14")
            .n(&[32])
            .raw(b"SC")
            .v(&[1])
            .raw(b"SR\0")
            .v(&[5]);
        let p = sact(p, "MusicPlay")
            .n(&[1, 0, 100])
            .raw(b"ZT\x14")
            .n(&[32])
            .raw(b"SC")
            .v(&[6])
            .raw(b"SR\0")
            .v(&[10])
            .raw(b"SS")
            .n(&[0]);
        let p = sact(p, "MusicGetPos").n(&[1]).v(&[11]);
        let mut r = bgm(p).start();
        r.steps(1);
        r.io.borrow_mut()
            .voices
            .get_mut(&Voice::Music)
            .unwrap()
            .elapsed_ms = elapsed;
        r.steps(2);
        r.io.borrow_mut()
            .voices
            .get_mut(&Voice::Music)
            .unwrap()
            .elapsed_ms = 154;
        r.steps(5);
        let vars = r.vars();
        assert_eq!(vars[1..5], expected);
        assert_eq!(vars[5], if elapsed < 10 { 0 } else { 2 });
        assert_eq!(vars[6..10], [999; 4]);
        assert_eq!(&vars[10..12], &[0, 15]);
        no_gaps(&r);
    }
}

#[test]
fn music_wait_reads_a_timeout_only_from_sact_110_onwards() {
    for nargs in [8, 9, 10] {
        let signature = vec![1; nargs];
        let symbols: Symbols = &[(
            "SACT",
            &[
                ("Init", &[]),
                ("MessageOutput", &signature),
                ("MusicPlay", &[]),
                ("MusicWait", &[]),
            ],
        )];
        let mut p = page()
            .call(symbols, "SACT", "Init")
            .n(&[0])
            .call(symbols, "SACT", "MusicPlay")
            .n(&[1, 0, 100])
            .call(symbols, "SACT", "MusicWait")
            .n(&[1]);
        if nargs > 8 {
            p = p.n(&[5]);
        }
        let mut r = bgm(p.set(1, 73)).symbols(symbols).start();
        r.steps(1);
        if nargs > 8 {
            r.steps(3);
            assert!(!r.saves.0.borrow().contains_key("vars"));
            r.steps(1);
        }
        assert_eq!(r.vars()[1], 73);
        assert!(r.io.borrow().voices[&Voice::Music].playing);
        no_gaps(&r);
    }
}

#[test]
fn music_fade_times_are_quantized_only_for_the_bgm_channel() {
    let mut p = page();
    for ch in 0..2 {
        p = p
            .call(M, "S3xMusic", "Prepare")
            .n(&[ch, ch + 1])
            .v(&[1])
            .call(M, "S3xMusic", "FadePlay")
            .n(&[ch, 0, 100, 0])
            .call(M, "S3xMusic", "FadeVolume")
            .n(&[ch, 123, 40, 0])
            .call(M, "S3xMusic", "FadeVolume")
            .n(&[ch, 237, 0, 1]);
    }
    let mut r = bgm(p).start();
    r.steps(2);
    let mut times = vec![];
    for command in &r.sounds {
        match command {
            SoundCommand::Gain { voice, over_ms, .. } => times.push((*voice, *over_ms)),
            SoundCommand::Stop { voice, fade_ms } => times.push((*voice, *fade_ms)),
            _ => {}
        }
    }
    assert_eq!(
        times,
        [
            (Voice::Music, 120),
            (Voice::Music, 230),
            (Voice::Wave(129), 123),
            (Voice::Wave(129), 237)
        ]
    );
    no_gaps(&r);
}

#[test]
fn s3x_music_wait_end_can_quit_before_the_decoder_responds() {
    let p = page()
        .call(M, "S3xMusic", "Prepare")
        .n(&[0, 1])
        .v(&[1])
        .call(M, "S3xMusic", "FadePlay")
        .n(&[0, 0, 100, 1])
        .call(M, "S3xMusic", "WaitEnd")
        .n(&[0, 0]);
    let mut r = bgm(p).start();
    r.steps(2);
    r.io.borrow_mut().stop = true;
    r.steps(1);
    assert_eq!(r.ended, Some(crysirror_system35::Stop::Quit));
    assert!(r.saves.0.borrow().is_empty());
    no_gaps(&r);
}

#[test]
fn s3x_music_wait_end_keeps_a_looping_voice_until_its_stop_fade_finishes() {
    for (ch, voice) in [(0, Voice::Music), (1, Voice::Wave(129))] {
        let p = page()
            .call(M, "S3xMusic", "Prepare")
            .n(&[ch, 1])
            .v(&[1])
            .call(M, "S3xMusic", "FadePlay")
            .n(&[ch, 0, 100, 0])
            .raw(b"ZT\x14")
            .n(&[32])
            .call(M, "S3xMusic", "FadeVolume")
            .n(&[ch, 500, 0, 1])
            .call(M, "S3xMusic", "WaitEnd")
            .n(&[ch, 1])
            .call(M, "S3xMusic", "IsPlay")
            .n(&[ch])
            .v(&[2]);
        let mut r = bgm(p).start();
        r.steps(1);
        r.io.borrow_mut()
            .voices
            .get_mut(&voice)
            .unwrap()
            .first_pass_complete = true;
        r.steps(6);
        assert!(r.io.borrow().voices[&voice].fading);
        assert!(r.saves.0.borrow().is_empty());
        r.io.borrow_mut().voices.remove(&voice);
        r.steps(1);
        assert_eq!(&r.vars()[1..3], &[1, 0]);
        no_gaps(&r);
    }
}

#[test]
fn s3x_music_channels_keep_separate_clocks_across_loops_and_replacement() {
    let mut p = page();
    for ch in 0..2 {
        p = p
            .call(M, "S3xMusic", "Prepare")
            .n(&[ch, ch + 1])
            .v(&[1])
            .call(M, "S3xMusic", "FadePlay")
            .n(&[ch, 5, 70, 0]);
    }
    let p = p
        .call(M, "S3xMusic", "GetPlayPos")
        .n(&[1])
        .v(&[2, 3, 4, 5])
        .raw(b"ZT\x14")
        .n(&[32])
        .call(M, "S3xMusic", "GetPlayPos")
        .n(&[0])
        .v(&[6, 7, 8, 9])
        .call(M, "S3xMusic", "GetPlayPos")
        .n(&[1])
        .v(&[10, 11, 12, 13])
        .call(M, "S3xMusic", "Prepare")
        .n(&[1, 1])
        .v(&[14])
        .call(M, "S3xMusic", "GetPlayPos")
        .n(&[1])
        .v(&[15, 16, 17, 18])
        .call(M, "S3xMusic", "IsPlay")
        .n(&[0])
        .v(&[19]);
    let mut r = bgm(p).start();
    r.steps(1);
    {
        let mut io = r.io.borrow_mut();
        for (voice, ms) in [(Voice::Music, 62_349), (Voice::Wave(129), 3_723_459)] {
            let state = io.voices.get_mut(&voice).unwrap();
            state.first_pass_complete = true;
            state.position_ms = 12;
            state.elapsed_ms = ms;
        }
    }
    r.steps(5);
    let v = r.vars();
    assert_eq!(&v[2..6], &[0; 4]);
    assert_eq!(&v[6..10], &[0, 1, 2, 340]);
    assert_eq!(&v[10..14], &[1, 2, 3, 459]);
    assert_eq!(&v[14..20], &[1, 0, 0, 0, 0, 1]);
    no_gaps(&r);
}
