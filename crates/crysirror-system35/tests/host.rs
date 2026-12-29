//! The adapter on a host of plain memory.
#![cfg(feature = "runtime")]

mod common;
#[path = "common/host.rs"]
mod host;

use common::Page;
use crysirror_core::path::Mount;
use crysirror_core::service::{
    AudioBalanceInfo, AudioPlaybackInfo, AudioPreparePhase, AudioRequest, ClientStorage,
    InputFrame, buttons,
};
use crysirror_core::vm::VmAdapter;
use crysirror_system35::{Config, System35Vm};
use host::{Run, client};

/// An archive volume with entries linked in order. A hole links to nothing.
fn ald(entries: &[Option<&[u8]>]) -> Vec<u8> {
    let sector = |n: usize| [(n >> 8) as u8, (n >> 16) as u8, (n >> 24) as u8];
    let (mut pointers, mut links, mut body) = (Vec::new(), Vec::new(), Vec::new());
    let mut ordinal = 0u16;
    for e in entries {
        let Some(e) = e else {
            links.extend([0, 0, 0]);
            continue;
        };
        ordinal += 1;
        links.push(1);
        links.extend(ordinal.to_le_bytes());
        pointers.push(512 + body.len());
        body.extend(32u32.to_le_bytes());
        body.extend((e.len() as u32).to_le_bytes());
        body.extend([0; 8]);
        body.extend(b"entry.dat\0\0\0\0\0\0\0");
        body.extend_from_slice(e);
        body.resize(body.len().next_multiple_of(256), 0);
    }
    pointers.push(512 + body.len());
    let mut out = sector(256).to_vec();
    pointers.iter().for_each(|&p| out.extend(sector(p)));
    out.resize(256, 0);
    out.extend(links);
    out.resize(512, 0);
    out.extend(body);
    out
}

fn run(files: Vec<(&str, Vec<u8>)>) -> Run<System35Vm> {
    let config = Config {
        root: "game".into(),
        ..Config::default()
    };
    Run::new(System35Vm::new(client(), config).unwrap(), files)
}
fn vars(r: &Run<System35Vm>) -> Vec<u16> {
    r.saved("system35/vars")
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect()
}

/// A PMS picture of one colour at 40,30.
fn pms(w: u32, h: u32, color: [u8; 3]) -> Vec<u8> {
    let mut b = b"PM\x01\0\x40\0\x08\x08\0\0\xff\xff\0\0\0\0".to_vec();
    for v in [40, 30, w, h, 64 + 768, 64] {
        b.extend(v.to_le_bytes());
    }
    b.resize(64, 0);
    b.extend([0; 60]);
    b.extend(color);
    b.resize(64 + 768, 0);
    b.extend(vec![20; (w * h) as usize]);
    b
}

#[test]
fn a_game_runs_on_the_shared_services() {
    let first = Page::new(b"S360")
        .raw(b"MT\x8b\x53:")
        .raw(b"G\0")
        .n(&[2])
        // Track three: the list starts at track one.
        .raw(b"SS")
        .n(&[2])
        .raw(b"SM")
        .n(&[1])
        .set(1, 5)
        .raw(b"QD")
        .n(&[2])
        .raw(b"%")
        .n(&[1]);
    // A line of text in the message window.
    let second = Page::new(b"S360").raw(b"\x82\xa0\x82\xa2").set(2, 6).dump();
    let track: Vec<u8> = b"RIFF\0\0\0\0WAVE".to_vec();
    let mut r = run(vec![
        ("GameSA.ALD", ald(&[Some(&first.0), Some(&second.0)])),
        ("GameGA.ald", ald(&[None, Some(&pms(10, 10, [200, 40, 0]))])),
        ("GameWA.ald", ald(&[Some(&track)])),
        ("_inmm.ini", b"data\n\nmusic\\two.wav\n".to_vec()),
        ("music/Two.wav", track.clone()),
    ]);
    r.steps(4, InputFrame::default()).unwrap();
    let d = String::from_utf8(r.vm.diagnostics()).unwrap();
    assert!(d.contains("\"error\":null"), "{d}");
    assert_eq!(vars(&r)[1..3], [5, 6], "{d}");
    assert_eq!((r.host.screen.0, r.host.screen.1), (640, 480));
    let all = r.host.batches.concat();
    assert!(all.contains("set_title") && all.contains("鬼"), "{all}");
    assert!(all.contains("\"asset\":\"surface-"), "{all}");
    let played: Vec<_> = r
        .host
        .audio
        .iter()
        .filter(|a| matches!(a, AudioRequest::Play { channel: 0, .. }))
        .collect();
    let AudioRequest::Play {
        source, parameters, ..
    } = played[0]
    else {
        panic!()
    };
    assert_eq!((&source.bytes[..], parameters.looping), (&track[..], true));
    assert!(
        !r.host.released.is_empty(),
        "a finished preparation is given back"
    );
    assert_eq!(r.pixel(45, 35), [200, 40, 0]);
    let saves = r.host.disk.list(Mount::Save, "system35").unwrap();
    assert!(saves.contains(&"GameSB.asd".to_owned()), "{saves:?}");
}

fn wave_game(page: Page) -> Run<System35Vm> {
    run(vec![
        ("GameSA.ALD", ald(&[Some(&page.0)])),
        ("GameWA.ALD", ald(&[Some(b"wave")])),
    ])
}

