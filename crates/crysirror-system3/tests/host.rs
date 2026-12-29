//! The adapter on a host of plain memory, with volumes as they are on disk.
#![cfg(feature = "runtime")]

mod common;
#[path = "../../crysirror-system35/tests/common/host.rs"]
mod host;

use std::rc::Rc;
use std::sync::Arc;

use common::{Page, dat, volume, vsp};
use crysirror_core::service::{AudioRequest, InputFrame};
use crysirror_core::vm::VmAdapter;
use crysirror_system3::services::{Assets, Volumes};
use crysirror_system3::{Config, System3Vm, survey};
use host::{Host, Run, client};

fn run(files: Vec<(&str, Vec<u8>)>) -> Run<System3Vm> {
    let config = Config {
        root: "game".into(),
        ..Config::default()
    };
    Run::new(System3Vm::new(client(), config).unwrap(), files)
}
fn red() -> [[u8; 3]; 16] {
    let mut p = [[0; 3]; 16];
    p[1] = [15, 0, 0];
    p
}

#[test]
fn volumes_link_their_pages() {
    let first = volume(&[(1, 1), (0, 0), (2, 2), (3, 1), (26, 0)], &[b"one"]);
    let second = volume(&[], &[b"two", b"three"]);
    let game = run(vec![("ADISK.DAT", first), ("bdisk.dat", second)]);
    let assets = Assets::open(game.host.disk, "game").unwrap();
    let v: Arc<Volumes> = assets.volumes("adisk.dat").unwrap();
    let read = |p| v.read(p).map(|d| d[..3].to_vec());
    assert_eq!(read(1), Some(b"one".to_vec()));
    assert_eq!(read(3), Some(b"thr".to_vec()));
    assert_eq!(
        (read(0), read(2), read(4), read(5), read(900)),
        (None, None, None, None, None)
    );
    assert_eq!(v.pages().collect::<Vec<_>>(), [1, 3, 4]);
    assert_eq!(v.letters(), ["AB", "C"]);
}

#[test]
fn a_game_runs_on_the_shared_services() {
    let first = Page::new()
        .op(b'G', &[1])
        .raw(b"\x82\xa0\x82\xa2")
        .set(1, 5)
        .op(b'Z', &[103, 2])
        .raw(b"S\x03")
        .op(b'%', &[1]);
    let second = Page::new().set(2, 6).op(b'Q', &[1]).stop();
    let track = b"RIFF\0\0\0\0WAVE".to_vec();
    let mut r = run(vec![
        ("Adisk.dat", dat(&[&first.done(), &second.done()])),
        ("ACG.DAT", dat(&[&vsp(2, 10, 4, 20, 1, red())])),
        ("playlist.txt", b"data\n\nmusic\\two.wav\n".to_vec()),
        ("music/Two.wav", track.clone()),
    ]);
    r.steps(4, InputFrame::default()).unwrap();
    let d = String::from_utf8(r.vm.diagnostics()).unwrap();
    assert!(d.contains("\"error\":null"), "{d}");
    let save = r.saved("system3/ASLEEP_A.DAT");
    assert_eq!((save[130], save[132]), (5, 6), "{d}");
    assert_eq!((r.host.screen.0, r.host.screen.1), (640, 400));
    assert_eq!(r.pixel(20, 15), [255, 0, 0]);
    let heard = r.host.audio.iter().find_map(|a| match a {
        AudioRequest::Play { source, .. } => Some(source.bytes.to_vec()),
        _ => None,
    });
    assert_eq!(heard, Some(track), "{d}");
}

#[test]
fn a_folder_without_a_scenario_is_refused() {
    let mut r = run(vec![("ADISK.DAT", vec![7; 5000])]);
    let e = r.steps(2, InputFrame::default()).unwrap_err().to_string();
    assert!(e.contains("ADISK.DAT"), "{e}");
}

#[test]
fn the_survey_names_what_is_missing_and_no_text() {
    let page = Page::new()
        .raw(b"\x82\xd0\x82\xdd\x82\xc2")
        .op(b'O', &[0, 1])
        .op(b'Y', &[99, 1])
        .raw(b"A")
        .stop();
    let r = run(vec![
        ("ADISK.DAT", dat(&[&page.done()])),
        ("ACG.DAT", dat(&[&vsp(0, 0, 4, 8, 1, red()), b"no picture"])),
    ]);
    let assets = Rc::new(Assets::open(r.host.disk, "game").unwrap());
    let encoding = Config::default().text().unwrap();
    let mut out = String::new();
    let title = survey::files(&assets, None, encoding, &mut out).unwrap();
    survey::play(assets, title, encoding, 1, 2000, &mut out).unwrap();
    println!("{out}");
    for line in [
        "title: system3_generic, System 3",
        "(guessed); 0, 0 and 1 of 1 pages",
        "pictures: ACG.DAT, volumes A, 2 pages, 1 failed",
        "Vsp: 1",
        "page 2: ",
        "missing command: Y 99 (1 times)",
        "1 of 1 pages",
    ] {
        assert!(out.contains(line), "{line} in\n{out}");
    }
    assert!(!out.contains("ひ"));
    // A named title needs no scenario that fits.
    let empty = Assets::open(Host::default().disk, "game").unwrap();
    assert!(survey::files(&empty, None, encoding, &mut out).is_err());
}