fn looping_effect() -> AudioPlaybackInfo {
    AudioPlaybackInfo {
        source_peak: 0.0,
        source_taps: [0.0; 4],
        balance: AudioBalanceInfo::default(),
        source_playing: true,
        first_pass_complete: true,
        paused: false,
        retain_on_finish: false,
        transport_active: true,
        looping: true,
        loop_passes: None,
        swap_channels: false,
        age_frames: 96_000,
        transport_frames: 72_000,
        stopping: false,
        pausing: false,
        position_frames: 11_025,
        source_rate: 22_050,
        source_frames: Some(22_050),
        output_rate: 48_000,
        fade_out_frames: 0,
        resume_delay_frames: 0,
        gain: 1.,
        gain_target: 1.,
        gain_fade_frames: 0,
        gain_stop_after_fade: false,
    }
}

#[test]
fn only_the_current_preparation_can_release_a_wave_wait() {
    for phase in [AudioPreparePhase::Ready, AudioPreparePhase::Failed] {
        let page = Page::new(b"S360")
            .raw(b"/\x0a")
            .n(&[0, 1])
            .raw(b"/\x0b")
            .n(&[0, 0])
            .raw(b"/\x2f")
            .n(&[0])
            .raw(b"/\x2e")
            .n(&[0])
            .v(&[1])
            .dump();
        let mut r = wave_game(page);
        r.host.audio_phase = Some(AudioPreparePhase::Pending);
        r.host.playback = Some((4, looping_effect()));
        r.steps(6, InputFrame::default()).unwrap();
        assert!(r.host.released.is_empty());
        assert!(
            r.host
                .disk
                .list(Mount::Save, "system35")
                .unwrap()
                .is_empty()
        );
        r.host.audio_phase = Some(phase);
        r.steps(1, InputFrame::default()).unwrap();
        assert_eq!(r.host.released, [1]);
        assert_eq!(
            vars(&r)[1],
            if phase == AudioPreparePhase::Ready {
                1500
            } else {
                0
            }
        );
    }
}

#[test]
fn missing_disc_file_does_not_keep_reporting_a_playing_track() {
    let page = Page::new(b"S360")
        .raw(b"SS")
        .n(&[1])
        .raw(b"/\x0a")
        .n(&[0, 1])
        .raw(b"/\x0b")
        .n(&[0, 1])
        .raw(b"/\x2d")
        .n(&[0, 16])
        .raw(b"SC")
        .v(&[1])
        .dump();
    let mut r = run(vec![
        ("GameSA.ALD", ald(&[Some(&page.0)])),
        ("GameWA.ALD", ald(&[Some(b"wave")])),
        ("playlist.txt", b"data\nmissing.wav\n".to_vec()),
    ]);
    r.steps(4, InputFrame::default()).unwrap();
    assert_eq!(vars(&r)[1..5], [999; 4]);
    assert!(
        String::from_utf8(r.vm.diagnostics())
            .unwrap()
            .contains("missing.wav")
    );
}