fn bitmap(depth: u16, row: &[u8]) -> Vec<u8> {
    let mut data = vec![0; 54];
    data[..2].copy_from_slice(b"BM");
    data[14] = 40;
    data[18] = 2;
    data[22] = 1;
    data[26] = 1;
    data[28..30].copy_from_slice(&depth.to_le_bytes());
    if depth == 8 {
        data[46] = 2;
        data.extend([0, 0, 0, 0, 17, 80, 234, 0]);
    }
    data[10] = data.len() as u8;
    data.extend_from_slice(row);
    data.resize(data.len() + (4 - row.len() % 4) % 4, 0);
    data[2] = data.len() as u8;
    data
}

#[test]
fn numbered_bitmap_pages_mix_with_palette_changes_and_normal_volumes() {
    let page = Page::new()
        .op(b'Y', &[8, 32])
        .raw(b"MCGA000.BMP:")
        .op(b'J', &[1, 2])
        .op(b'G', &[7])
        .raw(b"MCGB000.BMP:")
        .op(b'J', &[1, 2])
        .op(b'U', &[12, 0])
        .op(b'G', &[12])
        .raw(b"MCGALT.DAT:")
        .op(b'G', &[1])
        .stop()
        .done();
    let mut r = run(vec![
        ("adisk.dat", dat(&[&page])),
        ("cga007.bmp", bitmap(24, &[3, 2, 1, 6, 5, 4])),
        ("Cgb012.BMP", bitmap(8, &[0, 1])),
        (
            "cgalt.dat",
            volume(&[(3, 1)], &[&vsp(2, 10, 4, 20, 1, red())]),
        ),
    ]);
    r.steps(4, InputFrame::default()).unwrap();
    let d = String::from_utf8(r.vm.diagnostics()).unwrap();
    assert!(
        d.contains("\"warnings\":{}") && d.contains("\"error\":null"),
        "{d}"
    );
    assert_eq!(r.pixel(8, 2), [1, 2, 3], "{d}");
    assert_eq!(r.pixel(9, 2), [255, 0, 0]);
    assert_eq!(r.pixel(1, 0), [255, 0, 0]);
    assert_eq!(r.pixel(20, 15), [255, 0, 0]);
}

#[test]
fn bad_bitmaps_do_not_load_stale_archive_pages_or_leak_placement() {
    let page = Page::new()
        .op(b'Y', &[8, 32])
        .raw(b"MCGB000.BMP:")
        .op(b'J', &[1, 2])
        .op(b'G', &[1])
        .op(b'G', &[3])
        .op(b'U', &[2, 1])
        .op(b'G', &[2])
        .stop()
        .done();
    let mut r = run(vec![
        ("ADISK.DAT", dat(&[&page])),
        ("ACG.DAT", dat(&[&vsp(2, 10, 4, 20, 1, red())])),
        ("CGB002.BMP", bitmap(24, &[3, 2, 1, 6, 5, 4])),
        ("CGB003.BMP", b"BM".to_vec()),
    ]);
    r.steps(4, InputFrame::default()).unwrap();
    let d = String::from_utf8(r.vm.diagnostics()).unwrap();
    for text in [
        "CGB001.BMP: file missing",
        "CGB003.BMP:",
        "CGB002.BMP: colour key",
    ] {
        assert!(d.contains(text), "{d}");
    }
    assert_eq!(r.pixel(0, 0), [1, 2, 3]);
    assert_eq!(r.pixel(8, 2), [0; 3]);
    assert_eq!(r.pixel(20, 15), [0; 3]);
}

#[test]
fn palette_bitmap_respects_drawing_flags_and_consumes_j_once() {
    let page = Page::new()
        .op(b'Y', &[8, 32])
        .raw(b"MCGA000.BMP:")
        .op(b'Y', &[46, 0])
        .op(b'J', &[3, 4])
        .op(b'G', &[9])
        .op(b'Y', &[46, 7])
        .op(b'G', &[2])
        .stop()
        .done();
    let mut r = run(vec![
        ("ADISK.DAT", dat(&[&page])),
        ("cga002.bmp", bitmap(8, &[1, 0])),
    ]);
    r.steps(4, InputFrame::default()).unwrap();
    let d = String::from_utf8(r.vm.diagnostics()).unwrap();
    assert!(d.contains("\"warnings\":{}"), "{d}");
    assert_eq!(r.pixel(0, 0), [234, 80, 17], "{d}");
    assert_eq!(r.pixel(24, 4), [0, 0, 0]);
}