#[test]
fn fading_effect_remains_visible_until_the_mixer_retires_it() {
    let page = Page::new(b"S360")
        .raw(b"SP")
        .n(&[1, 0])
        .raw(b"ST")
        .n(&[60])
        .raw(b"/\x0a")
        .n(&[0, 1])
        .raw(b"/\x0b")
        .n(&[0, 1])
        .raw(b"/\x2d")
        .n(&[0, 16])
        .raw(b"/\x20")
        .v(&[1])
        .raw(b"IK\x01")
        .raw(b"/\x20")
        .v(&[2])
        .dump();
    let mut r = wave_game(page);
    r.host.playback = Some((2, looping_effect()));
    r.steps(5, InputFrame::default()).unwrap();
    r.host.playback = None;
    r.steps(
        3,
        InputFrame {
            buttons_down: buttons::ENTER,
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )
    .unwrap();
    r.steps(5, InputFrame::default()).unwrap();
    assert_eq!(vars(&r)[1..3], [1500, 0]);
    assert!(r.host.audio.iter().any(|a| matches!(
        a,
        AudioRequest::Stop {
            channel: 2,
            fade_ms: 60.
        }
    )));
}

#[test]
fn a_script_fault_releases_preparations_and_stops_each_channel_once() {
    let mut r = wave_game(Page::new(b"S360").raw(b"SQ").n(&[1, 1, 1]).raw(b"C?"));
    assert!(
        r.steps(3, InputFrame::default())
            .unwrap_err()
            .to_string()
            .contains("C3f")
    );
    r.steps(2, InputFrame::default()).unwrap();
    r.host.released.sort_unstable();
    assert_eq!(r.host.released, [1, 2]);
    let mut stops: Vec<_> = r
        .host
        .audio
        .iter()
        .filter_map(|a| match a {
            AudioRequest::Stop {
                channel,
                fade_ms: 0.,
            } => Some(*channel),
            _ => None,
        })
        .collect();
    stops.sort_unstable();
    assert_eq!(stops, [2, 3]);
}

#[test]
fn faults_reach_the_host_with_their_place() {
    let mut r = run(vec![(
        "aSA.ALD",
        ald(&[Some(&Page::new(b"S350").raw(&[0xff, 0xfe]).0)]),
    )]);
    let e = r.steps(2, InputFrame::default()).unwrap_err().to_string();
    assert!(e.contains("000:"), "{e}");
    let mut r = run(vec![("readme.txt", vec![])]);
    let e = r.steps(2, InputFrame::default()).unwrap_err().to_string();
    assert!(e.contains("SA.ALD"), "{e}");
}

#[test]
fn keys_and_the_wheel_arrive() {
    // IK 1 waits for a key and gives its bits.
    let p = Page::new(b"S350")
        .raw(b"IK\x01")
        .raw(&[b'!', 0x81, 0x80, 0x7f])
        .dump();
    let mut r = run(vec![("aSA.ALD", ald(&[Some(&p.0)]))]);
    r.steps(5, InputFrame::default()).unwrap();
    r.steps(
        3,
        InputFrame {
            buttons_down: buttons::MOUSE_RIGHT,
            pointer_x: 50,
            ..Default::default()
        },
    )
    .unwrap();
    r.steps(3, InputFrame::default()).unwrap();
    assert_eq!(vars(&r)[1], 32);
}

#[test]
fn the_survey_names_what_is_missing_and_no_text() {
    use crysirror_system35::{Quirk, services::Assets, survey};
    let page = Page::new(b"S360")
        .raw(b"SO")
        .v(&[1])
        .raw(
            &"これはひみつです"
                .encode_utf16()
                .flat_map(|c| {
                    // Hiragana of Shift-JIS.
                    [0x82, (c - 0x3041 + 0x9f) as u8]
                })
                .collect::<Vec<_>>(),
        )
        .raw(b"A")
        .dump();
    let r = run(vec![
        ("aSA.ALD", ald(&[Some(&page.0)])),
        (
            "aGA.ALD",
            ald(&[Some(&pms(4, 4, [1, 2, 3])), Some(b"not a picture")]),
        ),
    ]);
    let assets = std::rc::Rc::new(Assets::open(r.host.disk, "game", client()).unwrap());
    let mut out = String::new();
    survey::files(&assets, &mut out).unwrap();
    survey::play(assets, None, Quirk::None, 1, 2000, &mut out).unwrap();
    println!("{out}");
    for line in [
        "graphics: volumes A, 2 entries, 1 failed",
        "PMS 8: 1",
        "entry 2: ",
        "Sjis",
        "missing command: SO (1 times)",
        "1 of 1 pages",
    ] {
        assert!(out.contains(line), "{line} in\n{out}");
    }
    assert!(!out.contains("ひみつ"));
}

#[test]
fn overlapping_palette_copy_keeps_the_frame_on_every_page_layout() {
    let border = [10, 240, 48];
    let inside = [200, 100, 50];
    for tag in [b"S350", b"S351", b"153S", b"S360", b"S380"] {
        let p = Page::new(tag)
            .raw(b"PS")
            .n(&[20, 200, 100, 50])
            .raw(b"PS")
            .n(&[21, 10, 240, 48])
            .raw(b"CB")
            .n(&[10, 10, 20, 20, 21])
            .raw(b"CP")
            .n(&[12, 12, 20])
            .raw(b"CC")
            .n(&[10, 10, 20, 20, 14, 14])
            .raw(b"A")
            .dump();
        let mut r = run(vec![("gameSA.ALD", ald(&[Some(&p.0)]))]);
        r.steps(6, InputFrame::default()).unwrap();
        for (at, rgb) in [
            (10, border),
            (12, inside),
            (14, border),
            (15, inside),
            (28, inside),
            (33, border),
            (34, [0; 3]),
        ] {
            assert_eq!(r.pixel(at, at), rgb, "{tag:?} at {at}");
        }
    }
}

#[test]
fn demo_uses_the_clients_numeric_directory_and_rejects_overlaps() {
    use crysirror_system35::{io::GameFiles, services::Assets};
    let mut data = b"ALK0".to_vec();
    for value in [3u32, 32, 2, 0, 0, 34, 1] {
        data.extend(value.to_le_bytes());
    }
    data.extend(b"ABC");
    let mut bad = data.clone();
    bad[8..12].copy_from_slice(&16u32.to_le_bytes());
    let r = run(vec![
        ("aSA.ALD", ald(&[Some(b"S380")])),
        ("tDEMO.alk", data),
        ("bad.alk", bad),
    ]);
    let files = Assets::open(r.host.disk, "game", client()).unwrap();
    let film = files.demo_frames("tdemo.ALK").unwrap();
    assert_eq!(film.slot_count(), 3);
    assert_eq!(film.frame(2).unwrap(), b"C");
    assert_eq!(film.frame(0).unwrap(), b"AB");
    assert!(film.frame(1).is_none());
    assert!(files.demo_frames("bad.alk").is_err());
    assert!(files.demo_frames("missing.alk").is_err());
}

#[test]
fn night_demon_demo_keeps_alk_timing_through_the_host() {
    const SYMBOLS: common::Symbols = &[("NightDemonDemo", &[("Run", &[])])];
    let page = Page::new(b"S380")
        .raw(b"WW")
        .n(&[640, 480, 24])
        .call(SYMBOLS, "NightDemonDemo", "Run")
        .n(&[0, 0])
        .set(2, 17)
        .dump();
    let first = pms(16, 16, [255, 0, 0]);
    let last = pms(16, 16, [0, 255, 0]);
    let mut data = b"ALK0".to_vec();
    let n = first.len() as u32;
    for value in [4, 40, n, 0, 0, 40 + n, last.len() as u32, 0, 0] {
        data.extend(value.to_le_bytes());
    }
    data.extend(first);
    data.extend(last);
    let mut run = run(vec![
        ("gameSA.ALD", ald(&[Some(&page.0)])),
        ("System39.ain", common::symbol_file(SYMBOLS)),
        ("opening1.AlK", data),
    ]);
    run.steps(5, InputFrame::default()).unwrap();
    assert_eq!(run.pixel(4, 4), [255, 0, 0]);
    run.steps(3, InputFrame::default()).unwrap();
    assert_eq!(run.pixel(4, 4), [0, 255, 0]);
    assert!(
        !run.host
            .disk
            .0
            .lock()
            .unwrap()
            .keys()
            .any(|(mount, _)| *mount == Mount::Save)
    );
    run.steps(8, InputFrame::default()).unwrap();
    assert_eq!(vars(&run)[2], 17);
}

#[test]
fn system39_installed_data_is_copied_into_the_client_save_area_on_first_update() {
    let page = Page::new(b"S380")
        .set(1, 0x1234)
        .raw(b"/\x2a\0data\0")
        .v(&[1])
        .n(&[1])
        .raw(b"QE\0data:")
        .v(&[1])
        .n(&[0])
        .raw(b"LE\0data:")
        .v(&[4])
        .n(&[2])
        .dump();
    let installed = vec![1, 2, 3, 4, 5];
    let mut r = run(vec![
        ("GameSA.ALD", ald(&[Some(&page.0)])),
        ("System39.ain", common::symbol_file(&[])),
        ("DATA", installed.clone()),
    ]);
    r.steps(5, InputFrame::default()).unwrap();
    assert_eq!(r.saved("system35/data"), [0x34, 0x12, 3, 4, 5]);
    assert_eq!(&vars(&r)[4..6], &[0x1234, 0x0403]);
    assert_eq!(
        r.host.disk.0.lock().unwrap()[&(Mount::Asset, "game/DATA".into())],
        installed
    );
}

#[test]
fn system39_qe_refuses_to_replace_unreadable_data() {
    for mount in [Mount::Asset, Mount::Save] {
        let page = Page::new(b"S380")
            .set(1, 0x1234)
            .raw(b"QE\0data:")
            .v(&[1])
            .n(&[1])
            .dump();
        let mut r = run(vec![
            ("GameSA.ALD", ald(&[Some(&page.0)])),
            ("System39.ain", common::symbol_file(&[])),
            ("DATA", vec![99, 12, 13, 14]),
        ]);
        let save = (Mount::Save, "system35/data".to_owned());
        let previous = (mount == Mount::Save).then(|| vec![1, 2, 3, 4]);
        if let Some(data) = &previous {
            r.host
                .disk
                .0
                .lock()
                .unwrap()
                .insert(save.clone(), data.clone());
        }
        *r.host.disk.1.lock().unwrap() = Some(if mount == Mount::Save {
            save.clone()
        } else {
            (Mount::Asset, "game/DATA".into())
        });
        r.steps(5, InputFrame::default()).unwrap();
        assert_eq!(vars(&r)[0], 255);
        assert_eq!(r.host.disk.0.lock().unwrap().get(&save), previous.as_ref());
    }
}

#[test]
fn system39_nested_data_requires_a_successful_directory_lookup() {
    for denied in [false, true] {
        let page = Page::new(b"S380")
            .set(1, 0x1234)
            .raw(b"QE\0sub\\data:")
            .v(&[1])
            .n(&[1])
            .dump();
        let mut r = run(vec![
            ("GameSA.ALD", ald(&[Some(&page.0)])),
            ("System39.ain", common::symbol_file(&[])),
            ("SUB/DATA", vec![0, 0, 5]),
        ]);
        if denied {
            *r.host.disk.1.lock().unwrap() = Some((Mount::Asset, "game/SUB".into()));
        }
        r.steps(5, InputFrame::default()).unwrap();
        if denied {
            assert_eq!(vars(&r)[0], 255);
            assert!(
                !r.host
                    .disk
                    .0
                    .lock()
                    .unwrap()
                    .contains_key(&(Mount::Save, "system35/sub/data".into()))
            );
        } else {
            assert_eq!(vars(&r)[0], 0);
            assert_eq!(r.saved("system35/sub/data"), [0x34, 0x12, 5]);
        }
    }
}

#[test]
fn music_wait_keeps_the_fading_track_until_the_host_retires_it() {
    const SYMBOLS: common::Symbols = &[(
        "SACT",
        &[
            ("Init", &[]),
            ("MessageOutput", &[1; 9]),
            ("MusicPlay", &[]),
            ("MusicStop", &[]),
            ("MusicWait", &[]),
            ("MusicGetPos", &[]),
        ],
    )];
    let p = Page::new(b"S380")
        .call(SYMBOLS, "SACT", "Init")
        .n(&[0])
        .call(SYMBOLS, "SACT", "MusicPlay")
        .n(&[1, 2, 80])
        .raw(b"ZT\x14")
        .n(&[48])
        .call(SYMBOLS, "SACT", "MusicStop")
        .n(&[1, 50])
        .call(SYMBOLS, "SACT", "MusicGetPos")
        .n(&[1])
        .v(&[1])
        .call(SYMBOLS, "SACT", "MusicWait")
        .n(&[1, 100])
        .call(SYMBOLS, "SACT", "MusicGetPos")
        .n(&[1])
        .v(&[2])
        .dump();
    let mut r = run(vec![
        ("gameSA.ALD", ald(&[Some(&p.0)])),
        ("gameBA.ALD", ald(&[Some(b"music")])),
        ("System39.ain", common::symbol_file(SYMBOLS)),
    ]);
    r.host.playback = Some((0, looping_effect()));
    r.steps(10, InputFrame::default()).unwrap();
    assert!(
        r.host
            .audio
            .iter()
            .any(|req| matches!(req,AudioRequest::Stop{channel:0,fade_ms} if *fade_ms==500.))
    );
    assert!(
        r.host
            .disk
            .list(Mount::Save, "system35")
            .unwrap()
            .is_empty()
    );
    r.host.playback = None;
    r.steps(2, InputFrame::default()).unwrap();
    assert_eq!(vars(&r)[1..3], [150, 0]);
    assert_eq!(r.host.released, [1]);
}

#[test]
fn music_sampler_loop_uses_inclusive_wave_markers_and_the_script_pass_count() {
    use crysirror_resource::{WaveLoop, WaveSpec};
    const SYMBOLS: common::Symbols = &[("SACT", &[("MusicPlay", &[]), ("MusicGetLength", &[])])];
    for (passes, marked, expected) in [
        (0, true, (6, Some(22), None)),
        (3, true, (6, Some(22), Some(3))),
        (0, false, (8, Some(32), None)),
        (1, true, (0, None, None)),
    ] {
        let wave = WaveSpec {
            loops: if marked {
                vec![WaveLoop {
                    start: 6,
                    end: 21,
                    play_count: 0,
                }]
            } else {
                vec![]
            },
            ..Default::default()
        }
        .encode(&[0; 64])
        .unwrap();
        let table = format!("1,{passes},8,32,-1\r\n")
            .bytes()
            .map(|b| b.rotate_left(4))
            .collect();
        let p = Page::new(b"S380")
            .call(SYMBOLS, "SACT", "MusicPlay")
            .n(&[1, 0, 100])
            .dump();
        let mut r = run(vec![
            ("gameSA.ALD", ald(&[Some(&p.0)])),
            ("gameBA.ALD", ald(&[Some(&wave)])),
            ("System39.ain", common::symbol_file(SYMBOLS)),
            ("Music.BGI", table),
        ]);
        r.steps(4, InputFrame::default()).unwrap();
        let AudioRequest::Play {
            channel: 0,
            parameters: p,
            ..
        } = &r.host.audio[0]
        else {
            panic!("BGM not streamed")
        };
        assert_eq!(p.looping, passes != 1);
        assert_eq!((p.loop_start, p.loop_end, p.loop_passes), expected);
    }
}

fn music_runtime(disk: &std::sync::Arc<host::Disk>) -> anyhow::Result<crysirror_runtime::Runtime> {
    use crysirror_core::state::ClientId;
    use crysirror_runtime::{AdapterRegistry, Runtime};
    use std::sync::Arc;
    let mut registry = AdapterRegistry::default();
    crysirror_system35::adapter::register(&mut registry)?;
    let project = serde_json::from_value(serde_json::json!({
        "schema":2,"name":"Music","content_revision":"1","assets":"game","canvas":[640,480],
        "clients":[{"name":"game","game":"game","adapter":"system35","config":{}}]
    }))?;
    let id = ClientId(1);
    let storage: Arc<dyn ClientStorage> = disk.clone();
    Ok(Runtime::with_storage(
        project,
        storage.clone(),
        [(id, storage)].into(),
        registry,
    )?)
}

#[test]
fn music_loop_reaches_the_shared_mixer_and_reports_elapsed_script_time() -> anyhow::Result<()> {
    use crysirror_core::{service::HostServices, state::ClientId};
    use crysirror_resource::{WaveLoop, WaveSpec};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let wave = WaveSpec {
        sample_rate: 48000,
        loops: vec![WaveLoop {
            start: 480,
            end: 1439,
            play_count: 0,
        }],
        ..Default::default()
    }
    .encode(&[0; 9600])?;
    let p = Page::new(b"S380").raw(b"SS").n(&[1]);
    // Wait for the worker to publish a playing track before starting
    // the scenario timer. A pending preparation has no CD time.
    let poll = (p.0.len() as u32).to_le_bytes();
    let p = p
        .raw(b"SR\0")
        .v(&[5])
        .raw(b"{")
        .v(&[5])
        .raw(&poll)
        .raw(b"ZT\x14")
        .n(&[320])
        .raw(b"SC")
        .v(&[1])
        .dump();
    let disk = Arc::new(host::Disk::default());
    disk.0.lock().unwrap().extend([
        ((Mount::Asset, "gameSA.ALD".into()), ald(&[Some(&p.0)])),
        (
            (Mount::Asset, "gameBA.ALD".into()),
            ald(&[None, Some(&wave)]),
        ),
    ]);
    let id = ClientId(1);
    let mut rt = music_runtime(&disk)?;
    let until = Instant::now() + Duration::from_secs(10);
    let mut wrapped = false;
    loop {
        anyhow::ensure!(
            Instant::now() < until,
            "System35 music did not reach the script query"
        );
        rt.tick(8, InputFrame::default())?;
        if let Some(info) = rt.host.audio_info(id, 0)? {
            if info.transport_frames > info.output_rate as u64 / 10 {
                assert!(info.looping && info.first_pass_complete);
                assert!((480..=1440).contains(&info.position_frames), "{info:?}");
                wrapped = true;
            }
        }
        if let Some(bytes) = disk
            .0
            .lock()
            .unwrap()
            .get(&(Mount::Save, "system35/vars".into()))
        {
            let vars: Vec<_> = bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            assert!(wrapped);
            assert_eq!(&vars[1..4], &[1, 0, 0]);
            assert!(
                vars[4] > 10,
                "CD clock followed the loop cursor instead of elapsed playback"
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

#[test]
fn s3x_music_gain_follows_the_pending_track_only_when_published() {
    const SYMBOLS: common::Symbols = &[(
        "S3xMusic",
        &[
            ("Prepare", &[]),
            ("FadePlay", &[]),
            ("FadeVolume", &[]),
            ("GetPlayPos", &[]),
        ],
    )];
    for phase in [AudioPreparePhase::Ready, AudioPreparePhase::Failed] {
        let p = Page::new(b"S380")
            .call(SYMBOLS, "S3xMusic", "Prepare")
            .n(&[1, 1])
            .v(&[1])
            .call(SYMBOLS, "S3xMusic", "FadePlay")
            .n(&[1, 5, 70, 0])
            .call(SYMBOLS, "S3xMusic", "FadeVolume")
            .n(&[1, 120, 25, 0])
            .call(SYMBOLS, "S3xMusic", "FadeVolume")
            .n(&[1, 237, 60, 0])
            .raw(b"ZT\x14")
            .n(&[160])
            .call(SYMBOLS, "S3xMusic", "GetPlayPos")
            .n(&[1])
            .v(&[2, 3, 4, 5])
            .dump();
        let mut r = run(vec![
            ("gameSA.ALD", ald(&[Some(&p.0)])),
            ("gameBA.ALD", ald(&[Some(b"track")])),
            ("System39.ain", common::symbol_file(SYMBOLS)),
        ]);
        r.host.audio_phase = Some(AudioPreparePhase::Pending);
        r.host.playback = Some((260, looping_effect()));
        r.steps(4, InputFrame::default()).unwrap();
        assert_eq!(r.host.audio.len(), 1, "controls sent during preparation");
        let AudioRequest::Play {
            channel: 260,
            parameters,
            ..
        } = &r.host.audio[0]
        else {
            panic!("secondary BGM must stream")
        };
        assert!(matches!(
            parameters.bus,
            crysirror_core::service::PcmBus::Music
        ));
        assert_eq!((parameters.gain, parameters.fade_ms), (0.7, 50.));
        r.host.audio_phase = Some(phase);
        r.steps(12, InputFrame::default()).unwrap();
        assert_eq!(r.host.released, [1]);
        let controls: Vec<_> = r
            .host
            .audio
            .iter()
            .filter_map(|req| match req {
                AudioRequest::SetGain {
                    channel,
                    gain,
                    fade_ms,
                } => Some((*channel, *gain, *fade_ms)),
                _ => None,
            })
            .collect();
        if phase == AudioPreparePhase::Ready {
            assert_eq!(controls, [(260, 0.6, 237.)]);
            assert_eq!(&vars(&r)[2..6], &[0, 0, 1, 500]);
        } else {
            assert!(controls.is_empty());
            assert_eq!(&vars(&r)[2..6], &[0; 4]);
        }
    }
}

const MUSIC_WAIT: common::Symbols = &[(
    "S3xMusic",
    &[
        ("Prepare", &[1, 1, 0]),
        ("FadePlay", &[1, 1, 1, 1]),
        ("WaitEnd", &[1, 1]),
        ("IsPlay", &[1, 0]),
    ],
)];

fn start_music(p: Page, ch: u16, passes: u16) -> Page {
    p.call(MUSIC_WAIT, "S3xMusic", "Prepare")
        .n(&[ch, 1])
        .v(&[1])
        .call(MUSIC_WAIT, "S3xMusic", "FadePlay")
        .n(&[ch, 0, 100, passes])
}

#[test]
fn s3x_music_wait_end_observes_preparation_failure_and_the_first_endless_pass() {
    for (ch, channel) in [(0, 0), (1, 260)] {
        for phase in [AudioPreparePhase::Ready, AudioPreparePhase::Failed] {
            let p = start_music(Page::new(b"S380"), ch, 0)
                .call(MUSIC_WAIT, "S3xMusic", "WaitEnd")
                .n(&[ch, 1])
                .call(MUSIC_WAIT, "S3xMusic", "IsPlay")
                .n(&[ch])
                .v(&[2])
                .dump();
            let mut r = run(vec![
                ("gameSA.ALD", ald(&[Some(&p.0)])),
                ("gameBA.ALD", ald(&[Some(b"track")])),
                ("System39.ain", common::symbol_file(MUSIC_WAIT)),
            ]);
            r.host.audio_phase = Some(AudioPreparePhase::Pending);
            r.host.playback = Some((channel, looping_effect()));
            r.steps(8, InputFrame::default()).unwrap();
            assert!(r.host.released.is_empty());
            assert!(
                r.host
                    .disk
                    .list(Mount::Save, "system35")
                    .unwrap()
                    .is_empty()
            );
            r.host.audio_phase = Some(phase);
            if phase == AudioPreparePhase::Ready {
                r.host.playback.as_mut().unwrap().1.first_pass_complete = false;
                r.steps(4, InputFrame::default()).unwrap();
                assert!(
                    r.host
                        .disk
                        .list(Mount::Save, "system35")
                        .unwrap()
                        .is_empty()
                );
                r.host.playback = Some((channel, looping_effect()));
            }
            r.steps(1, InputFrame::default()).unwrap();
            assert_eq!(r.host.released, [1]);
            assert_eq!(vars(&r)[2], u16::from(phase == AudioPreparePhase::Ready));
        }
    }
}

#[test]
fn s3x_music_wait_end_waits_for_all_passes_of_just_one_stream() -> anyhow::Result<()> {
    use crysirror_core::service::HostServices;
    use crysirror_resource::WaveSpec;
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let wave = WaveSpec {
        sample_rate: 48000,
        ..Default::default()
    }
    .encode(&[0; 9600])?;
    for (ch, channel) in [(0, 0), (1, 260)] {
        let other = 1 - ch;
        let p = start_music(Page::new(b"S380"), other, 0);
        let p = start_music(p, ch, 3)
            .call(MUSIC_WAIT, "S3xMusic", "WaitEnd")
            .n(&[ch, 0])
            .call(MUSIC_WAIT, "S3xMusic", "IsPlay")
            .n(&[ch])
            .v(&[2])
            .call(MUSIC_WAIT, "S3xMusic", "IsPlay")
            .n(&[other])
            .v(&[3])
            .dump();
        let disk = Arc::new(host::Disk::default());
        disk.0.lock().unwrap().extend([
            ((Mount::Asset, "gameSA.ALD".into()), ald(&[Some(&p.0)])),
            ((Mount::Asset, "gameBA.ALD".into()), ald(&[Some(&wave)])),
            (
                (Mount::Asset, "System39.ain".into()),
                common::symbol_file(MUSIC_WAIT),
            ),
        ]);
        let mut rt = music_runtime(&disk)?;
        let until = Instant::now() + Duration::from_secs(10);
        let mut third_pass = false;
        loop {
            anyhow::ensure!(Instant::now() < until, "WaitEnd hung on channel {ch}");
            rt.tick(8, InputFrame::default())?;
            if let Some(info) = rt.host.audio_info(client(), channel)? {
                // 4800 mono frames per pass. Check the mixer crossed 200 ms.
                third_pass |= info.source_playing
                    && info.first_pass_complete
                    && info.transport_frames > u64::from(info.output_rate) / 5;
            }
            if let Some(data) = disk
                .0
                .lock()
                .unwrap()
                .get(&(Mount::Save, "system35/vars".into()))
            {
                assert!(third_pass);
                assert_eq!(&data[4..8], &[0, 0, 1, 0]);
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    Ok(())
}

#[test]
fn s3x_music_streams_two_independent_loops_on_the_shared_mixer() -> anyhow::Result<()> {
    use crysirror_core::{service::HostServices, state::ClientId};
    use crysirror_resource::{WaveLoop, WaveSpec};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    const S: common::Symbols = &[(
        "S3xMusic",
        &[
            ("Prepare", &[]),
            ("FadePlay", &[]),
            ("FadeVolume", &[]),
            ("GetPlayPos", &[]),
            ("Stop", &[]),
            ("IsFade", &[]),
        ],
    )];
    let mut p = Page::new(b"S380");
    for ch in 0..2 {
        p = p
            .call(S, "S3xMusic", "Prepare")
            .n(&[ch, ch + 1])
            .v(&[1])
            .call(S, "S3xMusic", "FadePlay")
            .n(&[ch, 2, 90, 0])
            .call(S, "S3xMusic", "FadeVolume")
            .n(&[ch, 60, 40 + ch * 30, 0]);
    }
    let mut p = p.call(S, "S3xMusic", "IsFade").n(&[1]).v(&[18]);
    // Wait for both decoder jobs, independent of their completion order.
    for ch in 0..2 {
        let poll = (p.0.len() as u32).to_le_bytes();
        p = p
            .call(S, "S3xMusic", "GetPlayPos")
            .n(&[ch])
            .v(&[2, 3, 4, 5])
            .raw(b"{")
            .v(&[5])
            .raw(&poll);
    }
    let p = p
        .call(S, "S3xMusic", "FadeVolume")
        .n(&[0, 150, 40, 0])
        .raw(b"ZT\x14")
        .n(&[40])
        .call(S, "S3xMusic", "IsFade")
        .n(&[0])
        .v(&[19])
        .raw(b"ZT\x14")
        .n(&[200])
        .call(S, "S3xMusic", "IsFade")
        .n(&[0])
        .v(&[20])
        .call(S, "S3xMusic", "GetPlayPos")
        .n(&[0])
        .v(&[2, 3, 4, 5])
        .call(S, "S3xMusic", "GetPlayPos")
        .n(&[1])
        .v(&[6, 7, 8, 9])
        .call(S, "S3xMusic", "Stop")
        .n(&[1])
        .raw(b"ZT\x14")
        .n(&[80])
        .call(S, "S3xMusic", "GetPlayPos")
        .n(&[0])
        .v(&[10, 11, 12, 13])
        .call(S, "S3xMusic", "GetPlayPos")
        .n(&[1])
        .v(&[14, 15, 16, 17])
        .dump();
    let wave = |start| {
        WaveSpec {
            sample_rate: 48000,
            loops: vec![WaveLoop {
                start,
                end: start + 959,
                play_count: 0,
            }],
            ..Default::default()
        }
        .encode(&[0; 9600])
    };
    let disk = Arc::new(host::Disk::default());
    disk.0.lock().unwrap().extend([
        ((Mount::Asset, "gameSA.ALD".into()), ald(&[Some(&p.0)])),
        (
            (Mount::Asset, "gameBA.ALD".into()),
            ald(&[Some(&wave(480)?), Some(&wave(1920)?)]),
        ),
        (
            (Mount::Asset, "System39.ain".into()),
            common::symbol_file(S),
        ),
    ]);
    let mut rt = music_runtime(&disk)?;
    let id = ClientId(1);
    let until = Instant::now() + Duration::from_secs(10);
    let mut together = false;
    loop {
        anyhow::ensure!(Instant::now() < until, "S3xMusic scripts did not finish");
        rt.tick(8, InputFrame::default())?;
        let a = rt.host.audio_info(id, 0)?;
        let b = rt.host.audio_info(id, 260)?;
        if let (Some(a), Some(b)) = (a, b)
            && [a, b].iter().all(|i| i.gain_fade_frames == 0)
            && [a, b]
                .iter()
                .all(|i| i.transport_frames > u64::from(i.output_rate) / 8)
        {
            for (i, start, gain) in [(a, 480, 0.4), (b, 1920, 0.7)] {
                assert!(i.looping && i.first_pass_complete);
                assert!((start..=start + 960).contains(&i.position_frames), "{i:?}");
                assert!((i.gain - gain).abs() < 0.001, "{i:?}");
            }
            together = true;
        }
        if let Some(data) = disk
            .0
            .lock()
            .unwrap()
            .get(&(Mount::Save, "system35/vars".into()))
        {
            let v: Vec<_> = data
                .chunks_exact(2)
                .map(|v| u16::from_le_bytes([v[0], v[1]]) as u64)
                .collect();
            let ms = |i: usize| ((v[i] * 60 + v[i + 1]) * 60 + v[i + 2]) * 1000 + v[i + 3];
            assert!(together);
            assert_eq!(&v[18..21], &[1, 1, 0]);
            assert!(ms(2) >= 220 && ms(6) >= 220);
            assert!(ms(10) > ms(2));
            assert_eq!(ms(14), 0);
            assert!(a.is_some_and(|i| i.source_playing) && !b.is_some_and(|i| i.source_playing));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn s3x_music_replacing_an_unpublished_stream_discards_its_gain() {
    const S: common::Symbols = &[(
        "S3xMusic",
        &[
            ("Prepare", &[]),
            ("FadePlay", &[]),
            ("FadeVolume", &[]),
            ("IsFade", &[]),
        ],
    )];
    let p = Page::new(b"S380")
        .call(S, "S3xMusic", "Prepare")
        .n(&[1, 1])
        .v(&[1])
        .call(S, "S3xMusic", "FadePlay")
        .n(&[1, 0, 100, 0])
        .call(S, "S3xMusic", "FadeVolume")
        .n(&[1, 200, 10, 0])
        .call(S, "S3xMusic", "IsFade")
        .n(&[1])
        .v(&[2])
        .call(S, "S3xMusic", "Prepare")
        .n(&[1, 2])
        .v(&[3])
        .call(S, "S3xMusic", "FadePlay")
        .n(&[1, 0, 60, 0])
        .call(S, "S3xMusic", "IsFade")
        .n(&[1])
        .v(&[4])
        .raw(b"ZT\x14")
        .n(&[128])
        .call(S, "S3xMusic", "IsFade")
        .n(&[1])
        .v(&[5])
        .dump();
    let mut r = run(vec![
        ("gameSA.ALD", ald(&[Some(&p.0)])),
        ("gameBA.ALD", ald(&[Some(b"one"), Some(b"two")])),
        ("System39.ain", common::symbol_file(S)),
    ]);
    r.host.audio_phase = Some(AudioPreparePhase::Pending);
    r.steps(4, InputFrame::default()).unwrap();
    assert_eq!(r.host.released, [1]);
    r.host.audio_phase = Some(AudioPreparePhase::Ready);
    r.host.playback = Some((260, looping_effect()));
    r.steps(10, InputFrame::default()).unwrap();
    assert_eq!(r.host.released, [1, 3]);
    assert_eq!(&vars(&r)[1..6], &[1, 1, 1, 0, 0]);
    assert!(
        matches!(&r.host.audio[..],[AudioRequest::Play{..},AudioRequest::Stop{channel:260,..},AudioRequest::Play{parameters,..}] if parameters.gain==0.6)
    );
}
