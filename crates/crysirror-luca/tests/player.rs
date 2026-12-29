// SPDX-License-Identifier: MPL-2.0
#![cfg(feature = "runtime")]
use anyhow::{Context, Result, ensure};
use crysirror_core::state::ClientId;
mod common;
#[path = "common/system.rs"]
mod system;
use crysirror_core::service::{HostServices, InputFrame, buttons};
use crysirror_luca::Language;
use crysirror_runtime::Runtime;
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn boot(root: &Path, state: &Path, language: Language) -> Result<Runtime> {
    boot_mode(root, state, language, false)
}

fn boot_mode(root: &Path, state: &Path, language: Language, title: bool) -> Result<Runtime> {
    boot_profile(root, state, language, title, false)
}

fn boot_profile(
    root: &Path,
    state: &Path,
    language: Language,
    title: bool,
    intro: bool,
) -> Result<Runtime> {
    boot_config(
        root,
        state,
        serde_json::json!({"language":language,"font":"default","title":title,"intro":intro}),
    )
}
fn boot_config(root: &Path, state: &Path, config: serde_json::Value) -> Result<Runtime> {
    let mut registry = crysirror_runtime::AdapterRegistry::default();
    crysirror_luca::adapter::register(&mut registry)?;
    let project = serde_json::from_value(serde_json::json!({
        "schema":2,"name":"Harmonia","content_revision":"1","assets":"game","canvas":[1920,1080],
        "clients":[{"name":"game","game":"game","adapter":"luca","config":config}]
    }))?;
    let mut rt = Runtime::with_asset_root(project, root, state, registry)?;
    let until = Instant::now() + Duration::from_secs(30);
    while rt.poll_vm_preparations()? {
        ensure!(Instant::now() < until, "LUCA startup timeout");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(rt.host.now_ms(), 0);
    Ok(rt)
}

fn message_game(temp: &tempfile::TempDir) -> Result<Runtime> {
    message_fixture(temp, false)
}

fn message_fixture(temp: &tempfile::TempDir, voiced: bool) -> Result<Runtime> {
    message_fixture_with_scene(temp, voiced, None, &[])
}
fn message_fixture_with_scene(
    temp: &tempfile::TempDir,
    voiced: bool,
    parts: Option<Vec<u8>>,
    setup: &[u8],
) -> Result<Runtime> {
    let root = temp.path().join("game");
    let files = root.join("files");
    std::fs::create_dir_all(&files)?;
    let mut code = vec![4, 0, 0x1a, 0, 4, 0, 0x1b, 0, 4, 0, 0x18, 0];
    code.extend_from_slice(setup);
    for (control, chinese) in [(3, "甲\n"), (11, "乙"), (11, "丙")] {
        let start = code.len();
        let voice = match (voiced, chinese) {
            (true, "甲\n") => 1,
            (true, "乙") => 2,
            _ => 0,
        };
        code.extend([0, 0, 0x24, 0, voice, 0]);
        for string in ["J", "E", chinese] {
            code.extend((string.encode_utf16().count() as i16).to_le_bytes());
            code.extend(string.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        }
        code.extend([control, 0, 0, 0, 0]);
        code[start] = (code.len() - start) as u8;
        code.push(0);
    }
    code.extend([4, 0, 0x6d, 0, 4, 0, 0x19, 0]);
    let (script, _) = system::script(code)?;
    std::fs::write(files.join("SCRIPT.PAK"), &script)?;
    banks(&files)?;
    if let Some(parts) = parts {
        std::fs::write(files.join("image/PARTS.PAK"), parts)?;
    }
    let param = if voiced {
        // PARAM 991 applies -6 and +6 dB to the two voice IDs.
        let mut params = vec![];
        for v in [27u32, 3] {
            params.extend(v.to_le_bytes());
        }
        for role in 0..27 {
            if role < 5 {
                params.extend(b"ja\0en\0zh\0");
            } else {
                params.extend(b"ja\\child\0en\0\0");
            }
        }
        for (base, adjustments, masks) in [
            (65000u32, vec![0u8; 6], vec![0u32; 6]),
            (1, vec![(-24i8) as u8, 24], vec![2, 8]),
        ] {
            let n = adjustments.len() as u32;
            params.extend(base.to_le_bytes());
            params.extend(n.to_le_bytes());
            params.extend(adjustments);
            params.extend((4 * n).to_le_bytes());
            params.extend(masks.into_iter().flat_map(u32::to_le_bytes));
            params.extend((2 * n).to_le_bytes());
            params.extend(vec![0; 2 * n as usize]);
        }
        // Two clips of 256 ms each, measured by the shared mixer.
        let mut wav=b"RIFF\x24\x10\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\0\x10\0\0".to_vec();
        wav.extend([0, 32].repeat(2048));
        let bank = common::pak(1, &["first".into(), "second".into()], &wav);
        std::fs::write(files.join("voice/VOICE.PAK"), with_levels(&bank.0))?;
        common::param_pak(Some(&params))
    } else {
        common::param_pak(None)
    };
    std::fs::write(files.join("PARAM.PAK"), &param.0)?;
    boot(
        &root,
        &temp.path().join("state"),
        Language::SimplifiedChinese,
    )
}

fn with_levels(bank: &[u8]) -> Vec<u8> {
    let mut data = bank.to_vec();
    // Reuse the synthetic two-entry tag table for the level words.
    let pos = u32::from_le_bytes(data[36..40].try_into().unwrap()) as usize;
    data[34..36].copy_from_slice(&[1, 2]);
    data[pos..pos + 2].copy_from_slice(&8192u16.to_le_bytes());
    data[pos + 2..pos + 4].copy_from_slice(&16384u16.to_le_bytes());
    data
}

fn sound_game(temp: &tempfile::TempDir, ops: &[(u8, &[u8])]) -> Result<(Runtime, usize)> {
    let root = temp.path().join("game");
    let files = root.join("files");
    banks(&files)?;
    let mut code = vec![4, 0, 0x1a, 0, 4, 0, 0x1b, 0, 4, 0, 0x18, 0];
    let mut last = 0;
    for &(opcode, body) in ops {
        last = code.len();
        code.extend([(body.len() + 4) as u8, 0, opcode, 0]);
        code.extend(body);
        code.resize(code.len().next_multiple_of(2), 0);
    }
    // One manual message after the audio instructions.
    code.extend([35, 0, 0x24, 0, 0, 0]);
    for _ in 0..3 {
        code.extend([2, 0, b'X', 0, 10, 0, 0, 0]);
    }
    code.extend([3, 0, 0, 0, 0, 0, 4, 0, 0x19, 0]);
    let (script, _) = system::script(code)?;
    std::fs::write(files.join("SCRIPT.PAK"), script)?;
    std::fs::write(files.join("PARAM.PAK"), &common::game_paks(b"x").1.0)?;
    let tone = include_bytes!("../../crysirror-audio/tests/fixtures/tone.ogg");
    for (bank, first) in [("se/SE.PAK", 1001), ("music/MUSIC.PAK", 100001)] {
        let audio = common::pak(first, &["a".into(), "b".into()], tone);
        let data = with_levels(&audio.0);
        std::fs::write(files.join(bank), data)?;
    }
    Ok((
        boot(&root, &temp.path().join("state"), Language::English)?,
        last,
    ))
}

fn sound_until(rt: &mut Runtime, until: impl Fn(&serde_json::Value) -> bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        rt.tick(1, InputFrame::default())?;
        let state = rt.inspect();
        let vm = &state["sessions"][0]["native"];
        if until(vm) {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "LUCA sound wait timeout {vm}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn wait_for_audio_command(rt: &mut Runtime, at: usize) -> Result<()> {
    // The previous event publishes its successor PC before the worker
    // returns the wait. A one-tick input must reach the active wait.
    sound_until(rt, |vm| vm["pc"] == at && vm["audio_wait"] == true)
}

#[test]
fn audio_bank_levels_shape_pcm_without_changing_script_gain() -> Result<()> {
    fn play(op: &[u8]) -> Result<f32> {
        let temp = tempfile::tempdir()?;
        let (mut rt, _) = sound_game(&temp, &[(0x71, op)])?;
        sound_until(&mut rt, |vm| vm["input"] == true)?;
        let info = rt
            .host
            .audio_info(ClientId(1), 2)?
            .context("missing effect")?;
        assert_eq!(info.gain_target, 1.);
        rt.host.take_pcm_output();
        rt.tick(100, InputFrame::default())?;
        let samples = rt.host.take_pcm_output();
        Ok(samples
            .into_iter()
            .flatten()
            .map(f32::abs)
            .fold(0., f32::max))
    }
    let quarter = play(&[0, 233, 3, 0, 0])?;
    let half = play(&[0, 234, 3, 0, 0, 0, 0, 0x3c, 0, 0, 0, 0, 0x3c])?;
    let full = play(&[0, 233, 3, 0, 0, 0, 0, 0x3c, 0, 0, 0, 0, 0xba])?;
    ensure!(
        full > 0. && (quarter / full - 0.25).abs() < 0.01 && (half / full - 0.5).abs() < 0.01,
        "LUCA peaks {quarter}, {half}, {full}"
    );
    Ok(())
}

#[test]
fn effect_wait_filters_all_channels_ignores_loops_and_stops_only_matches() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, at) = sound_game(
        &temp,
        &[
            (0x71, &[0, 233, 3, 0, 0, 2]), // 1001 loops
            (0x73, &[]),                   // default channel zero
            (0x71, &[1, 234, 3, 0, 0]),
            (0x73, &[1, 233, 3, 0, 0]), // unrelated source
            (0x71, &[2, 233, 3, 0, 0]),
            (0x71, &[23, 233, 3, 0, 0]),
            (0x73, &[255, 233, 3, 0, 0]),
        ],
    )?;
    wait_for_audio_command(&mut rt, at)?;
    rt.tick(50, InputFrame::default())?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], at);
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    sound_until(&mut rt, |vm| vm["input"] == true)?;
    for (channel, playing) in [(2, true), (3, true), (4, false), (25, false)] {
        assert_eq!(rt.host.audio_playing(ClientId(1), channel)?, playing);
    }
    Ok(())
}

#[test]
fn group_fade_wait_uses_the_incoming_envelope_and_ignores_temporary_tracks() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, at) = sound_game(
        &temp,
        &[
            (0x71, &[16, 234, 3, 0, 0, 2, 0, 60, 0, 90, 0]),
            (0x71, &[15, 233, 3, 0, 0, 2, 0, 60, 0, 30, 0]),
            (0x75, &[255]),
        ],
    )?;
    let client = ClientId(1);
    wait_for_audio_command(&mut rt, at)?;
    rt.tick(100, InputFrame::default())?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], at);
    assert!(rt.host.audio_fade_in_frames(client, 17)?.unwrap() > 0);
    for _ in 0..5 {
        rt.tick(100, InputFrame::default())?;
    }
    sound_until(&mut rt, |vm| vm["input"] == true)?;
    assert_eq!(rt.host.audio_fade_in_frames(client, 17)?, Some(0));
    assert!(rt.host.audio_fade_in_frames(client, 18)?.unwrap() > 0);
    Ok(())
}

#[test]
fn effect_wait_filters_a_fading_source_until_its_stop_finishes() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, at) = sound_game(
        &temp,
        &[
            (0x71, &[4, 233, 3, 0, 0]),
            (0x72, &[4, 0, 18, 0]), // 300 ms
            (0x73, &[4, 233, 3, 0, 0]),
        ],
    )?;
    wait_for_audio_command(&mut rt, at)?;
    rt.tick(100, InputFrame::default())?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], at);
    assert!(
        rt.host
            .audio_info(ClientId(1), 6)?
            .is_some_and(|v| v.stopping)
    );
    rt.tick(100, InputFrame::default())?;
    rt.tick(120, InputFrame::default())?;
    sound_until(&mut rt, |vm| vm["input"] == true)?;
    assert!(!rt.host.audio_playing(ClientId(1), 6)?);
    Ok(())
}

#[test]
fn group_fade_wait_fast_forward_only_stops_the_persistent_bank() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, at) = sound_game(
        &temp,
        &[
            (0x71, &[0, 233, 3, 0, 0, 2]),
            (0x71, &[15, 233, 3, 0, 0, 2, 0, 60, 0, 90, 0]),
            (0x71, &[16, 234, 3, 0, 0, 2]),
            (0x75, &[255]),
        ],
    )?;
    wait_for_audio_command(&mut rt, at)?;
    rt.tick(
        1,
        InputFrame {
            buttons_down: buttons::CTRL,
            ..Default::default()
        },
    )?;
    sound_until(&mut rt, |vm| vm["input"] == true)?;
    for (channel, live) in [(2, false), (17, false), (18, true)] {
        assert_eq!(rt.host.audio_playing(ClientId(1), channel)?, live);
    }
    Ok(())
}

#[test]
fn temporary_tracks_take_free_slots_without_stealing_and_stop_by_resource_or_group() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut ops: Vec<(u8, &[u8])> = vec![];
    for _ in 0..8 {
        ops.push((0x71, &[255, 233, 3, 0, 0]));
    }
    // All temporary slots are busy. The ninth request must not replace one.
    ops.push((0x71, &[255, 234, 3, 0, 0]));
    ops.push((0x72, &[234, 3]));
    let (mut rt, _) = sound_game(&temp, &ops)?;
    sound_until(&mut rt, |vm| vm["input"] == true)?;
    for channel in 2..26 {
        assert_eq!(
            rt.host.audio_playing(ClientId(1), channel)?,
            channel >= 18,
            "channel {channel}"
        );
    }
    drop(rt);
    let ops: Vec<(u8, &[u8])> = vec![
        (0x71, &[0, 233, 3, 0, 0, 2]),
        (0x71, &[1, 234, 3, 0, 0, 2]),
        (0x72, &[233, 3]),
        (0x71, &[255, 234, 3, 0, 0]),
        (0x72, &[]),
    ];
    let temp = tempfile::tempdir()?;
    let (mut rt, _) = sound_game(&temp, &ops)?;
    sound_until(&mut rt, |vm| vm["input"] == true)?;
    assert!(!rt.host.audio_playing(ClientId(1), 2)?);
    assert!(rt.host.audio_playing(ClientId(1), 3)?);
    assert!(!rt.host.audio_playing(ClientId(1), 18)?);
    Ok(())
}

#[test]
fn music_wait_tracks_the_incoming_fade_and_skip_stops_the_source() -> Result<()> {
    for skipping in [false, true] {
        let temp = tempfile::tempdir()?;
        let (mut rt, at) = sound_game(
            &temp,
            &[(0x6b, &[161, 134, 1, 0, 60, 0]), (0x6c, &[]), (0x6d, &[])],
        )?;
        let client = ClientId(1);
        wait_for_audio_command(&mut rt, at)?;
        rt.tick(50, InputFrame::default())?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], at);
        assert!(rt.host.audio_fade_in_frames(client, 1)?.unwrap() > 0);
        if skipping {
            rt.tick(
                1,
                InputFrame {
                    buttons_down: buttons::CTRL,
                    ..Default::default()
                },
            )?;
        } else {
            for _ in 0..10 {
                rt.tick(100, InputFrame::default())?;
            }
        }
        sound_until(&mut rt, |vm| vm["input"] == true)?;
        assert_eq!(rt.host.audio_playing(client, 1)?, !skipping);
    }
    Ok(())
}

fn confirm_blank_quick_save(rt: &mut Runtime) -> Result<()> {
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    rt.prepare_canvas_images(|_, _| {
        Ok(Some(std::sync::Arc::new(
            crysirror_core::service::MemoryAssetReader(vec![255; 1920 * 1080 * 4].into()),
        )))
    })?;
    let result = panel_action("slots", rt, 0, [0, 0])?;
    ensure!(result.is_null(), "save failed: {result}");
    Ok(())
}

#[test]
fn temporary_tracks_stay_live_during_save_but_are_absent_after_restore() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let (mut rt, _) = sound_game(
        &temp,
        &[
            (0x71, &[2, 234, 3, 0, 0, 2, 0, 0x3c, 0, 0, 0, 0, 0xba]),
            (0x71, &[15, 233, 3, 0, 0, 2]),
            (0x71, &[255, 234, 3, 0, 0, 2]),
        ],
    )?;
    restore_font(&mut rt)?;
    rt.set_canvas_image_presenter(true);
    let client = ClientId(1);
    wait_for_message(&mut rt)?;
    let action = |rt: &mut Runtime, key| panel_action("slots", rt, key, [0, 0]);
    assert_eq!(action(&mut rt, F1)?["state"], "empty");
    confirm_blank_quick_save(&mut rt)?;
    for channel in [4, 17, 18] {
        assert!(rt.host.audio_playing(client, channel)?);
    }
    let storage = rt.host.storage(client)?;
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?;
    let bytes = storage.read(&VfsPath::new(Mount::Save, "data121.dat")?)?;
    let story = crysirror_luca::save::StoryData::parse(&game, &cx, &bytes)?;
    let effects = &story.current().audio.effects;
    assert_eq!(effects.len(), 16);
    assert!(
        effects[..15]
            .iter()
            .enumerate()
            .all(|(i, e)| i == 2 || e.id == 0)
    );
    assert_eq!(
        (effects[2].id, effects[2].gain, effects[2].secondary_gain),
        (1002, 1., -0.75)
    );
    assert_eq!(effects[15].secondary_gain, 0.);
    assert_eq!((effects[15].id, effects[15].mode), (1001, 2));
    assert_eq!(action(&mut rt, F2)?["state"], "preview");
    assert!(action(&mut rt, ENTER)?.is_null());
    assert!(
        rt.host
            .audio_info(client, 17)?
            .is_some_and(|i| i.source_playing && i.looping)
    );
    assert!(!rt.host.audio_playing(client, 18)?);
    rt.tick(80, InputFrame::default())?;
    let peak = |channel| {
        rt.host
            .audio_info(client, channel)
            .unwrap()
            .unwrap()
            .source_peak
    };
    assert!((peak(17) / peak(4) - 0.25).abs() < 0.01);
    assert_eq!(action(&mut rt, F1)?["state"], "preview");
    confirm_blank_quick_save(&mut rt)?;
    let bytes = storage.read(&VfsPath::new(Mount::Save, "data121.dat")?)?;
    let again = crysirror_luca::save::StoryData::parse(&game, &cx, &bytes)?;
    assert_eq!(&again.current().audio.effects, effects);
    Ok(())
}

#[test]
fn partial_window_bank_is_not_a_script_only_project() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let parts = common::pak(64116, &["MWIN0".into()], &[0; 8]);
    let error = message_fixture_with_scene(&temp, false, Some(parts.0.to_vec()), &[])
        .err()
        .context("accepted missing NWIN")?;
    assert!(format!("{error:#}").contains("MWIN0/NWIN"), "{error:#}");
    Ok(())
}

#[test]
fn partial_installation_does_not_silently_substitute_a_host_face() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir_all(temp.path().join("game/files/font_win32_1920"))?;
    let error = message_game(&temp)
        .err()
        .context("accepted missing Chinese bank")?;
    assert!(
        format!("{error:#}").contains("fontzc_win32_1920"),
        "{error:#}"
    );
    Ok(())
}

fn replay_history(rt: &mut Runtime, ids: &[u16], timed: bool) -> Result<()> {
    use buttons::{ESCAPE, KEY_V, PAGE_UP};
    let client = ClientId(1);
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    let pc = rt.inspect()["sessions"][0]["native"]["pc"].clone();
    rt.tick(1, press(PAGE_UP))?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["review_voices"],
        serde_json::json!(ids)
    );
    rt.tick(1, press(KEY_V))?;
    // Closing during archive preparation must cancel publication.
    rt.tick(1, press(ESCAPE))?;
    assert!(!rt.host.audio_playing(client, 0)?);
    rt.tick(1, press(PAGE_UP))?;
    rt.tick(1, press(KEY_V))?;
    let until = Instant::now() + Duration::from_secs(5);
    while !rt.host.audio_playing(client, 0)? {
        ensure!(Instant::now() < until, "history replay timeout");
        rt.tick(1, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    if timed {
        // Identical source PCM on both sides of the playlist boundary.
        rt.tick(100, InputFrame::default())?;
        let first = rt
            .host
            .audio_info(client, 0)?
            .context("first replay voice")?
            .source_peak;
        rt.tick(250, InputFrame::default())?;
        let second = rt
            .host
            .audio_info(client, 0)?
            .context("second replay voice")?
            .source_peak;
        ensure!(
            (first - 0.03132).abs() < 0.001 && (second - 0.24942).abs() < 0.001,
            "LUCA history levels {first}, {second}"
        );
        rt.tick(300, InputFrame::default())?;
        assert!(!rt.host.audio_playing(client, 0)?);
    }
    assert_eq!(rt.inspect()["sessions"][0]["native"]["reviewing"], true);
    rt.tick(1, press(ESCAPE))?;
    assert!(!rt.host.audio_playing(client, 0)?);
    let state = rt.inspect();
    let native = &state["sessions"][0]["native"];
    assert_eq!(native["pc"], pc);
    assert_eq!(native["input"], true);
    assert_eq!(native["reviewing"], false);
    Ok(())
}

#[test]
fn history_replays_all_voices_of_a_page_and_leaves_the_message_held() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut rt = message_fixture(&temp, true)?;
    let until = Instant::now() + Duration::from_secs(5);
    for i in 0..3 {
        while rt.inspect()["sessions"][0]["native"]["input"] != true {
            ensure!(Instant::now() < until, "LUCA message wait");
            rt.tick(16, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        if i == 2 {
            return replay_history(&mut rt, &[1, 2], true);
        }
        rt.tick(40, InputFrame::default())?;
        let peak = rt
            .host
            .audio_info(ClientId(1), 0)?
            .context("live voice")?
            .source_peak;
        let expected = [0.03132, 0.24942][i];
        ensure!(
            (peak - expected).abs() < 0.001,
            "LUCA message {i} level {peak}"
        );
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
    }
    unreachable!()
}

#[test]
fn startup_localizes_and_waits_for_a_fresh_press() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut rt = message_game(&temp)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let layer = 0x4c55_0101;
    while rt.host.engine.layers.get(ClientId(1), layer).is_none() {
        ensure!(Instant::now() < deadline, "LUCA message timeout");
        rt.tick(
            16,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        std::thread::sleep(Duration::from_millis(1));
    }
    for expected in ["甲\n", "甲\n乙", "丙"] {
        while rt.inspect()["sessions"][0]["native"]["input"] != true {
            ensure!(Instant::now() < deadline, "LUCA page timeout");
            rt.tick(16, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        rt.tick(500, InputFrame::default())?;
        let view = rt.host.engine.layers.get(ClientId(1), layer).unwrap();
        assert!(
            matches!(&view.paint,crysirror_scene::layer::Paint::Text{text,..} if text==expected)
        );
        if expected == "丙" {
            let pc = rt.inspect()["sessions"][0]["native"]["pc"].clone();
            for (button, active) in [
                (buttons::PAGE_UP, true),
                (buttons::KEY_V, true),
                (buttons::WHEEL_UP, true),
                (buttons::WHEEL_DOWN, false),
                (buttons::WHEEL_UP, true),
                (buttons::ENTER, false),
                (buttons::PAGE_UP, true),
                (buttons::ESCAPE, false),
            ] {
                rt.tick(
                    16,
                    InputFrame {
                        buttons_pressed: button,
                        ..Default::default()
                    },
                )?;
                let diag = rt.inspect();
                let native = &diag["sessions"][0]["native"];
                assert_eq!(native["pc"], pc);
                assert_eq!(native["input"], true);
                assert_eq!(native["reviewing"], active);
                let history = rt.host.engine.layers.get(ClientId(1), layer + 2);
                if active {
                    assert!(
                        matches!(&history.unwrap().paint,crysirror_scene::layer::Paint::Text{text,..} if text=="甲\n乙")
                    );
                } else {
                    assert!(history.is_none());
                }
                assert!(
                    matches!(&rt.host.engine.layers.get(ClientId(1),layer).unwrap().paint,crysirror_scene::layer::Paint::Text{text,..} if text=="丙")
                );
            }
        }
        rt.tick(
            16,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
    }
    while !rt.vm_sessions_halted() {
        ensure!(Instant::now() < deadline, "LUCA halt timeout");
        rt.tick(16, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(rt.host.engine.layers.get(ClientId(1), layer).is_none());
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn chapters_mix_media_and_hold_messages_until_input() -> Result<()> {
    story(Language::SimplifiedChinese)
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn story_in_english() -> Result<()> {
    story(Language::English)
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn story_in_japanese() -> Result<()> {
    story(Language::Japanese)
}

#[test]
#[ignore = "needs a local Harmonia Full HD Edition installation"]
fn dialogue_ink_fits_the_story_and_history_panels() -> Result<()> {
    use crysirror_core::state::{Color, Rect, TextRun};
    for language in [
        Language::SimplifiedChinese,
        Language::Japanese,
        Language::English,
    ] {
        let temp = tempfile::tempdir()?;
        let mut rt = title_game(&temp, language)?;
        let client = ClientId(1);
        let storage = rt.host.storage(client)?;
        let cx = crysirror_resource::DecodeContext::new(client);
        let read = |name: &str| {
            storage.open_read(&crysirror_core::path::VfsPath::new(
                crysirror_core::path::Mount::Asset,
                name,
            )?)
        };
        let game = crysirror_luca::Harmonia::open(
            read("files/SCRIPT.PAK")?,
            read("files/PARAM.PAK")?,
            &cx,
        )?;
        // All MESSAGE characters must remain renderable in all three strikes.
        // Looking up only the first page misses language-specific punctuation.
        let library = rt.host.font_library(client)?;
        let layout = rt.host.text_measurement(client)?;
        let mut characters = std::collections::BTreeSet::new();
        let mut pages = vec![];
        for chapter in crysirror_luca::CHAPTERS {
            let mut page = String::new();
            let mut full = false;
            let bytes = game.chapter(chapter, &cx)?;
            let mut pos = 0;
            while pos < bytes.len() {
                let record = crysirror_luca::script::Record::at(&bytes, pos)?;
                if record.opcode == 1 && record.operands.starts_with(&30009u16.to_le_bytes()) {
                    full = record.operands[2..4] != [0, 0];
                }
                if record.opcode == 0x29 {
                    page.clear();
                }
                if record.opcode == 0x24 {
                    let line = record.dialogue()?.unwrap();
                    let caption = line.localized(language);
                    characters.extend(caption.chars().filter(|c| !c.is_control()));
                    if !caption.is_empty() {
                        page.push_str(caption);
                        // Include every visible prefix, even when the script
                        // closes the window without a final MESSAGE.
                        pages.push((full, page.clone()));
                        if line.control & 8 != 0 || line.control == 5 {
                            page.clear();
                        }
                    }
                }
                pos = record.next;
            }
            assert!(page.is_empty());
        }
        assert_eq!(pages.len(), 5874);
        let styles = if language == Language::SimplifiedChinese {
            3
        } else {
            5
        };
        for style in 0..styles {
            let suffix = if style == 0 {
                String::new()
            } else {
                panel_action("title", &mut rt, buttons::MOUSE_LEFT, [970, 650])?;
                for key in [
                    buttons::KEY_T,
                    buttons::RIGHT,
                    buttons::ESCAPE,
                    buttons::ESCAPE,
                ] {
                    panel_action("title", &mut rt, key, [0, 0])?;
                }
                format!("-style-{style}")
            };
            let view = rt.assets.text.for_client(client);
            let english = language == Language::English;
            for (size, width, height, window) in [
                (35, 1680, 920, None),
                if english {
                    (44, 1562, 845, Some(true))
                } else {
                    (46, 1550, 780, Some(true))
                },
                (40, if english { 1600 } else { 1410 }, 175, Some(false)),
            ] {
                let face = library
                    .resolve(&format!("luca-dialogue-{size}{suffix}"))?
                    .context("missing native LUCA font")?;
                // Measure each glyph once. The transparent part of a square
                // cell can extend beyond the right edge of the panel.
                let mut ink = std::collections::BTreeMap::new();
                for &ch in &characters {
                    let id = library.glyph_id(&face.alias, ch)?;
                    assert_ne!(id, 0);
                    assert!(library.glyph_advances(&face.alias, size as f32, id)?[0] > 0.);
                    let cell = library.glyph_cell(&face.alias, size as f32, id)?;
                    if matches!(ch, ' ' | '\u{3000}') {
                        assert!(cell.coverage.is_empty());
                        continue;
                    }
                    assert_eq!([cell.width, cell.height], [size; 2]);
                    let mut bounds = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
                    for (i, &opacity) in cell.coverage.iter().enumerate() {
                        if opacity > 0. {
                            let x = cell.origin[0] + (i as u32 % size) as i32;
                            let y = cell.origin[1] + (i as u32 / size) as i32;
                            bounds[0] = bounds[0].min(x);
                            bounds[1] = bounds[1].min(y);
                            bounds[2] = bounds[2].max(x + 1);
                            bounds[3] = bounds[3].max(y + 1);
                        }
                    }
                    ensure!(
                        bounds[0] < bounds[2] && cell.coverage.contains(&0.),
                        "empty or solid glyph U+{:04X}",
                        ch as u32
                    );
                    ink.insert(id, bounds);
                }
                for (index, (full, page)) in pages.iter().enumerate() {
                    // History can show any page at 35 px.
                    if window.is_some_and(|expected| expected != *full) {
                        continue;
                    }
                    let run = TextRun {
                        text: page.clone(),
                        font: face.alias.clone(),
                        size_px: size as u16,
                        color: Color([255; 4]),
                        layout_profile: crysirror_core::service::SIMPLE_TEXT_LAYOUT.into(),
                        bounds: Rect {
                            x: 0,
                            y: 0,
                            width,
                            height,
                        },
                    };
                    let glyphs = view.layout_glyphs(&run)?;
                    assert_eq!(glyphs.len(), page.chars().filter(|&ch| ch != '\n').count());
                    let pitched = if window == Some(true) {
                        use crysirror_scene::layer::Paint;
                        let Paint::GlyphRun { glyphs: placed, .. } =
                            Paint::wrapped_spans_with_pitch(
                                layout.as_ref(),
                                &face.alias,
                                size as u16,
                                [width, height],
                                &[(page.as_str(), [255; 4])],
                                65,
                            )?
                        else {
                            unreachable!()
                        };
                        assert_eq!(placed.len(), glyphs.len());
                        Some(placed)
                    } else {
                        None
                    };
                    for (i, g) in glyphs.iter().enumerate() {
                        let Some(&[left, top, right, bottom]) = ink.get(&g.glyph_id) else {
                            continue;
                        };
                        let x = g.x_26_6 / 64;
                        let y = if let Some(placed) = &pitched {
                            assert_eq!(placed[i].baseline[0], g.x_26_6 as f32 / 64.);
                            placed[i].baseline[1] as i32
                        } else {
                            g.y_26_6 / 64
                        };
                        ensure!(
                            x + left >= 0
                                && y + top >= 0
                                && x + right <= width as i32
                                && y + bottom <= height as i32,
                            "{language:?} style {style} wait {index} size {size}, clipped glyph {} at {x},{y}",
                            g.glyph_id
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

// Exercise native text speed in title mode. Finish an in-flight reveal
// separately so the next input still has to acknowledge the wait.
fn finish_reveal(rt: &mut Runtime, native: &serde_json::Value) -> Result<bool> {
    if native["revealing_text"] != true {
        return Ok(false);
    }
    assert_eq!(native["input"], false);
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    Ok(true)
}

fn check_message(
    layer: &crysirror_scene::layer::LayerSpec,
    expected: &str,
    language: Language,
    mode: u16,
) -> Result<()> {
    use crysirror_scene::layer::Paint;
    if mode == 0 {
        ensure!(
            matches!(&layer.paint, Paint::Text {text, size:40,..} if text==expected),
            "ordinary dialogue mismatch"
        );
        return Ok(());
    }
    let Paint::GlyphRun { glyphs, size, .. } = &layer.paint else {
        anyhow::bail!("expected positioned full page")
    };
    let english = language == Language::English;
    assert_eq!(*size, if english { 44. } else { 46. });
    let y = if mode == 2 {
        517.
    } else if english {
        128.
    } else {
        159.
    };
    assert_eq!(layer.rect[1], y);
    assert_eq!(layer.rect[0], 147.);
    assert_eq!(layer.rect[2], if english { 1562. } else { 1550. });
    ensure!(
        glyphs
            .iter()
            .map(|g| g.character)
            .eq(expected.chars().filter(|c| !c.is_control())),
        "full page mismatch"
    );
    let mut rows = 1;
    for pair in glyphs.windows(2) {
        let dy = pair[1].baseline[1] - pair[0].baseline[1];
        if dy != 0. {
            assert_eq!(dy, 65.);
            rows += 1;
        }
    }
    assert!(rows >= expected.lines().count());
    Ok(())
}

fn story(language: Language) -> Result<()> {
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let temp = tempfile::tempdir()?;
    let title = language == Language::English;
    let mut rt = boot_mode(&root, temp.path(), language, title)?;
    if title {
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
    }
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let cx = crysirror_resource::DecodeContext::new(client);
    let read = |name: &str| {
        storage.open_read(&crysirror_core::path::VfsPath::new(
            crysirror_core::path::Mount::Asset,
            name,
        )?)
    };
    let game =
        crysirror_luca::Harmonia::open(read("files/SCRIPT.PAK")?, read("files/PARAM.PAK")?, &cx)?;
    // Exercise native system updates only inside this test's private save mount.
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_resource::{ArchiveFormat, luca_pak::LucaPak};
    let dat = VfsPath::new(Mount::Save, "data000.dat")?;
    let info = VfsPath::new(Mount::Save, "data000.info")?;
    if language == Language::SimplifiedChinese {
        let scripts = LucaPak.open(read("files/SCRIPT.PAK")?, &cx)?;
        let data = system::data(scripts.entries().iter().map(|e| e.path.as_str()));
        let flags = crysirror_luca::save::SystemData::parse(&game, &cx, data.clone())?;
        assert!(!flags.variable(12001)? && flags.variable(12002)?);
        assert!(!flags.is_read(1, 0)?);
        assert!(flags.is_read(1, 73).is_err());
        storage.write_atomic(&info, &system::info())?;
        storage.write_atomic(&dat, &data)?;
        drop(rt);
        rt = boot(&root, temp.path(), language)?;
    }
    let code = game.chapter(1, &cx)?;
    let mut expected = vec![];
    let mut at = 0;
    while at < code.len() {
        let op = crysirror_luca::script::Record::at(&code, at)?;
        if op.opcode == 0x24 {
            expected.push(at);
        }
        at = op.next;
    }
    assert_eq!(expected.len(), 58);
    let library = rt.host.font_library(client)?;
    let deadline = Instant::now() + Duration::from_secs(330);
    let mut music = false;
    let mut effect = false;
    let mut movies = false;
    let mut lines = 0;
    let mut pressed = 0;
    let mut voice = false;
    let mut voices = 0;
    let mut polls = 0;
    loop {
        ensure!(Instant::now() < deadline, "LUCA player timeout");
        rt.tick(
            40,
            InputFrame {
                buttons_pressed: pressed,
                ..Default::default()
            },
        )?;
        pressed = 0;
        music |= rt
            .host
            .audio_info(client, 1)?
            .is_some_and(|a| a.looping && a.source_peak > 0.);
        effect |= rt
            .host
            .audio_info(client, 4)?
            .is_some_and(|a| a.looping && a.source_peak > 0.);
        movies |= [129, 132].into_iter().all(|id| {
            rt.host
                .media_info(client, id)
                .is_ok_and(|v| v.published_frames > 1)
        });
        let playing = rt.host.audio_playing(client, 0)?;
        if playing && !voice {
            voices += 1;
        }
        voice = playing;
        if lines == expected.len() {
            let info = rt.inspect();
            let diagnostics = &info["sessions"][0]["native"];
            if diagnostics["chapter"] == 2 && diagnostics["pc"] == 110 {
                let card = rt
                    .host
                    .engine
                    .layers
                    .get(client, 0x4c55_0001)
                    .context("chapter card")?;
                let rect = match language {
                    Language::English => [784., 288., 352., 288.],
                    Language::Japanese | Language::SimplifiedChinese => [800., 288., 320., 288.],
                };
                assert_eq!(card.rect, rect);
                assert_eq!(diagnostics["trophy_request"], 1);
                break;
            }
        }
        if rt.host.engine.layers.get(client, 0x4c55_0101).is_some() {
            let inspection = rt.inspect();
            let session = &inspection["sessions"][0];
            if finish_reveal(&mut rt, &session["native"])? {
                continue;
            }
            if session["native"]["input"] == true {
                let pc = session["native"]["pc"]
                    .as_u64()
                    .context("missing LUCA PC")?;
                assert_eq!(pc as usize, expected[lines]);
                if polls < 2 {
                    polls += 1;
                    continue;
                }
                let current = crysirror_luca::script::Record::at(&code, expected[lines])?
                    .dialogue()?
                    .unwrap();
                let layer = rt.host.engine.layers.get(client, 0x4c55_0101).unwrap();
                let crysirror_scene::layer::Paint::Text { text, .. } = &layer.paint else {
                    anyhow::bail!("missing message layer")
                };
                assert!(text == current.localized(language));
                if lines == 0 {
                    let crysirror_scene::layer::Paint::Text {
                        font,
                        size,
                        layout,
                        color,
                        ..
                    } = &layer.paint
                    else {
                        unreachable!()
                    };
                    assert_eq!(*size, 40);
                    assert_eq!(font, &library.resolve("luca-dialogue-40")?.unwrap().alias);
                    use crysirror_core::state::{Color, Rect, TextRun};
                    let run = TextRun {
                        text: text.clone(),
                        font: font.clone(),
                        size_px: *size,
                        color: Color(*color),
                        layout_profile: layout.clone(),
                        bounds: Rect {
                            x: 0,
                            y: 0,
                            width: layer.rect[2] as u32,
                            height: layer.rect[3] as u32,
                        },
                    };
                    let pixels = rt.assets.text.for_client(client).rasterize(&run)?;
                    assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 192));
                }
                if pc == 6202 {
                    assert_eq!(
                        rt.host.engine.layers.get(client, 0x4c55_0028).unwrap().rect,
                        [0., 0., 1920., 1080.]
                    );
                }
                if pc == 7168 || pc == 11742 {
                    let bg = rt.host.engine.layers.get(client, 0x4c55_0000).unwrap();
                    assert_eq!(bg.rect[2..], [5250., 1297.]);
                    let x = bg.rect[0];
                    for _ in 0..12 {
                        rt.tick(1000, InputFrame::default())?;
                    }
                    let bg = rt.host.engine.layers.get(client, 0x4c55_0000).unwrap();
                    if pc == 7168 {
                        assert!(bg.rect[0] < x - 400.);
                    } else {
                        assert!((bg.transform.scale_x - 0.83).abs() < 0.0001);
                    }
                }
                pressed = [buttons::ENTER, buttons::SPACE, buttons::MOUSE_LEFT][lines % 3];
                polls = 0;
                lines += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        music && effect && movies,
        "music {music}, effect {effect}, movies {movies}"
    );
    assert_eq!(voices, 15);
    assert!(!rt.host.media.has_resources());
    assert_eq!(lines, 58);
    let chapter = game.chapter(2, &cx)?;
    let mut page = String::new();
    let mut messages = 0;
    let mut continued = 0;
    let mut last_split = 0;
    let mut shakes = 0;
    let mut detached = false;
    let mut blinds = std::collections::BTreeSet::new();
    let mut spoken = 0;
    let mut widths = std::collections::BTreeSet::new();
    let mut pending = 0;
    loop {
        ensure!(Instant::now() < deadline, "LUCA second chapter timeout");
        rt.tick(
            40,
            InputFrame {
                buttons_pressed: pending,
                ..Default::default()
            },
        )?;
        pending = 0;
        let diag = rt.inspect();
        let native = &diag["sessions"][0]["native"];
        if finish_reveal(&mut rt, native)? {
            continue;
        }
        let pc = native["pc"].as_u64().context("missing chapter 2 PC")? as usize;
        if native["chapter"] == 3 {
            if native["input"] == true {
                assert_eq!(pc, 200);
                assert_eq!(native["trophy_request"], 2);
                if language == Language::SimplifiedChinese {
                    // Exercise a full live ring, including split pages and
                    // scenes that may be reviewable only during playback.
                    rt.set_canvas_image_presenter(true);
                    assert_eq!(
                        panel_action("slots", &mut rt, buttons::F1, [0, 0])?["state"],
                        "empty"
                    );
                    confirm_blank_quick_save(&mut rt)?;
                    rt.set_canvas_image_presenter(false);
                    let saved = rt
                        .host
                        .storage(client)?
                        .read(&VfsPath::new(Mount::Save, "data121.dat")?)?;
                    let slot = crysirror_luca::save::StoryData::parse(&game, &cx, &saved)?;
                    assert_eq!(slot.location().chapter, 3);
                    let points = |data: &crysirror_luca::save::StoryData| {
                        data.rollback()
                            .iter()
                            .map(|row| (row.location.chapter, row.location.pc))
                            .collect::<Vec<_>>()
                    };
                    assert_eq!(points(&slot), [(3, 48), (2, 48), (1, 48)]);
                    let count = slot.backlog().len();
                    assert_eq!(count, 500, "lost history before the third chapter");
                    let other = tempfile::tempdir()?;
                    let mut restored = boot(&root, other.path(), Language::English)?;
                    wait_for_message(&mut restored)?;
                    install_wait(&mut restored, saved)?;
                    restored.tick(
                        1,
                        InputFrame {
                            buttons_pressed: buttons::PAGE_UP,
                            ..Default::default()
                        },
                    )?;
                    let counter = &restored
                        .host
                        .engine
                        .layers
                        .get(client, 0x4c55_0104)
                        .context("restored history counter")?
                        .paint;
                    assert!(
                        matches!(counter, crysirror_scene::layer::Paint::Text{text,..} if text.starts_with(&format!("{count} / {count}"))),
                        "{counter:?}"
                    );
                    let target = slot.backlog()[0].location;
                    assert_eq!(target.chapter, 2);
                    jump_review(&mut restored, true)?;
                    let now = &restored.inspect()["sessions"][0]["native"];
                    assert_eq!(now["chapter"], target.chapter);
                    assert_eq!(now["pc"], target.pc);
                    save_after_transition(&mut restored, 1)?;
                    let bytes = restored
                        .host
                        .storage(client)?
                        .read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
                    let after = crysirror_luca::save::StoryData::parse(&game, &cx, &bytes)?;
                    assert_eq!(after.location(), target);
                    assert_eq!(after.backlog().len(), 499);
                    assert_eq!(points(&after), [(2, 48), (1, 48)]);
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        let dust = 0x4c55_0200;
        // Several nonblocking FADEs can finish in one owner step. Observe
        // the whole interval between the two MESSAGEs, not a single poll PC.
        for (start, finish) in [
            (46376, 46590),
            (51124, 51310),
            (95048, 95216),
            (120478, 120652),
        ] {
            if pc <= start || pc > finish {
                continue;
            }
            if pc != finish {
                assert_eq!(native["input"], false);
            }
            if last_split == start {
                break;
            }
            let line = crysirror_luca::script::Record::at(&chapter, start)?
                .dialogue()?
                .unwrap();
            let end = crysirror_luca::script::Record::at(&chapter, finish)?
                .dialogue()?
                .unwrap();
            assert_eq!((line.control, end.control), (5, 11));
            assert_eq!(line.value, end.value);
            assert!(end.text.iter().all(String::is_empty));
            assert!(
                rt.host.audio_playing(client, 0)?,
                "continuation voice missing at {pc}"
            );
            page.push_str(line.localized(language));
            last_split = start;
            continued += 1;
            break;
        }
        if matches!(pc, 16600 | 16674)
            && let Some(t) = rt.host.engine.layers.transition_frame()
        {
            assert!(t.mask.is_some() && !t.generated_mask);
            blinds.insert(pc);
        }
        if pc == 3090 {
            assert!((dust..dust + 22).all(|id| rt.host.engine.layers.get(client, id).is_none()));
            detached = true;
        }
        if native["input"] == true {
            let line = crysirror_luca::script::Record::at(&chapter, pc)?
                .dialogue()?
                .unwrap();
            page.push_str(line.localized(language));
            let layer = rt
                .host
                .engine
                .layers
                .get(client, 0x4c55_0101)
                .context("chapter 2 text")?;
            check_message(layer, &page, language, u16::from(pc < 10680))
                .with_context(|| format!("chapter 2 at {pc}, last split {last_split}"))?;
            if line.control & 8 != 0 {
                page.clear();
            }
            messages += 1;
            if matches!(pc, 306 | 3220 | 7778 | 10786) {
                assert!(
                    (dust..dust + 22).all(|id| rt.host.engine.layers.get(client, id).is_some())
                );
                let left = rt.host.engine.layers.get(client, dust).unwrap().rect[0];
                rt.tick(1000, InputFrame::default())?;
                let right = rt.host.engine.layers.get(client, dust).unwrap().rect[0];
                assert!((right - left - 53.25).abs() < 0.1);
            }
            if pc == 10786 {
                assert!(!rt.host.audio_playing(client, 1)?);
            }
            if matches!(pc, 35104 | 38742) {
                let plane = 0x4c55_0500;
                assert_eq!(
                    rt.host
                        .engine
                        .layers
                        .get(client, 0x4c55_001e)
                        .unwrap()
                        .parent,
                    Some(plane)
                );
                assert_eq!(
                    rt.host
                        .engine
                        .layers
                        .get(client, 0x4c55_0101)
                        .unwrap()
                        .parent,
                    None
                );
                rt.tick(160, InputFrame::default())?;
                assert!(rt.host.engine.layers.get(client, plane).unwrap().rect[1].abs() > 6.);
                shakes += 1;
            }
            if matches!(pc, 35388 | 39148) {
                assert!(rt.host.engine.layers.get(client, 0x4c55_0500).is_none());
                assert_eq!(
                    rt.host
                        .engine
                        .layers
                        .get(client, 0x4c55_001e)
                        .unwrap()
                        .parent,
                    None
                );
            }
            if line.voice != 0 {
                assert!(rt.host.audio_playing(client, 0)?, "voice missing at {pc}");
                spoken += 1;
            }
            if (26944..=34922).contains(&pc) {
                let actor = rt
                    .host
                    .engine
                    .layers
                    .get(client, 0x4c55_001e)
                    .context("chapter 2 actor")?;
                assert_eq!(actor.rect[0] + actor.transform.pivot_x, 1920.);
                assert_eq!(actor.rect[1] + actor.transform.pivot_y, 420.);
                widths.insert(actor.rect[2] as u32);
                assert_eq!(rt.host.audio_playing(client, 0)?, line.voice != 0);
                if pc == 26944 {
                    for _ in 0..40 {
                        rt.tick(100, InputFrame::default())?;
                    }
                    assert!(!rt.host.audio_playing(client, 0)?);
                    let info = rt.inspect();
                    assert_eq!(info["sessions"][0]["native"]["pc"], pc);
                    assert_eq!(info["sessions"][0]["native"]["input"], true);
                }
            }
            if pc == 120652 {
                let mut peak = 1_f32;
                for _ in 0..20 {
                    let plane = rt
                        .host
                        .engine
                        .layers
                        .get(client, 0x4c55_0500)
                        .context("zoom plane")?;
                    peak = peak.max(plane.transform.scale_x);
                    assert_eq!(plane.transform.scale_x, plane.transform.scale_y);
                    assert_eq!(
                        rt.host
                            .engine
                            .layers
                            .get(client, 0x4c55_0101)
                            .unwrap()
                            .parent,
                        None
                    );
                    rt.tick(17, InputFrame::default())?;
                }
                assert!((peak - 1.64).abs() < 0.001, "zoom peak {peak}");
                rt.tick(2000, InputFrame::default())?;
                assert!(rt.host.engine.layers.get(client, 0x4c55_0500).is_none());
                assert!(rt.host.engine.layers.get(client, 0x4c55_0028).is_none());
                assert_eq!(rt.inspect()["sessions"][0]["native"]["input"], true);
            }
            if pc == 120818 {
                rt.tick(1500, InputFrame::default())?;
                let bg = rt.host.engine.layers.get(client, 0x4c55_0000).unwrap();
                assert_eq!(bg.transform.scale_x, 2.5);
                assert_eq!(bg.transform.scale_y, 2.5);
            }
            if pc == 121270 {
                assert_eq!(
                    rt.host
                        .engine
                        .layers
                        .get(client, 0x4c55_0000)
                        .unwrap()
                        .transform
                        .scale_x,
                    1.
                );
                assert!(rt.host.engine.layers.get(client, 0x4c55_0500).is_some());
            }
            if pc == 122290 {
                assert!(!rt.host.audio_playing(client, 3)?);
            }
            pending = buttons::ENTER;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(detached);
    assert_eq!(blinds.len(), 2);
    assert!(widths.len() > 1);
    assert_eq!(spoken, 356);
    assert_eq!(messages, 1029);
    assert_eq!(continued, 4);
    assert_eq!(shakes, 2);
    for (number, last, expected) in [
        (3, 132112, 759),
        (4, 155524, 819),
        (5, 159426, 929),
        (6, 95396, 543),
        (7, 101268, 562),
        (8, 156232, 797),
        (9, 73302, 378),
    ] {
        let chapter = game.chapter(number, &cx)?;
        let mut pos = 0;
        let mut lines = 0;
        let mut easing = false;
        let mut wipe = None;
        let mut credits = [false; 3];
        let mut window_mode = 0;
        while pos <= last {
            let op = crysirror_luca::script::Record::at(&chapter, pos)?;
            let pc = pos;
            pos = op.next;
            if op.opcode != 0x24 {
                if op.opcode == 1 && op.operands.starts_with(&30009u16.to_le_bytes()) {
                    window_mode = u16::from_le_bytes(op.operands[2..4].try_into()?);
                }
                // CLOSE_WINDOW also ends a page without a finish bit.
                if op.opcode == 0x29 {
                    page.clear();
                }
                continue;
            }
            let line = op.dialogue()?.unwrap();
            page.push_str(line.localized(language));
            if line.control == 5 {
                continue;
            }
            loop {
                ensure!(
                    Instant::now() < deadline,
                    "LUCA chapter {number} timeout at {pc}"
                );
                let diag = rt.inspect();
                let native = &diag["sessions"][0]["native"];
                if finish_reveal(&mut rt, native)? {
                    continue;
                }
                if number == 9 && pc == 56792 && native["pc"] == 52300 {
                    let layers = &rt.host.engine.layers;
                    if let Some(card) = layers.get(client, 0x4c55_3001) {
                        credits[0] |= card.opacity == 255
                            && card.rect[1] == 427.
                            && rt.host.audio_playing(client, 1)?;
                        let top = layers
                            .get(client, 0x4c55_3002)
                            .context("missing EndRoll strip")?;
                        if (0.0..1000.0).contains(&top.rect[1]) {
                            let next = layers
                                .get(client, 0x4c55_3003)
                                .context("missing EndRoll tile")?;
                            assert!((next.rect[1] - top.rect[1] - top.rect[3]).abs() < 0.01);
                            credits[1] = true;
                        }
                        credits[2] |= layers
                            .get(client, 0x4c55_3008)
                            .context("missing EndRoll final card")?
                            .opacity
                            == 255;
                    }
                }
                if number == 5 && matches!(pc, 2506 | 136434) {
                    if let Some(t) = rt.host.engine.layers.transition_frame()
                        && t.options[1] == 128
                        && wipe.is_none()
                    {
                        assert_eq!(t.code, 900);
                        assert_eq!(t.owner, client.0);
                        let duration = rt.host.engine.layers.transition().unwrap().spec.duration_ms;
                        assert_eq!(duration, if pc == 2506 { 300 } else { 1000 });
                        let path = t.mask.context("missing WIPE mask")?;
                        let image = rt
                            .host
                            .published_image_resource(client, &path)?
                            .context("unpublished WIPE mask")?;
                        assert_eq!(image.size(), [1920, 1080]);
                        wipe = Some(path);
                    }
                    if native["input"] == true {
                        let path = wipe.take().context("WIPE skipped before message")?;
                        assert!(rt.host.engine.layers.transition().is_none());
                        assert!(rt.host.published_image_resource(client, &path)?.is_none());
                    }
                }
                if native["input"] == true {
                    assert_eq!(native["chapter"], number);
                    assert_eq!(native["pc"], pc);
                    let layer = rt
                        .host
                        .engine
                        .layers
                        .get(client, 0x4c55_0101)
                        .context("LUCA caption")?;
                    check_message(layer, &page, language, window_mode)
                        .with_context(|| format!("chapter {number} at {pc}"))?;
                    let window = rt
                        .host
                        .engine
                        .layers
                        .get(client, 0x4c55_0100)
                        .context("LUCA window")?;
                    // Chapter six also has a one-line NWIN after CLOSE_WINDOW.
                    // A newline alone cannot distinguish the three layouts.
                    let intertitle = window_mode == 2;
                    assert_eq!(intertitle, (number, pc) == (4, 89398));
                    if (number, pc) == (6, 5630) {
                        assert_eq!(window_mode, 1);
                        assert!(!page.contains('\n'));
                    }
                    let full = window_mode != 0;
                    assert_eq!(
                        window.rect,
                        if full {
                            [0., 0., 1920., 1080.]
                        } else {
                            [0., 675., 1920., 405.]
                        },
                        "chapter {number} PC {pc}"
                    );
                    let crysirror_scene::layer::Paint::Image { tint, .. } = &window.paint else {
                        anyhow::bail!("missing LUCA window image")
                    };
                    assert_eq!(*tint, [255, 255, 255, if intertitle { 255 } else { 160 }]);
                    if line.control & 8 != 0 {
                        page.clear();
                    }
                    lines += 1;
                    if number == 3 && pc == 125144 {
                        replay_history(&mut rt, &[1058, 346, 1059, 347, 1060, 348, 1061], false)?;
                    }
                    if number == 8 && pc == 27584 {
                        let overlay = rt
                            .host
                            .engine
                            .layers
                            .get(client, 0x4c55_003c)
                            .context("missing COLORBG_SET fill")?;
                        assert!(matches!(
                            overlay.paint,
                            crysirror_scene::layer::Paint::Solid {
                                color: [128, 0, 0, 255]
                            }
                        ));
                    }
                    // These pages exercise the original task/callback owners in
                    // context, including timed moves and temporary flash layers.
                    if language == Language::SimplifiedChinese
                        && let Some((slot, prior)) = match (number, pc) {
                            (5, 142600) => Some((1, 142544)),
                            (6, 59910) => Some((2, 59812)),
                            (8, 111176) => Some((3, 111122)),
                            (9, 63130) => Some((4, 63008)),
                            _ => None,
                        }
                    {
                        if number >= 8 {
                            for _ in 0..37 {
                                rt.tick(1000, InputFrame::default())?;
                            }
                        }
                        save_after_transition(&mut rt, slot)?;
                        let bytes = storage
                            .read(&VfsPath::new(Mount::Save, &format!("data{slot:03}.dat"))?)?;
                        let saved = crysirror_luca::save::StoryData::parse(&game, &cx, &bytes)?;
                        let last = saved.backlog().first().context("missing task page")?;
                        assert_eq!(last.location.pc, prior);
                        assert_eq!(last.task_bytes(), saved.current().task_bytes());
                        assert_eq!(last.images(), saved.current().images());
                        if number == 5 {
                            assert!(!last.images().iter().any(|(key, _)| *key == [6, 0]));
                        }
                        assert!(panel_action("slots", &mut rt, buttons::ESCAPE, [0, 0])?.is_null());
                        rt.set_canvas_image_presenter(false);
                    }
                    if number == 5 && pc == 141816 {
                        for (id, y) in [(8, 0.), (9, 1005.)] {
                            let bar = rt
                                .host
                                .engine
                                .layers
                                .get(client, 0x4c55_0000 + id)
                                .context("missing letterbox")?;
                            assert_eq!(bar.rect, [0., y, 1920., 75.]);
                        }
                        for (id, last) in [(0, [255; 4]), (30, [14, 28, 28, 255])] {
                            let layer = rt
                                .host
                                .engine
                                .layers
                                .get(client, 0x4c55_0000 + id)
                                .context("missing curve target")?;
                            let program = layer
                                .filter
                                .as_ref()
                                .and_then(|f| f.program.as_ref())
                                .context("missing tone curve")?;
                            assert_eq!(program.images.len(), 1);
                            let path = program.images[0].clone();
                            let image = rt
                                .host
                                .published_image_resource(client, &path)?
                                .context("unpublished curve")?;
                            assert_eq!(image.size(), [256, 1]);
                            assert_eq!(&image.rgba()[1020..], &last);
                        }
                    }
                    if number == 5 && pc == 142544 {
                        for _ in 0..45 {
                            rt.tick(100, InputFrame::default())?;
                            if rt.host.engine.layers.get(client, 0x4c55_0601).is_some() {
                                break;
                            }
                        }
                        let flash = rt
                            .host
                            .engine
                            .layers
                            .get(client, 0x4c55_0601)
                            .context("missing task flash")?;
                        assert!((64..=254).contains(&flash.opacity));
                        rt.tick(500, InputFrame::default())?;
                        assert!(rt.host.engine.layers.get(client, 0x4c55_0601).is_none());
                    }
                    if number == 6 && pc == 59812 {
                        let rect = |rt: &Runtime| {
                            rt.host.engine.layers.get(client, 0x4c55_001f).unwrap().rect
                        };
                        let before = rect(&rt);
                        // Adjacent random targets may coincide.
                        let mut moved = false;
                        for _ in 0..6 {
                            rt.tick(100, InputFrame::default())?;
                            let after = rect(&rt);
                            moved |= before != after;
                            assert_eq!(&before[2..], &after[2..]);
                            for i in 0..2 {
                                assert!((before[i] - after[i]).abs() <= 2.41);
                            }
                        }
                        assert!(moved);
                    }
                    if number == 6 && pc == 61616 {
                        let layer = rt.host.engine.layers.get(client, 0x4c55_001e).unwrap();
                        let program = layer
                            .filter
                            .as_ref()
                            .and_then(|f| f.program.as_ref())
                            .context("missing combined tone")?;
                        assert_eq!(program.images.len(), 1);
                        assert_eq!(program.params[3], (96f32 / 255.).to_bits());
                    }
                    if number == 7 && matches!(pc, 7494 | 8094 | 9640 | 10910) {
                        let count = (0..40)
                            .filter(|i| {
                                rt.host
                                    .engine
                                    .layers
                                    .get(client, 0x4c55_0640 + *i)
                                    .is_some()
                            })
                            .count();
                        assert_eq!(
                            count,
                            match pc {
                                7494 => 25,
                                8094 => 30,
                                9640 => 40,
                                _ => 0,
                            }
                        );
                        if count != 0 {
                            let before =
                                rt.host.engine.layers.get(client, 0x4c55_0000).unwrap().rect;
                            let mut moved = false;
                            for _ in 0..12 {
                                rt.tick(17, InputFrame::default())?;
                                let bg = rt.host.engine.layers.get(client, 0x4c55_0000).unwrap();
                                moved |= bg.rect[1] != before[1];
                                assert!((1.03..1.04).contains(&bg.transform.scale_x));
                                let dot = rt.host.engine.layers.get(client, 0x4c55_0654).unwrap();
                                assert_eq!(dot.parent, Some(0x4c55_0002));
                                assert!((64..128).contains(&dot.opacity));
                            }
                            assert!(moved);
                            let side =
                                rt.host.engine.layers.get(client, 0x4c55_0654).unwrap().rect[2];
                            assert!(match pc {
                                7494 => (2.0..6.0).contains(&side),
                                8094 => (8.0..12.0).contains(&side),
                                _ => (32.0..64.0).contains(&side),
                            });
                        }
                    }
                    if number == 7 && matches!(pc, 51594 | 51910 | 52176 | 52592) {
                        for (screen, child, clip) in [
                            (1, 1, [75., 0., 150., 1080.]),
                            (2, 3, [0., 840., 1920., 150.]),
                            (3, 5, [0., 240., 1920., 417.]),
                        ] {
                            let id = 0x4c55_0050 + screen;
                            let parent = rt.host.engine.layers.get(client, id);
                            if pc == 52592
                                || (pc == 51594 && screen > 1)
                                || (pc == 51910 && screen > 2)
                            {
                                assert!(parent.is_none());
                            } else {
                                assert_eq!(
                                    parent.context("missing SCISSOR screen")?.clip,
                                    Some(clip)
                                );
                                let image = rt
                                    .host
                                    .engine
                                    .layers
                                    .get(client, 0x4c55_0000 + child)
                                    .unwrap();
                                assert_eq!(image.parent, Some(id));
                                if screen == 3 {
                                    let actor =
                                        rt.host.engine.layers.get(client, 0x4c55_001e).unwrap();
                                    assert_eq!(actor.parent, Some(id));
                                    let program = actor
                                        .filter
                                        .as_ref()
                                        .and_then(|f| f.program.as_ref())
                                        .context("missing screen tint")?;
                                    assert_eq!(program.images.len(), 1);
                                    assert_eq!(program.params[3], (64f32 / 255.).to_bits());
                                }
                            }
                        }
                    }
                    if number == 8 && matches!(pc, 15016 | 15704) {
                        let count = (0..40)
                            .filter(|i| {
                                rt.host
                                    .engine
                                    .layers
                                    .get(client, 0x4c55_0640 + *i)
                                    .is_some()
                            })
                            .count();
                        assert_eq!(count, if pc == 15016 { 5 } else { 0 });
                    }
                    if number == 9 && pc == 73302 {
                        // 1085 only appears in IMAGEUPDATE at 74276, after
                        // the last dialogue. A fresh run must not reveal it.
                        let grid = album_action(&mut rt, buttons::KEY_C, [0, 0])?;
                        assert_eq!(grid["total"], 73);
                        assert_eq!(grid["unlocked"], 72);
                        for _ in 0..2 {
                            album_action(&mut rt, buttons::PAGE_DOWN, [0, 0])?;
                        }
                        let entry = album_action(&mut rt, buttons::DOWN, [0, 0])?;
                        assert_eq!(entry["entry"], 15);
                        assert_eq!(entry["variations"], 4);
                        assert!(album_action(&mut rt, buttons::KEY_C, [0, 0])?.is_null());
                    }
                    if number == 7 && pc == 25246 {
                        assert_eq!(native["gallery_flags"], serde_json::json!([1095]));
                    }
                    if number == 7 && matches!(pc, 1872 | 2836 | 3306 | 4114 | 5484 | 6910) {
                        let layer = rt.host.engine.layers.get(client, 0x4c55_0000).unwrap();
                        match pc {
                            1872 | 3306 | 5484 => {
                                let filter = layer.filter.as_ref().context("missing COLORLEVEL")?;
                                assert_eq!(filter.color, [1.; 3]);
                                assert_eq!(
                                    filter.color_rate,
                                    if pc == 1872 { 128. } else { 96. } / 255.
                                );
                            }
                            _ => assert!(layer.filter.is_none()),
                        }
                    }
                    if number == 3 {
                        let screen = rt.host.engine.layers.get(client, 0x4c55_0600);
                        if (122734..127306).contains(&pc) {
                            let backdrop = screen.context("missing LUCA tone")?;
                            assert!(matches!(
                                &backdrop.paint,
                                crysirror_scene::layer::Paint::Backdrop { history: false, .. }
                            ));
                            assert_eq!(backdrop.order, [7, 10]);
                            let program = backdrop
                                .filter
                                .as_ref()
                                .and_then(|f| f.program.as_ref())
                                .unwrap();
                            assert_eq!(program.params[3], 1f32.to_bits());
                            assert_eq!(program.params[4], (245f32 / 255.).to_bits());
                            assert_eq!(program.params[8], (5f32 / 255.).to_bits());
                            assert_eq!(program.params[14], (1. + 95f32 / 255.).to_bits());
                        } else {
                            assert!(screen.is_none());
                        }
                        if pc == 126516 {
                            let flash = rt
                                .host
                                .engine
                                .layers
                                .get(client, 0x4c55_003c)
                                .context("missing flash")?;
                            assert_eq!(flash.blend, crysirror_scene::layer::Blend::Add);
                            rt.tick(1100, InputFrame::default())?;
                            assert_eq!(
                                rt.host
                                    .engine
                                    .layers
                                    .get(client, 0x4c55_003c)
                                    .unwrap()
                                    .opacity,
                                0
                            );
                        }
                    }
                    if number == 4 && matches!(pc, 8414 | 12182) {
                        let rain = |rt: &Runtime| -> Result<_> {
                            let l = rt
                                .host
                                .engine
                                .layers
                                .get(client, 0x4c55_0001)
                                .context("missing rain")?;
                            Ok((serde_json::to_value(&l.paint)?, l.filter.clone()))
                        };
                        let first = rain(&rt)?;
                        rt.tick(100, InputFrame::default())?;
                        assert_ne!(first, rain(&rt)?);
                        rt.tick(900, InputFrame::default())?;
                        assert_eq!(first, rain(&rt)?);
                    }
                    if number == 4 && pc == 14036 {
                        assert!(!rt.host.audio_playing(client, 5)?);
                    }
                    if number == 4 && matches!(pc, 51234 | 56964) {
                        let id = if pc == 51234 {
                            0x4c55_001e
                        } else {
                            0x4c55_001f
                        };
                        let radius = if pc == 51234 { 12. } else { 9. };
                        let y = rt.host.engine.layers.get(client, id).unwrap().rect[1];
                        rt.tick(500, InputFrame::default())?;
                        let middle = rt.host.engine.layers.get(client, id).unwrap().rect[1];
                        rt.tick(500, InputFrame::default())?;
                        let end = rt.host.engine.layers.get(client, id).unwrap().rect[1];
                        assert!((middle - end - radius).abs() < 0.25);
                        assert!((y - end).abs() < 2.);
                    }
                    if matches!((number, pc), (8, 111122 | 113368) | (9, 2548 | 5690)) {
                        for (id, x) in [(0x4c55_0670, -0.25), (0x4c55_0671, 0.25)] {
                            let copy = rt.host.engine.layers.get(client, id);
                            if matches!(pc, 111122 | 2548) {
                                let copy = copy.context("missing SoftFilter copy")?;
                                let bg = rt.host.engine.layers.get(client, 0x4c55_0000).unwrap();
                                assert_eq!(copy.parent, Some(bg.id));
                                assert_eq!(copy.opacity, 100);
                                assert_eq!(copy.rect[0], x);
                                assert_eq!(
                                    serde_json::to_value(&copy.paint)?,
                                    serde_json::to_value(&bg.paint)?
                                );
                            } else {
                                assert!(copy.is_none());
                            }
                        }
                    }
                    if number >= 5 {
                        assert_eq!(native["trophy_request"], number - 1);
                    }
                    if number == 9 && pc == 56792 {
                        assert_eq!(credits, [true; 3]);
                        for id in 0x4c55_3000..=0x4c55_3010 {
                            assert!(rt.host.engine.layers.get(client, id).is_none());
                        }
                        assert!(!rt.host.audio_playing(client, 1)?);
                    }
                    if number == 9 && pc == 63008 {
                        let bg = rt
                            .host
                            .engine
                            .layers
                            .get(client, 0x4c55_0000)
                            .context("missing pan")?;
                        assert!(bg.transform.pose_offset.is_some());
                        assert_eq!(bg.transform.scale_y, 1.5);
                        let x = bg.rect[0];
                        rt.tick(100, InputFrame::default())?;
                        assert!(
                            rt.host.engine.layers.get(client, 0x4c55_0000).unwrap().rect[0] < x
                        );
                    }
                    rt.tick(
                        40,
                        InputFrame {
                            buttons_pressed: buttons::ENTER,
                            ..Default::default()
                        },
                    )?;
                    break;
                }
                if number == 3 && native["pc"] == 54122 && !easing {
                    let motion = rt.host.engine.layers.motion_status(client, 0x4c55_0028)?;
                    for track in motion.tracks {
                        if track.property == crysirror_scene::layer::MotionProperty::ScaleX
                            && (54..=66).contains(&track.elapsed)
                        {
                            assert_eq!(track.duration, 120);
                            let left = 1. - track.elapsed as f32 / 120.;
                            assert!((track.current - (1. + 0.1 * left * left)).abs() < 0.0001);
                            easing = true;
                        }
                    }
                }
                rt.tick(40, InputFrame::default())
                    .with_context(|| format!("chapter {number} approaching PC {pc}"))?;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(lines, expected);
        if number == 3 {
            assert!(easing);
        }
    }
    let mut final_trophy = false;
    let mut returned = false;
    while !rt.vm_sessions_halted() {
        ensure!(Instant::now() < deadline, "LUCA epilogue timeout");
        let diag = rt.inspect();
        let native = &diag["sessions"][0]["native"];
        assert_ne!(native["input"], true);
        final_trophy |= native["trophy_request"] == 10;
        if native["title"]["loading"] == false {
            assert!(title && !returned);
            returned = true;
            assert_eq!(native["title"]["clear"], true);
            assert_eq!(native["title"]["track"], 100002);
            assert_eq!(native["title"]["selected"], "Start");
            assert_eq!(native["pc"], 0);
            assert!(library.resolve("luca-dialogue-40")?.is_some());
            rt.tick(
                1,
                InputFrame {
                    buttons_pressed: buttons::UP,
                    ..Default::default()
                },
            )?;
            rt.tick(
                1,
                InputFrame {
                    buttons_pressed: buttons::ENTER,
                    ..Default::default()
                },
            )?;
            continue;
        }
        rt.tick(40, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(returned, title);
    assert!(final_trophy);
    assert!(library.resolve("luca-dialogue-40")?.is_none());
    assert!(library.resolve("luca-dialogue-35")?.is_none());
    assert!(
        library
            .resolve(if language == Language::English {
                "luca-dialogue-44"
            } else {
                "luca-dialogue-46"
            })?
            .is_none()
    );
    let data = storage.read(&dat)?;
    if language == Language::SimplifiedChinese {
        assert_eq!(storage.read(&info)?, system::info());
        assert!(data.ends_with(b"opaque\0xyz\0\0\0\0\0\0\0\0"));
        assert_eq!(data[26] & 0xe0, 0xe0);
    } else {
        let header = crysirror_luca::save::SlotInfo::parse(&storage.read(&info)?)?;
        assert_eq!(
            header.localized(language).0,
            if language == Language::Japanese {
                "システムデータ"
            } else {
                "System Data"
            }
        );
    }
    let saved = crysirror_luca::save::SystemData::parse(&game, &cx, data)?;
    // Only the imported fixture sets 12002. The story writes 12003
    // through 12011 and 12013, and the credits set 12001.
    assert_eq!(
        saved.variable(12002)?,
        language == Language::SimplifiedChinese
    );
    assert!(!saved.variable(12012)?);
    for id in (12003..=12011).chain([12001, 12013]) {
        assert!(saved.variable(id)?, "system variable {id}");
    }
    assert!(saved.music_unlocked(100024)?);
    let gallery = saved.gallery();
    assert_eq!(gallery.pages().len(), 1);
    assert_eq!(gallery.pages()[0].len(), 23);
    assert_eq!(gallery.flag(1051), Some(50));
    assert_eq!(gallery.flag(1095), Some(88));
    assert_eq!(gallery.mapped_images().count(), 90);
    // The script does not load the alternate images for these IDs.
    let locked = gallery
        .mapped_images()
        .filter(|&id| !saved.cg_unlocked(id))
        .collect::<Vec<_>>();
    assert_eq!(locked, [1065, 1074, 1076, 1077, 25131, 25134, 25137, 25140]);
    assert_eq!(saved.gallery_preview(0, 8), Some(1095));
    assert!(saved.cg_unlocked(1085));
    for chapter in 1..=9 {
        let code = game.chapter(chapter, &cx)?;
        let mut pc = 0;
        while pc < code.len() {
            let op = crysirror_luca::script::Record::at(&code, pc)?;
            if let Some(point) = op.point {
                assert!(saved.is_read(chapter, point)?, "unread {chapter} at {pc}");
            }
            pc = op.next;
        }
    }
    assert!(rt.host.engine.layers.get(client, 0x4c55_0000).is_none());
    assert!(rt.host.engine.layers.get(client, 0x4c55_0101).is_none());
    Ok(())
}
fn banks(files: &Path) -> Result<()> {
    for (i, name) in [
        "image/OTHCG",
        "image/BGMOVIE",
        "image/BGCG",
        "image/EVENTCG",
        "image/CHARCG",
        "image/SYSCG",
        "image/SYSCG2",
        "image/PARTS",
        "image/MANUAL",
        "voice/VOICE",
        "music/MUSIC",
        "se/SE",
    ]
    .into_iter()
    .enumerate()
    {
        let path = files.join(format!("{name}.PAK"));
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(
            path,
            &common::pak(100 + i as u32, &["dummy".into()], b"X").0,
        )?;
    }
    Ok(())
}

#[test]
fn system_creation_defers_until_progress_and_preserves_new_external_files() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{SlotInfo, SystemData};
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("game");
    let files = root.join("files");
    std::fs::create_dir_all(&files)?;
    let (pak, _) = system::script(vec![
        4, 0, 0x1a, 0, 4, 0, 0x1b, 0, 8, 0, 1, 0, 0xe1, 0x2e, 1, 0, // EQUN 12001,1
        6, 0, 0x78, 0, 101, 0, 6, 0, 0x18, 2, 0, 128, 4, 0, 0x19, 0,
    ])?;
    let params = common::game_paks(b"x").1;
    std::fs::write(files.join("SCRIPT.PAK"), &pak)?;
    std::fs::write(files.join("PARAM.PAK"), &params.0)?;
    banks(&files)?;
    let client = ClientId(1);
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        std::sync::Arc::new(crysirror_core::service::MemoryAssetReader(pak.into())),
        params,
        &cx,
    )?;
    let dat = VfsPath::new(Mount::Save, "data000.dat")?;
    let info = VfsPath::new(Mount::Save, "data000.info")?;
    let play = |rt: &mut Runtime| -> Result<()> {
        let until = Instant::now() + Duration::from_secs(5);
        while !rt.vm_sessions_halted() {
            ensure!(Instant::now() < until, "LUCA system save timeout");
            rt.tick(16, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    };
    let state = temp.path().join("state");
    let mut rt = boot(&root, &state, Language::English)?;
    let storage = rt.host.storage(client)?;
    assert!(!storage.exists(&dat) && !storage.exists(&info));
    play(&mut rt)?;
    drop(rt);
    let header = storage.read(&info)?;
    let metadata = SlotInfo::parse(&header)?;
    assert_eq!(
        metadata.localized(Language::Japanese),
        ("システムデータ", "")
    );
    for lang in [Language::English, Language::SimplifiedChinese] {
        assert_eq!(metadata.localized(lang), ("System Data", ""));
    }
    let data = storage.read(&dat)?;
    let saved = SystemData::parse(&game, &cx, data.clone())?;
    assert!(saved.cg_unlocked(101));
    assert!(!saved.cg_unlocked(102));
    assert!(saved.variable(12001)?);
    assert!(saved.is_read(1, 0x8000)?);
    play(&mut boot(&root, &state, Language::English)?)?;
    assert_eq!(storage.read(&info)?, header);
    assert_eq!(storage.read(&dat)?, data);
    let mut rt = boot(&root, &temp.path().join("conflict"), Language::English)?;
    let storage = rt.host.storage(client)?;
    storage.write_atomic(&info, b"external")?;
    let err = play(&mut rt).unwrap_err();
    assert!(
        format!("{err:#}").contains("appeared during play"),
        "{err:#}"
    );
    assert_eq!(storage.read(&info)?, b"external");
    assert!(!storage.exists(&dat));
    Ok(())
}

#[test]
fn system_progress_rejects_partial_pairs_and_concurrent_changes() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("game");
    let files = root.join("files");
    let state = temp.path().join("state");
    std::fs::create_dir_all(&files)?;
    let (pak, original) = system::script(vec![
        4, 0, 0x1a, 0, 4, 0, 0x1b, 0, 6, 0, 0x18, 2, 0, 128, 4, 0, 0x19, 0,
    ])?;
    std::fs::write(files.join("SCRIPT.PAK"), pak)?;
    std::fs::write(files.join("PARAM.PAK"), &common::game_paks(b"x").1.0)?;
    banks(&files)?;
    let launch = || boot(&root, &state, Language::English);
    let mut rt = launch()?;
    let storage = rt.host.storage(ClientId(1))?;
    drop(rt);
    let dat = VfsPath::new(Mount::Save, "data000.dat")?;
    let info = VfsPath::new(Mount::Save, "data000.info")?;
    storage.write_atomic(&dat, &original)?;
    assert!(launch().is_err());
    assert_eq!(storage.read(&dat)?, original);
    storage.write_atomic(&info, &system::info())?;
    let mut rt = launch()?;
    storage.write_atomic(&dat, b"external modification")?;
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        ensure!(
            Instant::now() < until && !rt.vm_sessions_halted(),
            "missed LUCA system conflict"
        );
        if let Err(error) = rt.tick(16, InputFrame::default()) {
            let reason = format!("{error:#}");
            assert!(reason.contains("system files changed"), "{reason}");
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(storage.read(&dat)?, b"external modification");
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn auto_reads_the_whole_story_after_one_toggle() -> Result<()> {
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let temp = tempfile::tempdir()?;
    let mut rt = boot(&root, temp.path(), Language::SimplifiedChinese)?;
    let client = ClientId(1);
    let until = Instant::now() + Duration::from_secs(720);
    let mut started = false;
    let mut last = None;
    let mut counts = [0usize; 9];
    let mut voiced = 0;
    while !rt.vm_sessions_halted() {
        ensure!(Instant::now() < until, "LUCA auto timeout at {last:?}");
        let mut input = InputFrame::default();
        let indicator = rt.host.engine.layers.get(client, 0x4c55_0105).is_some();
        if indicator || (!started && rt.host.engine.layers.get(client, 0x4c55_0101).is_some()) {
            let diag = rt.inspect();
            let state = &diag["sessions"][0]["native"];
            if indicator {
                assert!(started);
                assert_eq!(state["auto"], true);
                assert_eq!(state["input"], true);
                let chapter = state["chapter"].as_u64().context("LUCA auto chapter")? as usize;
                let pc = state["pc"].as_u64().context("LUCA auto PC")?;
                if last != Some((chapter, pc)) {
                    counts[chapter - 1] += 1;
                    last = Some((chapter, pc));
                    voiced += usize::from(rt.host.audio_playing(client, 0)?);
                }
            } else if state["input"] == true {
                input.buttons_pressed = buttons::KEY_A;
                started = true;
            }
        }
        let playing = indicator && rt.host.audio_playing(client, 0)?;
        rt.tick(if indicator { 150 } else { 40 }, input)
            .with_context(|| format!("LUCA auto after {last:?}"))?;
        if playing {
            ensure!(
                rt.host.engine.layers.get(client, 0x4c55_0105).is_some(),
                "LUCA auto cut off voice at {last:?}"
            );
        }
        if !indicator {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert_eq!(counts, [58, 1029, 759, 819, 929, 543, 562, 797, 378]);
    assert!(voiced > 0);
    assert!(rt.host.engine.layers.get(client, 0x4c55_0105).is_none());
    Ok(())
}

#[test]
fn auto_timing_and_cancellation_preserve_the_current_page() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut rt = message_game(&temp)?;
    let client = ClientId(1);
    let deadline = Instant::now() + Duration::from_secs(5);
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    let wait = |rt: &mut Runtime| -> Result<u64> {
        loop {
            let diag = rt.inspect();
            let state = &diag["sessions"][0]["native"];
            if state["input"] == true {
                return state["pc"].as_u64().context("LUCA page PC");
            }
            ensure!(Instant::now() < deadline, "LUCA auto page timeout");
            rt.tick(1, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let status = |rt: &Runtime, pc: u64, active: bool| {
        let diag = rt.inspect();
        let native = &diag["sessions"][0]["native"];
        assert_eq!(native["input"], true);
        assert_eq!(native["pc"], pc);
        assert_eq!(native["auto"], active);
        assert_eq!(
            rt.host.engine.layers.get(client, 0x4c55_0105).is_some(),
            active
        );
    };
    let first = wait(&mut rt)?;
    for key in [
        buttons::KEY_A,
        buttons::ENTER,
        buttons::SPACE,
        buttons::MOUSE_LEFT,
        buttons::ESCAPE,
        buttons::MOUSE_RIGHT,
    ] {
        rt.tick(1, press(buttons::KEY_A))?;
        status(&rt, first, true);
        rt.tick(1050, press(key))?;
        rt.tick(2000, InputFrame::default())?;
        status(&rt, first, false);
    }
    rt.tick(1, press(buttons::KEY_A))?;
    rt.tick(1049, InputFrame::default())?;
    status(&rt, first, true);
    rt.tick(1, InputFrame::default())?;
    let second = wait(&mut rt)?;
    assert_ne!(first, second);
    // The retained first line does not contribute to the new wait.
    rt.tick(1049, InputFrame::default())?;
    status(&rt, second, true);
    rt.tick(1, InputFrame::default())?;
    let third = wait(&mut rt)?;
    assert_ne!(second, third);
    status(&rt, third, true);
    rt.tick(100, press(buttons::PAGE_UP))?;
    status(&rt, third, false);
    assert_eq!(rt.inspect()["sessions"][0]["native"]["reviewing"], true);
    rt.tick(2000, press(buttons::ENTER))?;
    rt.tick(2000, InputFrame::default())?;
    status(&rt, third, false);
    rt.tick(1, press(buttons::KEY_A))?;
    rt.tick(1050, InputFrame::default())?;
    while !rt.vm_sessions_halted() {
        ensure!(Instant::now() < deadline, "LUCA auto halt timeout");
        rt.tick(20, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(rt.host.engine.layers.get(client, 0x4c55_0105).is_none());
    Ok(())
}

#[test]
fn gallery_inhibit_is_consumed_by_one_command_and_survives_reload_as_flags() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("game");
    let files = root.join("files");
    let state = temp.path().join("state");
    std::fs::create_dir_all(&files)?;
    let (pak, original) = system::script(vec![
        4, 0, 0x1a, 0, 4, 0, 0x1b, 0, 6, 0, 0x78, 0, 101, 0, 7, 0, 0x78, 0, 101, 0, 0,
        0, // set then clear CG
        8, 0, 0x7b, 0, 161, 134, 1, 0, 9, 0, 0x7b, 0, 161, 134, 1, 0, 0, 0, // same for music
        9, 0, 0x7b, 0, 162, 134, 1, 0, 1, 0, 8, 0, 1, 0, 0x46, 0x75, 1, 0, // EQUN 30022,1
        6, 0, 0x78, 0, 101, 0, 6, 0, 0x78, 0, 102, 0, 4, 0, 0x19, 0,
    ])?;
    std::fs::write(files.join("SCRIPT.PAK"), &pak)?;
    let params = common::game_paks(b"x").1;
    std::fs::write(files.join("PARAM.PAK"), &params.0)?;
    banks(&files)?;
    let launch = || boot(&root, &state, Language::English);
    let mut rt = launch()?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    drop(rt);
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        std::sync::Arc::new(crysirror_core::service::MemoryAssetReader(pak.into())),
        params,
        &cx,
    )?;
    let dat = VfsPath::new(Mount::Save, "data000.dat")?;
    let info = VfsPath::new(Mount::Save, "data000.info")?;
    storage.write_atomic(&dat, &original)?;
    storage.write_atomic(&info, &system::info())?;
    let before = crysirror_luca::save::SystemData::parse(&game, &cx, original.clone())?;
    assert_eq!(before.gallery_preview(0, 0), None);
    for _ in 0..2 {
        let mut rt = launch()?;
        let until = Instant::now() + Duration::from_secs(5);
        while !rt.vm_sessions_halted() {
            ensure!(Instant::now() < until, "LUCA gallery timeout");
            rt.tick(16, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        let saved = storage.read(&dat)?;
        let changes = original
            .iter()
            .zip(&saved)
            .enumerate()
            .skip(17)
            .filter_map(|(i, (a, b))| (a != b).then_some((i, a ^ b)))
            .collect::<Vec<_>>();
        // The CG bitmap begins at byte 43. Flag 10 is the third bit in byte 44.
        assert_eq!(changes, [(44, 4), (297, 2)]);
        let after = crysirror_luca::save::SystemData::parse(&game, &cx, saved)?;
        assert!(!after.music_unlocked(100001)?);
        assert!(after.music_unlocked(100002)?);
        assert!(!after.cg_unlocked(101));
        assert!(after.cg_unlocked(102));
        assert_eq!(after.gallery_preview(0, 0), Some(102));
    }
    Ok(())
}

fn album_action(rt: &mut Runtime, press: u64, pointer: [i32; 2]) -> Result<serde_json::Value> {
    panel_action("album", rt, press, pointer)
}

fn panel_action(
    field: &str,
    rt: &mut Runtime,
    press: u64,
    pointer: [i32; 2],
) -> Result<serde_json::Value> {
    let before = rt.inspect()["sessions"][0]["native"]["pc"].clone();
    rt.tick(
        16,
        InputFrame {
            buttons_pressed: press,
            pointer_x: pointer[0],
            pointer_y: pointer[1],
            ..Default::default()
        },
    )?;
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let state = rt.inspect();
        let native = &state["sessions"][0]["native"];
        assert_eq!(native["pc"], before);
        if native[field]["loading"] != true {
            return Ok(native[field].clone());
        }
        ensure!(Instant::now() < until, "LUCA {field} timeout");
        std::thread::sleep(Duration::from_millis(1));
        rt.tick(16, InputFrame::default())?;
    }
}

fn album_game(
    temp: &tempfile::TempDir,
    complete: bool,
) -> Result<(Runtime, crysirror_luca::gallery::Gallery)> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_resource::{ArchiveFormat, DecodeContext, luca_pak::LucaPak};
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let launch = || boot(&root, temp.path(), Language::English);
    let client = ClientId(1);
    let storage = launch()?.host.storage(client)?;
    let read = |name: &str| storage.open_read(&VfsPath::new(Mount::Asset, name)?);
    let cx = DecodeContext::new(client);
    let scripts = LucaPak.open(read("files/SCRIPT.PAK")?, &cx)?;
    let game =
        crysirror_luca::Harmonia::open(read("files/SCRIPT.PAK")?, read("files/PARAM.PAK")?, &cx)?;
    let gallery = game.gallery(&cx)?;
    let groups = &gallery.pages()[0];
    let mut data = system::data(scripts.entries().iter().map(|e| e.path.as_str()));
    for &id in groups
        .iter()
        .take(if complete { groups.len() } else { 1 })
        .flat_map(|g| g.iter())
    {
        let bit = gallery.flag(id).unwrap() as usize;
        data[43 + bit / 8] |= 1 << (bit % 8);
    }
    storage.write_atomic(&VfsPath::new(Mount::Save, "data000.info")?, &system::info())?;
    storage.write_atomic(
        &VfsPath::new(Mount::Save, "data000.dat")?,
        &system::wrap(&data[17..]),
    )?;
    let mut rt = launch()?;
    let until = Instant::now() + Duration::from_secs(30);
    while rt.inspect()["sessions"][0]["native"]["input"] != true {
        ensure!(Instant::now() < until, "LUCA initial message timeout");
        rt.tick(40, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok((rt, gallery))
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn album_obeys_unlocks_changes_variations_and_resumes_the_same_message() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, gallery) = album_game(&temp, false)?;
    let groups = &gallery.pages()[0];
    let client = ClientId(1);
    use buttons::*;
    album_action(&mut rt, KEY_A, [0, 0])?;
    let grid = album_action(&mut rt, KEY_C, [0, 0])?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["auto"], false);
    assert_eq!(grid["variations"], 2);
    assert_eq!(grid["total"], groups.iter().map(|v| v.len()).sum::<usize>());
    assert!(rt.host.engine.layers.get(client, 0x4c55_4000).is_some());
    let locked = album_action(&mut rt, MOUSE_LEFT, [731, 270])?;
    assert_eq!(locked["entry"], 1);
    assert_eq!(locked["variations"], 0);
    assert!(locked["image"].is_null());
    // Back during an in-flight view cancels it and keeps the grid.
    rt.tick(
        16,
        InputFrame {
            buttons_pressed: MOUSE_LEFT,
            pointer_x: 130,
            pointer_y: 280,
            ..Default::default()
        },
    )?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["album"]["loading"],
        true
    );
    let cancelled = album_action(&mut rt, ESCAPE, [0, 0])?;
    assert_eq!(cancelled["entry"], 0);
    assert!(cancelled["image"].is_null());
    let view = album_action(&mut rt, MOUSE_LEFT, [130, 280])?;
    assert_eq!(view["image"], groups[0][0]);
    assert_eq!(album_action(&mut rt, RIGHT, [0, 0])?["image"], groups[0][1]);
    assert_eq!(
        album_action(&mut rt, WHEEL_DOWN, [0, 0])?["image"],
        groups[0][0]
    );
    assert!(album_action(&mut rt, MOUSE_RIGHT, [0, 0])?["image"].is_null());
    assert_eq!(album_action(&mut rt, PAGE_UP, [0, 0])?["entry"], 18);
    assert_eq!(album_action(&mut rt, DOWN, [0, 0])?["entry"], 21);
    assert_eq!(album_action(&mut rt, RIGHT, [0, 0])?["entry"], 22);
    assert_eq!(album_action(&mut rt, RIGHT, [0, 0])?["entry"], 21);
    assert_eq!(album_action(&mut rt, MOUSE_LEFT, [1090, 978])?["page"], 0);
    assert!(album_action(&mut rt, ESCAPE, [0, 0])?.is_null());
    assert!(rt.host.engine.layers.get(client, 0x4c55_4000).is_none());
    assert_eq!(rt.inspect()["sessions"][0]["native"]["input"], true);
    rt.tick(
        16,
        InputFrame {
            buttons_pressed: KEY_C,
            ..Default::default()
        },
    )?;
    assert!(album_action(&mut rt, ESCAPE, [0, 0])?.is_null());
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn album_displays_each_native_variation_and_retires_its_image() -> Result<()> {
    use buttons::*;
    let temp = tempfile::tempdir()?;
    let (mut rt, gallery) = album_game(&temp, true)?;
    let client = ClientId(1);
    let grid = album_action(&mut rt, KEY_C, [0, 0])?;
    assert_eq!(grid["unlocked"], 73);
    let view = 0x4c55_4001;
    let mut previous = None::<String>;
    for (i, entry) in gallery.pages()[0].iter().enumerate() {
        if i != 0 && i % 6 == 0 {
            album_action(&mut rt, PAGE_DOWN, [0, 0])?;
        }
        for (j, &id) in entry.iter().enumerate() {
            let state = if j == 0 {
                album_action(
                    &mut rt,
                    MOUSE_LEFT,
                    [100 + 594 * (i % 3) as i32, 240 + 358 * ((i % 6) / 3) as i32],
                )?
            } else {
                album_action(&mut rt, ENTER, [0, 0])?
            };
            assert_eq!(state["entry"], i);
            assert_eq!(state["image"], id);
            if let Some(path) = previous.take() {
                assert!(rt.host.published_image_resource(client, &path)?.is_none());
            }
            let layer = rt
                .host
                .engine
                .layers
                .get(client, view)
                .context("LUCA CG view")?;
            let crysirror_scene::layer::Paint::Image { asset, .. } = &layer.paint else {
                anyhow::bail!("LUCA CG paint")
            };
            let bounds = layer.rect;
            let asset = asset.clone();
            assert!(rt.host.published_image_resource(client, &asset)?.is_some());
            previous = Some(asset);
            if id == 1045 {
                assert_eq!(bounds[3], 1080.);
                for (button, y) in [
                    (SPACE, -30.),
                    (DOWN, -60.),
                    (DOWN, -60.),
                    (UP, -30.),
                    (SPACE, 0.),
                ] {
                    album_action(&mut rt, button, [0, 0])?;
                    let rect = rt.host.engine.layers.get(client, view).unwrap().rect;
                    assert_eq!(rect[1], y);
                }
            } else {
                assert_eq!(bounds, [0., 0., 1920., 1080.]);
            }
        }
        album_action(&mut rt, ESCAPE, [0, 0])?;
        assert!(
            rt.host
                .published_image_resource(client, &previous.take().unwrap())?
                .is_none()
        );
    }
    album_action(&mut rt, KEY_C, [0, 0])?;
    assert!((0..32).all(|n| rt.host.engine.layers.get(client, 0x4c55_4000 + n).is_none()));
    Ok(())
}

#[test]
fn unavailable_album_assets_fail_visibly_without_leaking_the_message() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut rt = message_game(&temp)?;
    let until = Instant::now() + Duration::from_secs(5);
    while rt.inspect()["sessions"][0]["native"]["input"] != true {
        ensure!(Instant::now() < until, "LUCA initial message timeout");
        rt.tick(40, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    // Cancel before publication. The missing asset error belongs only
    // to the discarded request and must not consume the dialogue.
    rt.tick(
        16,
        InputFrame {
            buttons_pressed: buttons::KEY_C,
            ..Default::default()
        },
    )?;
    assert!(album_action(&mut rt, buttons::ESCAPE, [0, 0])?.is_null());
    assert_eq!(rt.inspect()["sessions"][0]["native"]["input"], true);
    let failure = album_action(&mut rt, buttons::KEY_C, [0, 0]).unwrap_err();
    assert!(
        format!("{failure:#}").contains("UI asset cgm_bg"),
        "{failure:#}"
    );
    for id in [0x4c55_4000, 0x4c55_0100, 0x4c55_0101] {
        assert!(rt.host.engine.layers.get(ClientId(1), id).is_none());
    }
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn slot_previews_are_isolated_read_only_and_keep_the_story_wait() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{THUMBNAIL_SIZE, encode_thumbnail};
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let temp = tempfile::tempdir()?;
    let mut rt = boot(&root, temp.path(), Language::SimplifiedChinese)?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let until = Instant::now() + Duration::from_secs(30);
    while rt.inspect()["sessions"][0]["native"]["input"] != true {
        ensure!(Instant::now() < until, "LUCA initial message timeout");
        rt.tick(40, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    let action = |rt: &mut Runtime, key| panel_action("slots", rt, key, [0, 0]);
    let empty = action(&mut rt, KEY_L)?;
    assert_eq!(empty["state"], "empty");
    assert_eq!(empty["slot"], 1);
    assert!(action(&mut rt, MOUSE_RIGHT)?.is_null());
    let [width, height] = THUMBNAIL_SIZE;
    let png = encode_thumbnail(&crysirror_image::ImageSurface {
        width,
        height,
        rgba: vec![121; (width * height * 4) as usize],
    })?;
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?;
    let identity = crysirror_luca::save::ChapterIdentity::read(&game, &cx, 1)?;
    assert_ne!(identity.tag, 0);
    let slot = system::slot_for(0, 3, identity);
    let mut originals = vec![];
    for (n, ext, bytes) in [
        (1, "dat", slot.clone()),
        (1, "info", system::info()),
        (1, "thm", png.clone()),
        (2, "dat", slot.clone()),
        (2, "info", system::info()),
        (2, "thm", vec![1]),
        (3, "thm", png.clone()),
        (
            5,
            "dat",
            system::slot_for(
                0,
                3,
                crysirror_luca::save::ChapterIdentity {
                    tag: identity.tag ^ 1,
                    ..identity
                },
            ),
        ),
        (5, "info", system::info()),
        (5, "thm", png.clone()),
        (13, "dat", slot),
        (13, "info", system::info()),
        (13, "thm", png),
        (255, "dat", vec![7]),
    ] {
        let path = VfsPath::new(Mount::Save, &format!("data{n:03}.{ext}"))?;
        storage.write_atomic(&path, &bytes)?;
        originals.push((path, bytes));
    }
    action(&mut rt, KEY_A)?;
    let first = action(&mut rt, KEY_L)?;
    assert_eq!(first["state"], "preview");
    assert_eq!(first["location"], serde_json::json!([1, 0]));
    assert_eq!(first["summary"]["backlog"], 0);
    assert_eq!(rt.inspect()["sessions"][0]["native"]["auto"], false);
    let base = 0x4c55_5000;
    let title = &rt.host.engine.layers.get(client, base + 3).unwrap().paint;
    assert!(
        matches!(title,crysirror_scene::layer::Paint::Text{text,..} if text.contains("系统") && text.contains("2024-02-29"))
    );
    let path = |rt: &Runtime| match &rt.host.engine.layers.get(client, base + 4).unwrap().paint {
        crysirror_scene::layer::Paint::Image { asset, .. } => asset.clone(),
        _ => panic!("LUCA thumbnail missing"),
    };
    let first_path = path(&rt);
    assert!(
        rt.host
            .published_image_resource(client, &first_path)?
            .is_some()
    );
    assert_eq!(action(&mut rt, ENTER)?, first);
    assert_eq!(action(&mut rt, RIGHT)?["state"], "invalid");
    assert_eq!(action(&mut rt, RIGHT)?["state"], "invalid");
    assert_eq!(action(&mut rt, RIGHT)?["state"], "empty");
    assert_eq!(action(&mut rt, RIGHT)?, first);
    let mismatched = action(&mut rt, DOWN)?;
    assert_eq!(mismatched["slot"], 5);
    assert_eq!(mismatched["state"], "invalid");
    assert_eq!(
        panel_action("slots", &mut rt, MOUSE_LEFT, [240, 210])?,
        first
    );
    let page_two = action(&mut rt, PAGE_DOWN)?;
    assert_eq!(page_two["slot"], 13);
    assert_eq!(page_two["state"], "preview");
    assert!(
        rt.host
            .published_image_resource(client, &first_path)?
            .is_none()
    );
    let second_path = path(&rt);
    rt.tick(
        16,
        InputFrame {
            buttons_pressed: PAGE_UP,
            ..Default::default()
        },
    )?;
    assert!(action(&mut rt, ESCAPE)?.is_null());
    assert!(
        rt.host
            .published_image_resource(client, &second_path)?
            .is_none()
    );
    assert!(rt.host.engine.layers.get(client, base).is_none());
    assert_eq!(rt.inspect()["sessions"][0]["native"]["input"], true);
    assert_eq!(action(&mut rt, KEY_L)?, first);
    assert!(action(&mut rt, KEY_L)?.is_null());
    for (path, bytes) in originals {
        assert_eq!(storage.read(&path)?, bytes);
    }
    Ok(())
}

fn restore_font(rt: &mut Runtime) -> Result<()> {
    let path = [
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ]
    .into_iter()
    .find(|name| Path::new(name).is_file())
    .context("test requires a local static font")?;
    rt.host.text.add_font("default", std::fs::read(path)?)?;
    Ok(())
}

fn wait_for_message(rt: &mut Runtime) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(60);
    while rt
        .host
        .engine
        .layers
        .get(ClientId(1), 0x4c55_0101)
        .is_none()
        || rt.inspect()["sessions"][0]["native"]["input"] != true
    {
        ensure!(
            Instant::now() < deadline,
            "LUCA message timeout at {:?}",
            rt.inspect()["sessions"][0]["native"]
        );
        rt.tick(40, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

fn saved_wait(
    chapter: u16,
    pc: usize,
    identity: crysirror_luca::save::ChapterIdentity,
    images: &[u16],
    music: u16,
    captions: &[usize],
) -> Vec<u8> {
    let mut bytes = wait_frame(chapter, pc, identity, images, music, captions);
    bytes.extend([0; 6]);
    system::container(bytes)
}

fn wait_frame(
    chapter: u16,
    pc: usize,
    identity: crysirror_luca::save::ChapterIdentity,
    images: &[u16],
    music: u16,
    captions: &[usize],
) -> Vec<u8> {
    let mut b = system::frame(pc as u32, 3, identity);
    b[121..123].copy_from_slice(&chapter.to_le_bytes());
    b[299] = captions.len() as u8;
    for &offset in captions.iter().rev() {
        let mut entry = [0u8; 5];
        entry[..3].copy_from_slice(&offset.to_le_bytes()[..3]);
        b.splice(300..300, entry);
    }
    if music != 0 {
        b[290..292].copy_from_slice(&music.to_le_bytes());
        b[292] = 2;
    }
    b[288] = images.len() as u8;
    for (i, id) in images.iter().enumerate().rev() {
        let mut row = [0u8; 140];
        row[76..78].copy_from_slice(&id.to_le_bytes());
        row[104..108].copy_from_slice(&1f32.to_le_bytes());
        row[108..112].copy_from_slice(&1f32.to_le_bytes());
        row[112..120].copy_from_slice(&[0, 60, 0, 60, 0, 60, 0, 60]);
        row[122] = 255;
        row[135] = 15;
        row[136] = 6;
        b.splice(290..290, [i as u8, 0].into_iter().chain(row));
    }
    system::resize_frame(&mut b);
    b
}

fn poll_restore(
    rt: &mut Runtime,
    bytes: Vec<u8>,
) -> Result<(
    crysirror_core::native_restore::OriginalRestoreTicket,
    crysirror_core::native_restore::OriginalRestoreStatus,
)> {
    use crysirror_core::native_restore::OriginalRestoreStatus;
    let client = ClientId(1);
    let ticket = rt.begin_original_save_restore(client, bytes.into())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let status = rt.poll_original_save_restore(client, ticket)?;
        if status != OriginalRestoreStatus::Preparing {
            return Ok((ticket, status));
        }
        ensure!(Instant::now() < deadline, "restore timeout");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn advancing_during_a_crossfade_keeps_the_destination_in_history() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    // Start MOVE, SCALE and two different FADEs with DRAW. The
    // player clicks before any of those host motions finish.
    let mut setup = vec![
        8, 0, 0x37, 0, 0, 1, 0xe8, 0xfd, 8, 0, 0x37, 0, 0, 2, 0xe9, 0xfd,
    ];
    setup.extend([18, 0, 0x3a, 0, 0, 1, 0, 10, 60, 0]);
    setup.extend(10f32.to_le_bytes());
    setup.extend(20f32.to_le_bytes());
    setup.extend([16, 0, 0x3f, 0, 0, 1, 60, 0]);
    setup.extend(1.5f32.to_le_bytes());
    setup.extend(2f32.to_le_bytes());
    setup.extend([14, 0, 0x3e, 0, 0, 1, 64, 60, 0, 0, 0, 0, 0, 0]);
    setup.extend([14, 0, 0x3e, 0, 0, 2, 0, 60, 0, 0, 0, 0, 0, 1]);
    setup.extend([6, 0, 0x4a, 0, 60, 0]);
    let mut rt = message_fixture_with_scene(&temp, false, None, &setup)?;
    restore_font(&mut rt)?;
    rt.set_canvas_image_presenter(true);
    wait_for_message(&mut rt)?;
    for _ in 0..2 {
        assert!(rt.host.engine.layers.transition().is_some());
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(&mut rt)?;
    }
    assert!(rt.host.engine.layers.transition().is_some());
    let first = rt.host.engine.layers.get(ClientId(1), 0x4c55_0001).unwrap();
    assert!(first.rect[0] < 15. && first.opacity > 64 && first.transform.scale_x < 1.5);
    assert!(
        rt.host
            .engine
            .layers
            .get(ClientId(1), 0x4c55_0002)
            .is_some()
    );
    rt.tick(1100, InputFrame::default())?;
    panel_action("slots", &mut rt, buttons::F1, [0, 0])?;
    confirm_blank_quick_save(&mut rt)?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?;
    let bytes = storage.read(&VfsPath::new(Mount::Save, "data121.dat")?)?;
    let story = crysirror_luca::save::StoryData::parse(&game, &cx, &bytes)?;
    assert_eq!(story.backlog().len(), 1);
    let page = &story.backlog()[0];
    assert_eq!(page.captions.len(), 2);
    assert_eq!(page.images().len(), 1);
    assert_eq!(page.images()[0].0, [0, 1]);
    let row = &page.images()[0].1;
    assert_eq!(row[76..78], 65000u16.to_le_bytes());
    assert_eq!(row[48..52], 10f32.to_le_bytes());
    assert_eq!(row[60..64], 20f32.to_le_bytes());
    assert_eq!(row[104..108], 1.5f32.to_le_bytes());
    assert_eq!(row[108..112], 2f32.to_le_bytes());
    assert_eq!(row[122], 64);
    assert_eq!(story.current().images(), page.images());
    Ok(())
}

fn review_key(rt: &mut Runtime, buttons_pressed: u64) -> Result<()> {
    rt.tick(
        1,
        InputFrame {
            buttons_pressed,
            ..Default::default()
        },
    )?;
    Ok(())
}

fn jump_review(rt: &mut Runtime, success: bool) -> Result<()> {
    use buttons::*;
    review_key(rt, KEY_J)?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["rewind"]["state"],
        "confirm"
    );
    review_key(rt, ENTER)?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let now = &rt.inspect()["sessions"][0]["native"];
        if now["rewind"]["state"] == "failed" {
            ensure!(!success, "jump failed: {now}");
            assert_eq!(now["reviewing"], true);
            return Ok(());
        }
        if now["reviewing"] == false && now["input"] == true {
            assert!(success);
            for id in [0x4c55_0102, 0x4c55_0103, 0x4c55_0104, 0x4c55_0106] {
                assert!(rt.host.engine.layers.get(ClientId(1), id).is_none());
            }
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "history jump timeout: {now}");
        review_key(rt, 0)?;
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn rewind_needs_confirmation_and_reenters_history_once() -> Result<()> {
    use buttons::*;
    let temp = tempfile::tempdir()?;
    let mut rt = message_game(&temp)?;
    restore_font(&mut rt)?;
    let pc = |rt: &Runtime| rt.inspect()["sessions"][0]["native"]["pc"].clone();
    wait_for_message(&mut rt)?;
    review_key(&mut rt, ENTER)?;
    wait_for_message(&mut rt)?;
    let target = pc(&rt);
    review_key(&mut rt, ENTER)?;
    wait_for_message(&mut rt)?;
    let current = pc(&rt);
    assert_ne!(target, current);
    for key in [PAGE_UP, KEY_J, ESCAPE, KEY_J, ENTER, MOUSE_RIGHT] {
        review_key(&mut rt, key)?;
        assert_eq!(pc(&rt), current);
    }
    assert_eq!(rt.inspect()["sessions"][0]["native"]["reviewing"], true);
    jump_review(&mut rt, true)?;
    assert_eq!(pc(&rt), target);
    let paint = &rt
        .host
        .engine
        .layers
        .get(ClientId(1), 0x4c55_0101)
        .unwrap()
        .paint;
    assert!(matches!(paint,crysirror_scene::layer::Paint::Text{text,..} if text=="甲\n乙"));
    review_key(&mut rt, PAGE_UP)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["reviewing"], false);
    review_key(&mut rt, ENTER)?;
    wait_for_message(&mut rt)?;
    assert_eq!(pc(&rt), current);
    review_key(&mut rt, PAGE_UP)?;
    let label = &rt
        .host
        .engine
        .layers
        .get(ClientId(1), 0x4c55_0104)
        .unwrap()
        .paint;
    assert!(matches!(label,crysirror_scene::layer::Paint::Text{text,..} if text=="1 / 1"));
    Ok(())
}

fn message_page_pcs(rt: &mut Runtime) -> Result<(usize, usize)> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::script::Record;
    let storage = rt.host.storage(ClientId(1))?;
    let data = storage.read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?;
    let first = u32::from_le_bytes(data[44..48].try_into()?) as usize * 4;
    let code = &data[first..];
    let pc = Record::at(code, 12)?.next;
    let next = Record::at(code, pc)?.next;
    Ok((pc, next))
}

fn quick_save_records(rt: &mut Runtime) -> Result<Vec<u8>> {
    use crysirror_core::path::{Mount, VfsPath};
    rt.set_canvas_image_presenter(true);
    panel_action("slots", rt, buttons::F1, [0, 0])?;
    confirm_blank_quick_save(rt)?;
    let file = rt
        .host
        .storage(ClientId(1))?
        .read(&VfsPath::new(Mount::Save, "data121.dat")?)?;
    Ok(crysirror_resource::luca_lzw::file(&file[17..], 8 << 20)?)
}

#[test]
fn rewind_skips_hidden_rows_and_preserves_the_wait_after_failed_preparation() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::ChapterIdentity;
    let temp = tempfile::tempdir()?;
    let mut rt = message_game(&temp)?;
    restore_font(&mut rt)?;
    wait_for_message(&mut rt)?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let (pc, next) = message_page_pcs(&mut rt)?;
    let id = ChapterIdentity { build: 0, tag: 0 };
    let mut current = wait_frame(1, next, id, &[], 0, &[next + 8]);
    let mut page = wait_frame(1, pc, id, &[], 0, &[20, pc + 8]);
    let mut hidden = wait_frame(1, 12, id, &[], 0, &[20]);
    let mut broken = page.clone();
    broken.extend([0xfe, 0x22]);
    system::resize_frame(&mut broken);
    let mut locked = page.clone();
    locked[24] = 128; // bank 7, variable 26008
    current[128] = 5;
    locked[128] = 4;
    broken[128] = 3;
    hidden[128] = 2;
    page[128] = 1;
    page[7] = 47;
    // Legacy exports can repeat both the caption and cursor.
    let mut earliest = page.clone();
    earliest[7] = 29;
    let bytes = [
        current,
        vec![0, 0, 0, 0, 5, 0],
        locked,
        broken,
        hidden,
        page,
        earliest,
    ]
    .concat();
    install_wait(&mut rt, system::container(bytes))?;
    review_key(&mut rt, PAGE_UP)?;
    review_key(&mut rt, KEY_J)?;
    assert!(rt.inspect()["sessions"][0]["native"]["rewind"].is_null());
    review_key(&mut rt, PAGE_UP)?;
    jump_review(&mut rt, false)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], next);
    assert!(rt.host.engine.layers.get(client, 0x4c55_0101).is_some());
    review_key(&mut rt, ESCAPE)?;
    review_key(&mut rt, PAGE_UP)?;
    jump_review(&mut rt, true)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
    review_key(&mut rt, PAGE_UP)?;
    let label = &rt
        .host
        .engine
        .layers
        .get(client, 0x4c55_0104)
        .context("lost earlier repeated line")?
        .paint;
    assert!(matches!(label,crysirror_scene::layer::Paint::Text{text,..} if text=="1 / 1"));
    review_key(&mut rt, ESCAPE)?;
    let slot = VfsPath::new(Mount::Save, "data121.dat")?;
    assert!(storage.read(&slot).is_err());
    let raw = quick_save_records(&mut rt)?;
    let size = u16::from_le_bytes(raw[..2].try_into()?) as usize;
    assert_eq!(raw[7], 47);
    assert_eq!(raw[size..size + 6], [0, 0, 0, 0, 1, 0]);
    assert_eq!(raw[size + 6 + 7], 29);
    Ok(())
}

#[test]
fn rewind_obeys_one_shot_locks_and_trims_only_crossed_checkpoints() -> Result<()> {
    use buttons::*;
    use crysirror_luca::save::ChapterIdentity;
    let temp = tempfile::tempdir()?;
    let mut rt = message_game(&temp)?;
    restore_font(&mut rt)?;
    wait_for_message(&mut rt)?;
    let (pc, next) = message_page_pcs(&mut rt)?;
    let id = ChapterIdentity { build: 0, tag: 0 };
    let mut current = wait_frame(1, pc, id, &[], 0, &[20, pc + 8]);
    current[24] = 129; // 26001 and 26008 both apply to this completed page.
    current[130] = 1;
    let mut marker = wait_frame(1, 8, id, &[], 0, &[]);
    marker[128] = 1;
    let mut previous = marker.clone();
    previous[7] = 31;
    let mut first_point = marker.clone();
    first_point[128] = 0;
    first_point[7] = 30;
    let mut page = wait_frame(1, next, id, &[], 0, &[next + 8]);
    page[130] = 1;
    page[297] = 11;
    let mut other = page.clone();
    other[297] = 10; // Packed bit 0 is clear.
    let bytes = [
        current,
        vec![3, 0],
        marker,
        previous,
        first_point.clone(),
        vec![2, 0],
        other,
        page,
    ]
    .concat();
    install_wait(&mut rt, system::container(bytes))?;
    // The live lock prevents visiting even the eligible older record.
    for key in [PAGE_UP, PAGE_UP, KEY_J, ESCAPE, ENTER] {
        review_key(&mut rt, key)?;
    }
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], next);
    let raw = quick_save_records(&mut rt)?;
    assert_eq!(raw[24], 0);
    assert_eq!(raw[128..131], [1, 0, 0]);
    for _ in 0..2 {
        review_key(&mut rt, PAGE_UP)?;
        review_key(&mut rt, KEY_J)?;
        assert!(rt.inspect()["sessions"][0]["native"]["rewind"].is_null());
    }
    review_key(&mut rt, PAGE_UP)?;
    jump_review(&mut rt, true)?;
    let raw = quick_save_records(&mut rt)?;
    let size = u16::from_le_bytes(raw[..2].try_into()?) as usize;
    assert_eq!(raw[size..], [vec![1, 0], first_point, vec![0, 0]].concat());
    Ok(())
}

#[test]
fn resaving_keeps_both_full_history_rings_independent_of_review() -> Result<()> {
    use buttons::*;
    use crysirror_luca::save::ChapterIdentity;
    let temp = tempfile::tempdir()?;
    let mut rt = message_game(&temp)?;
    restore_font(&mut rt)?;
    wait_for_message(&mut rt)?;
    let client = ClientId(1);
    let (pc, next) = message_page_pcs(&mut rt)?;
    let id = ChapterIdentity { build: 0, tag: 0 };
    let current = wait_frame(1, pc, id, &[], 0, &[20, pc + 8]);
    let older = wait_frame(1, next, id, &[], 0, &[next + 8]);
    // Filtered rows can also contain private task bytes. They belong
    // to their own record, never to the live scene or the next row.
    let mut partial = wait_frame(1, 12, id, &[], 0, &[20]);
    partial.extend([0xad, 0x72, 0xfe, 0x44]);
    system::resize_frame(&mut partial);
    let save = |rt: &mut Runtime| -> Result<Vec<u8>> {
        let decoded = quick_save_records(rt)?;
        let start = usize::from(u16::from_le_bytes(decoded[..2].try_into()?));
        Ok(decoded[start..].to_vec())
    };
    for duplicate in [false, true] {
        let mut rollback = 30u16.to_le_bytes().to_vec();
        for tag in 1u16..=30 {
            let mut row = partial.clone();
            row[7..9].copy_from_slice(&tag.to_le_bytes());
            rollback.extend(row);
        }
        let mut rings = rollback;
        rings.extend(500u16.to_le_bytes());
        let header = rings.len();
        for i in 0u16..500 {
            let mut row = match i {
                0 if duplicate => current.clone(),
                1 => partial.clone(),
                _ => older.clone(),
            };
            row[7..9].copy_from_slice(&(1000 + i).to_le_bytes());
            rings.extend(row);
        }
        install_wait(
            &mut rt,
            system::container([current.clone(), rings.clone()].concat()),
        )?;
        let press = |buttons_pressed| InputFrame {
            buttons_pressed,
            ..Default::default()
        };
        rt.tick(1, press(PAGE_UP))?;
        let count = if duplicate { 498 } else { 499 };
        let label = &rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_0104)
            .context("history counter")?
            .paint;
        assert!(
            matches!(label, crysirror_scene::layer::Paint::Text{text,..} if text == &format!("{count} / {count}"))
        );
        rt.tick(1, press(ESCAPE))?;
        assert_eq!(save(&mut rt)?, rings);
        rt.tick(1, press(ENTER))?;
        wait_for_message(&mut rt)?;
        let after = save(&mut rt)?;
        if duplicate {
            assert_eq!(after, rings);
        } else {
            assert_eq!(after[..header], rings[..header]);
            let size = usize::from(u16::from_le_bytes(after[header..header + 2].try_into()?));
            assert_eq!(
                after[header + size..],
                rings[header..rings.len() - older.len()]
            );
        }
    }
    Ok(())
}

#[test]
fn restore_preparation_keeps_live_wait_until_commit_and_recovers_a_spread() -> Result<()> {
    use crysirror_core::native_restore::OriginalRestoreStatus;
    let temp = tempfile::tempdir()?;
    let mut rt = message_fixture(&temp, true)?;
    restore_font(&mut rt)?;
    wait_for_message(&mut rt)?;
    let client = ClientId(1);
    let before = rt.inspect()["sessions"][0]["native"].clone();
    let time = rt.host.now_ms();
    let identity = crysirror_luca::save::ChapterIdentity { build: 0, tag: 0 };
    let game = temp.path().join("game/files");
    let data = std::fs::read(game.join("SCRIPT.PAK"))?;
    let first = u32::from_le_bytes(data[44..48].try_into()?) as usize * 4;
    let code = &data[first..];
    let pc = crysirror_luca::script::Record::at(code, 12)?.next;
    let next = crysirror_luca::script::Record::at(code, pc)?.next;
    let slot = saved_wait(1, pc, identity, &[65001], 0, &[20, pc + 8]);
    let (ticket, status) = poll_restore(&mut rt, slot.clone())?;
    assert_eq!(status, OriginalRestoreStatus::Ready);
    assert_eq!(rt.inspect()["sessions"][0]["native"], before);
    assert_eq!(rt.host.now_ms(), time);
    assert!(rt.host.engine.layers.get(client, 0x4c55_0000).is_none());
    rt.cancel_original_save_restore(client, ticket)?;
    rt.release_original_save_restore(client, ticket)?;
    // A valid task tail cannot activate an absent picture. Reject the
    // candidate before loading PARTS or replacing the held voice.
    let mut orphan = wait_frame(1, pc, identity, &[65001], 0, &[20, pc + 8]);
    orphan.truncate(orphan.len() - 3);
    orphan.extend([
        6, 0, 32, 0, 0, 0, 0, 0, 0, 2, 254, 255, 0, 0, 254, 254, 254, 255, 0, 0, 254, 254, 254,
        255, 1, 0, 0, 254, 254, 254, 255, 0, 0, 0, 0,
    ]);
    system::resize_frame(&mut orphan);
    orphan.extend([0; 6]);
    for bytes in [
        system::container(orphan),
        system::slot(0, 3),
        saved_wait(1, pc, identity, &[65001, 6543], 0, &[]),
        saved_wait(1, pc, identity, &[], 1, &[]),
    ] {
        let (ticket, status) = poll_restore(&mut rt, bytes)?;
        assert!(
            matches!(status, OriginalRestoreStatus::Failed(_)),
            "{status:?}"
        );
        rt.release_original_save_restore(client, ticket)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"], before);
        assert_eq!(rt.host.now_ms(), time);
        assert!(rt.host.audio_playing(client, 0)?);
    }
    let (ticket, status) = poll_restore(&mut rt, slot)?;
    assert_eq!(status, OriginalRestoreStatus::Ready);
    rt.commit_original_save_restore(client, ticket)?;
    rt.release_original_save_restore(client, ticket)?;
    assert!(rt.host.engine.layers.get(client, 0x4c55_0000).is_some());
    rt.tick(40, InputFrame::default())?;
    let restored = rt.host.audio_info(client, 0)?.context("restored voice")?;
    assert!((restored.source_peak - 0.24942).abs() < 0.001);
    let paint = &rt
        .host
        .engine
        .layers
        .get(client, 0x4c55_0101)
        .unwrap()
        .paint;
    assert!(matches!(paint,crysirror_scene::layer::Paint::Text{text,..} if text=="甲\n乙"));
    assert!(rt.host.audio_playing(client, 0)?);
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], next);
    assert!(!rt.host.audio_playing(client, 0)?);
    replay_history(&mut rt, &[1, 2], true)?;
    // An independent load recovers history from disk, including its voices.
    let mut copy = wait_frame(1, next, identity, &[], 0, &[next + 8]);
    copy.extend([0, 0, 0, 0, 1, 0]);
    copy.extend(wait_frame(1, pc, identity, &[], 0, &[20, pc + 8]));
    let (ticket, status) = poll_restore(&mut rt, system::container(copy))?;
    assert_eq!(status, OriginalRestoreStatus::Ready);
    rt.commit_original_save_restore(client, ticket)?;
    rt.release_original_save_restore(client, ticket)?;
    assert!(rt.host.engine.layers.get(client, 0x4c55_0000).is_none());
    replay_history(&mut rt, &[1, 2], true)
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn restore_from_slot_switches_chapter_pictures_audio_and_held_message_together() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::{
        save::{ChapterIdentity, THUMBNAIL_SIZE, encode_thumbnail},
        script::Record,
    };
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let temp = tempfile::tempdir()?;
    let mut rt = boot(&root, temp.path(), Language::SimplifiedChinese)?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    wait_for_message(&mut rt)?;
    let before = rt.inspect()["sessions"][0]["native"]["pc"].clone();
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?;
    let code = game.chapter(2, &cx)?;
    let pc = 26944;
    let op = Record::at(&code, pc)?;
    let line = op.dialogue()?.context("installed message")?;
    assert_eq!(line.voice, 1);
    let at = pc + 8 + 2 * (op.flags & 3).count_ones() as usize;
    let identity = ChapterIdentity::read(&game, &cx, 2)?;
    // Match the SCALE and actor placement immediately before this wait.
    // Add music and a looping effect from earlier in the same chapter.
    let mut frame = wait_frame(2, pc, identity, &[7, 10755], 1, &[at]);
    let background = 292;
    for offset in [104, 108] {
        frame[background + offset..background + offset + 4].copy_from_slice(&1.1f32.to_le_bytes());
    }
    let actor = background + 142;
    frame[actor - 2] = 3;
    frame[actor + 48..actor + 52].copy_from_slice(&640f32.to_le_bytes());
    frame[actor + 60..actor + 64].copy_from_slice(&(-80f32).to_le_bytes());
    let se = 295 + 2 * 142;
    frame[se] = 1;
    frame.splice(se + 1..se + 1, [0x4d, 0x0d, 3, 2, 0, 60, 0, 0, 60]);
    system::resize_frame(&mut frame);
    frame.extend([0; 6]);
    let slot = system::container(frame);
    let bad = saved_wait(2, pc, identity, &[7, 64999], 1, &[at]);
    let [width, height] = THUMBNAIL_SIZE;
    let png = encode_thumbnail(&crysirror_image::ImageSurface {
        width,
        height,
        rgba: vec![121; (width * height * 4) as usize],
    })?;
    let file = |n, ext| VfsPath::new(Mount::Save, &format!("data{n:03}.{ext}"));
    for (n, bytes) in [(1, &slot), (2, &bad)] {
        storage.write_atomic(&file(n, "dat")?, bytes)?;
        storage.write_atomic(&file(n, "info")?, &system::info())?;
        storage.write_atomic(&file(n, "thm")?, &png)?;
    }
    let action = |rt: &mut Runtime, key| panel_action("slots", rt, key, [0, 0]);
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    assert_eq!(action(&mut rt, KEY_L)?["state"], "preview");
    storage.write_atomic(&file(1, "dat")?, &bad)?;
    let changed = action(&mut rt, KEY_R)?;
    assert!(
        changed["error"]
            .as_str()
            .is_some_and(|e| e.contains("changed since preview")),
        "{changed}"
    );
    storage.write_atomic(&file(1, "dat")?, &slot)?;
    assert_eq!(action(&mut rt, RIGHT)?["slot"], 2);
    let broken = action(&mut rt, KEY_R)?;
    assert!(
        broken["error"]
            .as_str()
            .is_some_and(|e| e.contains("64999")),
        "{broken}"
    );
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], before);
    action(&mut rt, ESCAPE)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["input"], true);
    let image_path = |rt: &Runtime, id| match &rt.host.engine.layers.get(client, id).unwrap().paint
    {
        crysirror_scene::layer::Paint::Image { asset, .. } => asset.clone(),
        _ => panic!("LUCA image missing"),
    };
    let mut previous: Option<String> = None;
    for round in 0..2 {
        action(&mut rt, KEY_L)?;
        if round == 1 {
            action(&mut rt, RIGHT)?;
            assert_eq!(action(&mut rt, RIGHT)?["slot"], 3);
        }
        let thumb = image_path(&rt, 0x4c55_5004);
        rt.tick(1, press(KEY_R))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let view = rt.inspect();
            let s = &view["sessions"][0]["native"]["slots"];
            if s.is_null() {
                break;
            }
            ensure!(
                s["error"].is_null() && Instant::now() < deadline,
                "slot restore failed {s}"
            );
            rt.tick(1, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(rt.host.engine.layers.get(client, 0x4c55_5000).is_none());
        assert!(rt.host.published_image_resource(client, &thumb)?.is_none());
        if let Some(path) = previous.take() {
            assert!(rt.host.published_image_resource(client, &path)?.is_none());
        }
        previous = Some(image_path(&rt, 0x4c55_0000));
        let bg = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_0000)
            .context("restored background")?;
        assert!(
            (bg.transform.scale_x - 1.1).abs() < 0.0001
                && (bg.transform.scale_y - 1.1).abs() < 0.0001
        );
        let actor = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_001e)
            .context("restored actor")?;
        assert_eq!(actor.rect[0] + actor.transform.pivot_x, 1920.);
        assert_eq!(actor.rect[1] + actor.transform.pivot_y, 420.);
        assert!(
            rt.host
                .audio_info(client, 2)?
                .is_some_and(|info| info.looping)
        );
        let restored = rt.inspect();
        let native = &restored["sessions"][0]["native"];
        assert_eq!(native["chapter"], 2);
        assert_eq!(native["pc"], pc);
        assert_eq!(native["input"], true);
        let paint = &rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_0101)
            .unwrap()
            .paint;
        assert!(
            matches!(paint,crysirror_scene::layer::Paint::Text{text,..} if text==line.localized(Language::SimplifiedChinese))
        );
        assert!(rt.host.audio_playing(client, 0)?);
        assert!(
            rt.host
                .audio_info(client, 1)?
                .is_some_and(|info| info.looping)
        );
        if round == 0 {
            // Re-save with active loop channels. The GPU test covers
            // composition. Here the presenter supplies a fixed RGBA frame.
            rt.set_canvas_image_presenter(true);
            action(&mut rt, KEY_L)?;
            action(&mut rt, RIGHT)?;
            assert_eq!(action(&mut rt, RIGHT)?["slot"], 3);
            rt.tick(1, press(KEY_S))?;
            rt.prepare_canvas_images(|_, _| {
                Ok(Some(std::sync::Arc::new(
                    crysirror_core::service::MemoryAssetReader(vec![255; 1920 * 1080 * 4].into()),
                )))
            })?;
            let saved = action(&mut rt, 0)?;
            ensure!(saved["state"] == "preview", "{saved}");
            let original = crysirror_luca::save::StoryData::parse(&game, &cx, &slot)?;
            let copy = crysirror_luca::save::StoryData::parse(
                &game,
                &cx,
                &storage.read(&file(3, "dat")?)?,
            )?;
            assert_eq!(copy.current().audio, original.current().audio);
            assert_eq!(copy.current().images(), original.current().images());
            action(&mut rt, ESCAPE)?;
        }
        rt.tick(1, press(ENTER))?;
        wait_for_message(&mut rt)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], op.next);
    }
    assert_eq!(storage.read(&file(1, "dat")?)?, slot);
    assert_eq!(storage.read(&file(2, "dat")?)?, bad);
    Ok(())
}

fn save_first_background(rt: &mut Runtime) -> Result<serde_json::Value> {
    capture_background(rt, buttons::KEY_S)
}

fn capture_background(rt: &mut Runtime, key: u64) -> Result<serde_json::Value> {
    capture_at(
        rt,
        InputFrame {
            buttons_pressed: key,
            ..Default::default()
        },
    )
}

fn capture_at(rt: &mut Runtime, input: InputFrame) -> Result<serde_json::Value> {
    rt.tick(1, input)?;
    let pending = rt.inspect()["sessions"][0]["native"]["slots"].clone();
    ensure!(
        pending["loading"] == true,
        "capture not requested: {pending}"
    );
    let mut captured = false;
    rt.prepare_canvas_images(|request, assets| {
        assert_eq!(request.size, [1920, 1080]);
        assert!(request.layers.iter().all(|layer| layer.order < [8, 0]));
        let mut images = request
            .layers
            .iter()
            .filter_map(|layer| match &layer.paint {
                crysirror_scene::layer::Paint::Image { asset, .. } => Some(asset),
                _ => None,
            });
        let asset = images.next().context("missing LUCA background")?;
        assert!(images.next().is_none());
        let surface = assets
            .surface(ClientId(1), asset)
            .context("missing LUCA surface")?;
        assert_eq!([surface.width, surface.height], request.size);
        captured = true;
        Ok(Some(std::sync::Arc::new(
            crysirror_core::service::MemoryAssetReader(surface.rgba.clone()),
        )))
    })?;
    ensure!(captured, "thumbnail request missing");
    panel_action("slots", rt, 0, [0, 0])
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn write_story_reload_in_another_language_and_keep_existing_files() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{StoryData, StoryPreview};
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let temp = tempfile::tempdir()?;
    let client = ClientId(1);
    let mut rt = boot(&root, temp.path(), Language::SimplifiedChinese)?;
    wait_for_message(&mut rt)?;
    let storage = rt.host.storage(client)?;
    let file = |name: &str| VfsPath::new(Mount::Save, name);
    let action = |rt: &mut Runtime, key| panel_action("slots", rt, key, [0, 0]);
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    let pc = rt.inspect()["sessions"][0]["native"]["pc"]
        .as_u64()
        .unwrap() as usize;
    assert_eq!(action(&mut rt, KEY_L)?["state"], "empty");
    let disabled = action(&mut rt, KEY_S)?;
    ensure!(disabled["error"].is_string(), "no presenter: {disabled}");
    rt.set_canvas_image_presenter(true);
    rt.tick(1, press(KEY_S))?;
    assert!(action(&mut rt, ESCAPE)?.is_null());
    assert!(storage.read(&file("data001.dat")?).is_err());
    assert_eq!(action(&mut rt, KEY_L)?["state"], "empty");
    let saved = save_first_background(&mut rt)?;
    ensure!(
        saved["state"] == "preview" && saved["error"].is_null(),
        "save failed: {saved}"
    );
    assert_eq!(saved["location"], serde_json::json!([1, pc]));
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?;
    let dat = storage.read(&file("data001.dat")?)?;
    let info = storage.read(&file("data001.info")?)?;
    let thumb = storage.read(&file("data001.thm")?)?;
    let story = StoryData::parse(&game, &cx, &dat)?;
    assert_eq!(story.current().images().len(), 1);
    assert_eq!(story.current().captions.len(), 1);
    let preview = StoryPreview::parse(&game, &cx, &info, &dat, &thumb)?;
    let code = game.chapter(1, &cx)?;
    let record = crysirror_luca::script::Record::at(&code, pc)?;
    let line = record.dialogue()?.context("message")?;
    let mut titles = std::collections::BTreeSet::new();
    for lang in [
        Language::Japanese,
        Language::English,
        Language::SimplifiedChinese,
    ] {
        let (title, desc) = preview.info.localized(lang);
        assert_eq!(desc, line.localized(lang));
        assert!(!title.is_empty());
        titles.insert(title);
    }
    assert_eq!(titles.len(), 3);
    assert_eq!(action(&mut rt, KEY_S)?["overwrite"], "cancel");
    assert_eq!(action(&mut rt, ENTER)?, saved);
    assert_eq!(storage.read(&file("data001.info")?)?, info);
    assert_eq!(action(&mut rt, RIGHT)?["slot"], 2);
    storage.write_atomic(&file("DATA002.THM")?, b"reserved")?;
    let collision = save_first_background(&mut rt)?;
    ensure!(
        collision["error"]
            .as_str()
            .is_some_and(|v| v.contains("occupied")),
        "{collision}"
    );
    assert_eq!(storage.read(&file("DATA002.THM")?)?, b"reserved");
    for name in ["data002.dat", "data002.info"] {
        assert!(storage.read(&file(name)?).is_err());
    }
    drop(storage);
    drop(rt);
    let mut rt = boot(&root, temp.path(), Language::English)?;
    wait_for_message(&mut rt)?;
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], record.next);
    assert_eq!(action(&mut rt, KEY_L)?["state"], "preview");
    let load = |rt: &mut Runtime, pc: usize| -> Result<()> {
        rt.tick(1, press(KEY_R))?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let state = rt.inspect();
            let native = &state["sessions"][0]["native"];
            if native["slots"].is_null() {
                assert_eq!(native["pc"], pc);
                assert_eq!(native["input"], true);
                break;
            }
            ensure!(
                native["slots"]["error"].is_null() && Instant::now() < deadline,
                "load failed: {native}"
            );
            rt.tick(1, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    };
    load(&mut rt, pc)?;
    let library = rt.host.font_library(client)?;
    let face = library
        .resolve("luca-dialogue-40")?
        .context("English dialogue face")?;
    let paint = &rt
        .host
        .engine
        .layers
        .get(client, 0x4c55_0101)
        .unwrap()
        .paint;
    assert!(
        matches!(paint,crysirror_scene::layer::Paint::Text{text,font,..}
            if text.trim()==line.localized(Language::English).trim() && *font == face.alias)
    );
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], record.next);
    rt.set_canvas_image_presenter(true);
    action(&mut rt, KEY_L)?;
    assert_eq!(action(&mut rt, RIGHT)?["state"], "invalid");
    assert_eq!(action(&mut rt, RIGHT)?["slot"], 3);
    let second = save_first_background(&mut rt)?;
    ensure!(
        second["summary"]["backlog"] == 1,
        "missing saved history: {second}"
    );
    load(&mut rt, record.next)?;
    rt.tick(1, press(PAGE_UP))?;
    let page = &rt
        .host
        .engine
        .layers
        .get(client, 0x4c55_0103)
        .context("missing restored history")?
        .paint;
    assert!(
        matches!(page,crysirror_scene::layer::Paint::Text{text,..} if text==line.localized(Language::English))
    );
    rt.tick(1, press(ESCAPE))?;
    action(&mut rt, KEY_L)?;
    assert_eq!(action(&mut rt, PAGE_UP)?["slot"], 109);
    for k in [DOWN, DOWN, RIGHT, RIGHT, RIGHT] {
        action(&mut rt, k)?;
    }
    assert_eq!(action(&mut rt, 0)?["slot"], 120);
    let last = save_first_background(&mut rt)?;
    ensure!(
        last["summary"]["backlog"] == 1,
        "lost imported history: {last}"
    );
    let storage = rt.host.storage(client)?;
    let last = StoryData::parse(&game, &cx, &storage.read(&file("data120.dat")?)?)?;
    assert_eq!(last.backlog()[0].location.pc, pc);
    assert_eq!(last.backlog()[0].images(), story.current().images());
    action(&mut rt, ESCAPE)?;
    // An old CrySirror slot beyond the normal grid is still loadable.
    for ext in ["dat", "info", "thm"] {
        storage.write_atomic(
            &file(&format!("data254.{ext}"))?,
            &storage.read(&file(&format!("data120.{ext}"))?)?,
        )?;
    }
    action(&mut rt, KEY_L)?;
    assert_eq!(action(&mut rt, PAGE_UP)?["slot"], 254);
    let imported = action(&mut rt, KEY_S)?;
    assert_eq!(imported["state"], "preview");
    assert!(imported["overwrite"].is_null());
    load(&mut rt, record.next)?;
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn ordinary_save_pointer_requires_a_distinct_confirmation_and_restores_the_new_line() -> Result<()>
{
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    let (_temp, mut rt, _game, _cx) = installed_scene_mode(true)?;
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    let click = |x, y| InputFrame {
        pointer_x: x,
        pointer_y: y,
        ..press(MOUSE_LEFT)
    };
    let slots = |rt: &mut Runtime, key| panel_action("slots", rt, key, [0, 0]);
    let pc = |rt: &Runtime| rt.inspect()["sessions"][0]["native"]["pc"].clone();
    let menu = |r: &mut Runtime, k| panel_action("system_menu", r, k, [0, 0]);
    let enter_save = |rt: &mut Runtime| -> Result<()> {
        assert_eq!(menu(rt, KEY_W)?["selected"], "Save");
        assert_eq!(slots(rt, ENTER)?["state"], "empty");
        Ok(())
    };
    let close = |rt: &mut Runtime| -> Result<()> {
        assert!(slots(rt, ESCAPE)?.is_null());
        assert!(menu(rt, ESCAPE)?.is_null());
        Ok(())
    };
    rt.set_canvas_image_presenter(true);
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    let first = pc(&rt);
    enter_save(&mut rt)?;
    let saved = capture_at(&mut rt, click(1100, 740))?;
    assert_eq!(saved["slot"], 11);
    assert_eq!(saved["location"][1], first);
    close(&mut rt)?;
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    let next = pc(&rt);
    assert_ne!(first, next);
    enter_save(&mut rt)?;
    let storage = rt.host.storage(ClientId(1))?;
    let path = VfsPath::new(Mount::Save, "data011.dat")?;
    let original = storage.read(&path)?;
    let hit = |r: &mut Runtime, x, y| panel_action("slots", r, MOUSE_LEFT, [x, y]);
    let prompt = hit(&mut rt, 1100, 740)?;
    assert_eq!(prompt["slot"], 11);
    assert_eq!(prompt["overwrite"], "cancel");
    assert_eq!(hit(&mut rt, 1100, 740)?, prompt);
    let title = &rt
        .host
        .engine
        .layers
        .get(ClientId(1), 0x4c55_5002)
        .unwrap()
        .paint;
    assert!(matches!(title, crysirror_scene::layer::Paint::Text{text,..} if text.contains("#011")));
    assert_eq!(hit(&mut rt, 700, 555)?, saved);
    assert_eq!(slots(&mut rt, ENTER)?, prompt);
    rt.tick(1, click(1100, 555))?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["slots"]["loading"],
        true
    );
    assert_eq!(hit(&mut rt, 700, 555)?, saved);
    assert_eq!(storage.read(&path)?, original);
    assert_eq!(hit(&mut rt, 1100, 740)?, prompt);
    let updated = capture_at(&mut rt, click(1100, 555))?;
    assert_eq!(updated["slot"], 11);
    assert_eq!(updated["location"][1], next);
    assert_ne!(storage.read(&path)?, original);
    close(&mut rt)?;
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    assert_ne!(pc(&rt), next);
    assert_eq!(slots(&mut rt, KEY_L)?["slot"], 11);
    rt.tick(1, press(KEY_R))?;
    wait_for_message(&mut rt)?;
    assert_eq!(pc(&rt), next);
    assert!(rt.inspect()["sessions"][0]["native"]["slots"].is_null());
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn ordinary_save_overwrite_holds_selection_and_checks_the_preview_again() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    rt.set_canvas_image_presenter(true);
    let storage = rt.host.storage(ClientId(1))?;
    let path = |ext: &str| VfsPath::new(Mount::Save, &format!("data001.{ext}"));
    let parts = || -> Result<_> {
        Ok([
            storage.read(&path("dat")?)?,
            storage.read(&path("info")?)?,
            storage.read(&path("thm")?)?,
        ])
    };
    let action = |rt: &mut Runtime, k| panel_action("slots", rt, k, [0, 0]);
    let pc = |rt: &Runtime| rt.inspect()["sessions"][0]["native"]["pc"].clone();
    let first = pc(&rt);
    assert_eq!(action(&mut rt, KEY_L)?["state"], "empty");
    assert_eq!(save_first_background(&mut rt)?["location"][1], first);
    let old = parts()?;
    action(&mut rt, ESCAPE)?;
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    let next = pc(&rt);
    assert_ne!(first, next);
    let preview = action(&mut rt, KEY_L)?;
    assert_eq!(preview["location"][1], first);
    let prompt = action(&mut rt, KEY_S)?;
    assert_eq!(prompt["overwrite"], "cancel");
    for key in [KEY_S, PAGE_DOWN, KEY_R, DOWN] {
        assert_eq!(action(&mut rt, key)?, prompt);
    }
    assert_eq!(action(&mut rt, ENTER)?, preview);
    action(&mut rt, KEY_S)?;
    assert_eq!(action(&mut rt, RIGHT)?["overwrite"], "replace");
    assert_eq!(action(&mut rt, ESCAPE)?, preview);
    assert_eq!(parts()?, old);
    let lock = storage.acquire_lease("luca-slot-001")?;
    action(&mut rt, KEY_S)?;
    action(&mut rt, RIGHT)?;
    let busy = capture_background(&mut rt, ENTER)?;
    assert!(
        busy["error"]
            .as_str()
            .is_some_and(|s| s.contains("luca-slot-001")),
        "{busy}"
    );
    assert_eq!(parts()?, old);
    drop(lock);
    action(&mut rt, KEY_S)?;
    action(&mut rt, RIGHT)?;
    let written = capture_background(&mut rt, ENTER)?;
    assert_eq!(written["location"][1], next, "{written}");
    assert!(written["overwrite"].is_null() && written["error"].is_null());
    let new = parts()?;
    assert_ne!(new[0], old[0]);
    let story = crysirror_luca::save::StoryData::parse(&game, &cx, &new[0])?;
    assert_eq!(story.location().pc, next.as_u64().unwrap() as usize);
    assert_eq!(
        story.backlog()[0].location.pc,
        first.as_u64().unwrap() as usize
    );

    action(&mut rt, KEY_S)?;
    action(&mut rt, RIGHT)?;
    storage.write_atomic(&path("thm")?, b"external")?;
    let stale = capture_background(&mut rt, SPACE)?;
    assert!(
        stale["error"]
            .as_str()
            .is_some_and(|s| s.contains("changed since preview")),
        "{stale}"
    );
    assert!(stale["overwrite"].is_null());
    let [dat, info, _] = new;
    assert_eq!(parts()?, [dat, info, b"external".to_vec()]);
    action(&mut rt, ESCAPE)?;
    let invalid = action(&mut rt, KEY_L)?;
    assert_eq!(invalid["state"], "invalid");
    assert_eq!(action(&mut rt, KEY_S)?, invalid);
    assert_eq!(pc(&rt), next);
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn quick_slot_confirms_replacement_and_rejects_changed_parts() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    rt.set_canvas_image_presenter(true);
    let storage = rt.host.storage(ClientId(1))?;
    let data = VfsPath::new(Mount::Save, "data121.dat")?;
    let info = VfsPath::new(Mount::Save, "data121.info")?;
    let action = |rt: &mut Runtime, k| panel_action("slots", rt, k, [0, 0]);
    let pc = |rt: &Runtime| rt.inspect()["sessions"][0]["native"]["pc"].clone();
    let first = pc(&rt);
    assert_eq!(action(&mut rt, F2)?["state"], "empty");
    assert_eq!(action(&mut rt, ENTER)?["slot"], 121);
    action(&mut rt, ESCAPE)?;
    assert_eq!(action(&mut rt, F1)?["slot"], 121);
    assert!(capture_background(&mut rt, ENTER)?.is_null());
    assert_eq!(pc(&rt), first);
    let old = storage.read(&data)?;
    assert_eq!(action(&mut rt, KEY_L)?["slot"], 1);
    assert_eq!(action(&mut rt, PAGE_UP)?["slot"], 109);
    action(&mut rt, ESCAPE)?;
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    let next = pc(&rt);
    assert_ne!(first, next);
    assert_eq!(action(&mut rt, KEY_S)?["location"][1], first);
    assert!(panel_action("slots", &mut rt, MOUSE_LEFT, [700, 756])?.is_null());
    assert_eq!(storage.read(&data)?, old);
    assert_eq!(action(&mut rt, F2)?["location"][1], first);
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: ENTER,
            ..Default::default()
        },
    )?;
    let until = Instant::now() + Duration::from_secs(15);
    loop {
        let state = rt.inspect();
        let slots = &state["sessions"][0]["native"]["slots"];
        if slots.is_null() {
            break;
        }
        ensure!(
            slots["error"].is_null() && Instant::now() < until,
            "quick load failed {slots}"
        );
        rt.tick(1, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(pc(&rt), first);
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    assert_eq!(pc(&rt), next);
    assert_eq!(action(&mut rt, F1)?["state"], "preview");
    assert!(capture_background(&mut rt, ENTER)?.is_null());
    let new = storage.read(&data)?;
    let position = crysirror_luca::save::StoryData::parse(&game, &cx, &new)?.location();
    assert_eq!(position.pc, next.as_u64().unwrap() as usize);
    assert_eq!(action(&mut rt, F1)?["location"][1], next);
    storage.write_atomic(&info, b"external")?;
    let stale = capture_background(&mut rt, ENTER)?;
    assert!(
        stale["error"]
            .as_str()
            .is_some_and(|s| s.contains("changed since preview")),
        "{stale}"
    );
    action(&mut rt, ESCAPE)?;
    assert_eq!(action(&mut rt, F1)?["state"], "invalid");
    assert_eq!(action(&mut rt, ENTER)?["state"], "invalid");
    assert_eq!(storage.read(&info)?, b"external");
    assert_eq!(storage.read(&data)?, new);
    assert_eq!(pc(&rt), next);
    Ok(())
}

#[test]
fn write_voiced_spread_retains_both_caption_offsets_and_requires_fresh_input() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    // Empty CZ0 controls at the native PARTS sizes, with no game art.
    let names = ["load_bg", "load_blank", "broken_data", "load_blank_ov"].map(String::from);
    let mut parts = common::pak(300, &names, &[]).0.to_vec();
    for (i, (width, height)) in [(1920u16, 1080u16), (372, 212), (372, 212), (372, 212)]
        .into_iter()
        .enumerate()
    {
        let start = parts.len();
        parts.extend([b'C', b'Z', b'0', 0, 28, 0, 0, 0]);
        parts.extend(width.to_le_bytes());
        parts.extend(height.to_le_bytes());
        parts.push(32);
        parts.resize(start + 28 + usize::from(width) * usize::from(height) * 4, 0);
        let size = parts.len() - start;
        parts[44 + i * 8..48 + i * 8].copy_from_slice(&((start / 4) as u32).to_le_bytes());
        parts[48 + i * 8..52 + i * 8].copy_from_slice(&(size as u32).to_le_bytes());
    }
    let temp = tempfile::tempdir()?;
    let mut rt = message_fixture_with_scene(&temp, true, Some(parts), &[])?;
    restore_font(&mut rt)?;
    let client = ClientId(1);
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    wait_for_message(&mut rt)?;
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    let pc = rt.inspect()["sessions"][0]["native"]["pc"]
        .as_u64()
        .unwrap() as usize;
    rt.set_canvas_image_presenter(true);
    let action = |rt: &mut Runtime, key| panel_action("slots", rt, key, [0, 0]);
    action(&mut rt, KEY_L)?;
    // Cancel before the blend ends. No image job or slot may appear later.
    rt.host.submit_engine(client, 1, br#"{"layers":[{"op":"transition","transition":{"effect":{"kind":"crossfade"},"duration_ms":300}}]}"#)?;
    rt.tick(1, press(KEY_S))?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["slots"]["loading"],
        true
    );
    assert!(action(&mut rt, ESCAPE)?.is_null());
    rt.tick(400, InputFrame::default())?;
    rt.prepare_canvas_images(|_, _| anyhow::bail!("cancelled capture was submitted"))?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
    assert_eq!(action(&mut rt, KEY_L)?["state"], "empty");
    rt.tick(1, press(KEY_S))?;
    rt.prepare_canvas_images(|request, _| {
        assert!(request.layers.iter().all(|l| l.order < [8, 0]));
        Ok(Some(std::sync::Arc::new(
            crysirror_core::service::MemoryAssetReader(vec![255; 1920 * 1080 * 4].into()),
        )))
    })?;
    let saved = action(&mut rt, 0)?;
    ensure!(saved["state"] == "preview", "{saved}");
    let storage = rt.host.storage(client)?;
    let read = |name: &str| storage.read(&VfsPath::new(Mount::Save, name)?);
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?;
    let story = crysirror_luca::save::StoryData::parse(&game, &cx, &read("data001.dat")?)?;
    assert_eq!(
        story
            .current()
            .captions
            .iter()
            .map(|v| v.offset)
            .collect::<Vec<_>>(),
        [20, pc + 8]
    );
    assert!(story.backlog().is_empty());
    assert_eq!(story.rollback().len(), 1);
    assert_eq!(story.rollback()[0].location.pc, 8);
    assert!(story.rollback()[0].captions.is_empty());
    let raw = crysirror_resource::luca_lzw::file(&read("data001.dat")?[17..], 8 << 20)?;
    assert_eq!(raw[128..131], [0, 0, 1]);
    assert_eq!(raw[297], 11);
    let info = crysirror_luca::save::SlotInfo::parse(&read("data001.info")?)?;
    assert_eq!(info.localized(Language::SimplifiedChinese).1, "甲\n乙");
    action(&mut rt, ESCAPE)?;
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    rt.tick(1, press(PAGE_UP))?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["review_voices"],
        serde_json::json!([1, 2])
    );
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn split_wait_live_pose_saves_and_reloads_in_another_language() -> Result<()> {
    use buttons::*;
    use crysirror_core::{
        native_restore::OriginalRestoreStatus,
        path::{Mount, VfsPath},
    };
    use crysirror_luca::{save::StoryData, script::Record};
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let temp = tempfile::tempdir()?;
    let client = ClientId(1);
    let mut rt = boot(&root, temp.path(), Language::SimplifiedChinese)?;
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let state = rt.inspect();
        let native = &state["sessions"][0]["native"];
        ensure!(
            Instant::now() < deadline && !rt.vm_sessions_halted(),
            "split wait timeout"
        );
        let held = native["input"] == true;
        if held && native["chapter"] == 2 && native["pc"] == 46590 {
            break;
        }
        rt.tick(40, press(if held { ENTER } else { 0 }))?;
        std::thread::sleep(Duration::from_millis(1));
    }
    let storage = rt.host.storage(client)?;
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?;
    let code = game.chapter(2, &cx)?;
    let start = Record::at(&code, 46376)?;
    let line = start.dialogue()?.unwrap();
    let offset = start.pc + 8 + 2 * (start.flags & 3).count_ones() as usize;
    let check = |rt: &Runtime, lang| {
        let layer = rt.host.engine.layers.get(client, 0x4c55_0101).unwrap();
        assert!(
            matches!(&layer.paint, crysirror_scene::layer::Paint::Text{text,..} if text==line.localized(lang))
        );
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], 46590);
    };
    check(&rt, Language::SimplifiedChinese);
    // The target layer is present while DRAW is still blending.
    assert!(rt.host.engine.layers.transition().is_some());
    let actor = |rt: &Runtime| {
        let layer = rt.host.engine.layers.get(client, 0x4c55_001e).unwrap();
        let crysirror_scene::layer::Paint::Image { asset, .. } = &layer.paint else {
            panic!("expected actor")
        };
        let image = rt.assets.surface(client, asset).unwrap();
        (layer.rect, layer.transform.clone(), image.rgba.clone())
    };
    let pose = actor(&rt);
    save_after_transition(&mut rt, 1)?;
    let dat = storage.read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
    let story = StoryData::parse(&game, &cx, &dat)?;
    assert_eq!(story.location().pc, 46590);
    assert_eq!(story.current().captions.len(), 1);
    assert_eq!(story.current().captions[0].offset, offset);
    let (_, row) = story
        .current()
        .images()
        .iter()
        .find(|(address, _)| *address == [3, 0])
        .context("missing saved actor")?;
    assert_eq!(u16::from_le_bytes([row[76], row[77]]), 0x286f);
    drop(rt);
    let mut rt = boot(&root, temp.path(), Language::English)?;
    wait_for_message(&mut rt)?;
    let (ticket, status) = poll_restore(&mut rt, dat.to_vec())?;
    assert_eq!(status, OriginalRestoreStatus::Ready);
    rt.commit_original_save_restore(client, ticket)?;
    rt.release_original_save_restore(client, ticket)?;
    check(&rt, Language::English);
    assert!(rt.host.audio_playing(client, 0)?);
    let restored = actor(&rt);
    assert_eq!(pose.0, restored.0);
    assert_eq!(pose.1, restored.1);
    assert!(pose.2 == restored.2, "restored pose pixels changed");
    for _ in 0..20 {
        rt.tick(500, InputFrame::default())?;
    }
    assert!(!rt.host.audio_playing(client, 0)?);
    check(&rt, Language::English);
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    assert_ne!(rt.inspect()["sessions"][0]["native"]["pc"], 46590);
    replay_history(&mut rt, &[line.voice], false)?;
    // The visible line comes from the voiced start, but the held
    // instruction is the empty finish after the actor changed pose.
    review_key(&mut rt, PAGE_UP)?;
    review_key(&mut rt, KEY_V)?;
    jump_review(&mut rt, true)?;
    check(&rt, Language::English);
    assert!(rt.host.audio_playing(client, 0)?);
    let rewound = actor(&rt);
    assert_eq!(pose.0, rewound.0);
    assert_eq!(pose.1, rewound.1);
    assert!(pose.2 == rewound.2, "rewinding changed the pose pixels");
    Ok(())
}

#[test]
fn split_wait_rejects_unrelated_captions_and_imports_one_history_voice() -> Result<()> {
    use crysirror_core::native_restore::OriginalRestoreStatus;
    use crysirror_luca::save::ChapterIdentity;
    fn message(code: &mut Vec<u8>, letter: u8, voice: u8, control: u8, value: u8) -> usize {
        let pc = code.len();
        code.extend([0, 0, 0x24, 0, voice, 0]);
        for _ in 0..3 {
            if letter == 0 {
                code.extend([0, 0]);
            } else {
                code.extend([1, 0, letter, 0, 0, 0]);
            }
        }
        code.extend([control, value, 0, 0, 0]);
        code[pc] = (code.len() - pc) as u8;
        code.push(0);
        pc
    }
    let temp = tempfile::tempdir()?;
    drop(message_fixture(&temp, true)?);
    let root = temp.path().join("game");
    let mut code = vec![4, 0, 0x1a, 0, 4, 0, 0x1b, 0, 4, 0, 0x18, 0];
    let initial = message(&mut code, b'A', 0, 11, 1);
    let split = message(&mut code, b'B', 1, 5, 2);
    // The intervening image update has no target in this isolated
    // scene. Running it during restoration would be an error.
    code.extend([
        6, 0, 0x48, 0, 20, 0, 8, 0, 0x38, 0, 3, 0, 1, 0, 6, 0, 0x4a, 0, 18, 0,
    ]);
    let finish = message(&mut code, 0, 0, 11, 2);
    let next = message(&mut code, b'C', 0, 11, 3);
    code.extend([4, 0, 0x6d, 0, 4, 0, 0x19, 0]);
    let identity = ChapterIdentity { build: 0, tag: 0 };
    let client = ClientId(1);
    let save = |refs: &[usize]| saved_wait(1, finish, identity, &[], 0, refs);
    let boot_code = |code: Vec<u8>| -> Result<Runtime> {
        std::fs::write(root.join("files/SCRIPT.PAK"), system::script(code)?.0)?;
        let mut rt = boot(
            &root,
            &temp.path().join("state"),
            Language::SimplifiedChinese,
        )?;
        restore_font(&mut rt)?;
        wait_for_message(&mut rt)?;
        Ok(rt)
    };
    for (at, byte) in [
        (finish + 13, 3),
        (split + 4, 0),
        (finish + 4, 2),
        (finish - 6 + 2, 0x19),
    ] {
        let mut malformed = code.clone();
        malformed[at] = byte;
        let mut rt = boot_code(malformed)?;
        let (ticket, status) = poll_restore(&mut rt, save(&[split + 8]))?;
        assert!(
            matches!(status, OriginalRestoreStatus::Failed(_)),
            "{status:?}"
        );
        rt.release_original_save_restore(client, ticket)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], initial);
    }
    let mut rt = boot_code(code)?;
    for refs in [
        &[][..],
        &[initial + 8],
        &[split + 8, finish + 6],
        &[finish + 6],
    ] {
        let (ticket, status) = poll_restore(&mut rt, save(refs))?;
        assert!(
            matches!(status, OriginalRestoreStatus::Failed(_)),
            "{status:?}"
        );
        rt.release_original_save_restore(client, ticket)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], initial);
    }
    let (ticket, status) = poll_restore(&mut rt, save(&[split + 8]))?;
    assert_eq!(status, OriginalRestoreStatus::Ready);
    rt.commit_original_save_restore(client, ticket)?;
    rt.release_original_save_restore(client, ticket)?;
    assert!(rt.host.audio_playing(client, 0)?);
    rt.tick(400, InputFrame::default())?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], finish);
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], next);
    replay_history(&mut rt, &[1], false)?;
    let mut disk = wait_frame(1, next, identity, &[], 0, &[next + 8]);
    disk.extend([0, 0, 0, 0, 1, 0]);
    disk.extend(wait_frame(1, finish, identity, &[], 0, &[split + 8]));
    let (ticket, status) = poll_restore(&mut rt, system::container(disk))?;
    assert_eq!(status, OriginalRestoreStatus::Ready);
    rt.commit_original_save_restore(client, ticket)?;
    rt.release_original_save_restore(client, ticket)?;
    replay_history(&mut rt, &[1], false)
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn split_wait_pairs_bind_the_original_text_and_voice_in_every_chapter() -> Result<()> {
    use crysirror_core::{
        native_restore::OriginalRestoreStatus,
        path::{Mount, VfsPath},
    };
    use crysirror_luca::{save::ChapterIdentity, script::Record};
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let temp = tempfile::tempdir()?;
    let mut rt = boot(&root, temp.path(), Language::Japanese)?;
    wait_for_message(&mut rt)?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?;
    let mut count = 0;
    for chapter in crysirror_luca::CHAPTERS {
        let code = game.chapter(chapter, &cx)?;
        let identity = ChapterIdentity::read(&game, &cx, chapter)?;
        let mut pc = 0;
        let mut caption = None;
        while pc < code.len() {
            let op = Record::at(&code, pc)?;
            pc = op.next;
            if op.opcode != 0x24 {
                continue;
            }
            let row = op.dialogue()?.unwrap();
            if row.control == 5 {
                assert!(caption.is_none());
                let offset = op.pc + 8 + 2 * (op.flags & 3).count_ones() as usize;
                caption = Some((offset, row));
                continue;
            }
            let Some((offset, prior)) = caption.take() else {
                continue;
            };
            assert_eq!(row.value, prior.value);
            // Use generated static frames to isolate the wait binding.
            // A saved zoom or quake would require additional scene data.
            let bytes = saved_wait(chapter as u16, op.pc, identity, &[], 0, &[offset]);
            let (ticket, status) = poll_restore(&mut rt, bytes)?;
            assert_eq!(
                status,
                OriginalRestoreStatus::Ready,
                "chapter {chapter} PC {}",
                op.pc
            );
            rt.commit_original_save_restore(client, ticket)?;
            rt.release_original_save_restore(client, ticket)?;
            let layer = rt.host.engine.layers.get(client, 0x4c55_0101).unwrap();
            assert!(
                matches!(&layer.paint,crysirror_scene::layer::Paint::Text{text,..}
                if text==prior.localized(Language::Japanese))
            );
            assert!(rt.host.audio_playing(client, 0)?);
            let state = rt.inspect();
            let native = &state["sessions"][0]["native"];
            assert_eq!(native["pc"], op.pc);
            assert_eq!(native["input"], true);
            count += 1;
        }
        assert!(caption.is_none());
    }
    assert_eq!(count, 17);
    Ok(())
}

fn save_after_transition(rt: &mut Runtime, slot: u8) -> Result<()> {
    use buttons::*;
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    rt.set_canvas_image_presenter(true);
    panel_action("slots", rt, KEY_L, [0, 0])?;
    assert!((1..=12).contains(&slot));
    for _ in 0..(slot - 1) / 4 {
        panel_action("slots", rt, DOWN, [0, 0])?;
    }
    for _ in 0..(slot - 1) % 4 {
        panel_action("slots", rt, RIGHT, [0, 0])?;
    }
    assert_eq!(rt.inspect()["sessions"][0]["native"]["slots"]["slot"], slot);
    rt.tick(1, press(KEY_S))?;
    let pending = rt.inspect()["sessions"][0]["native"]["slots"].clone();
    ensure!(pending["loading"] == true, "LUCA capture: {pending}");
    let mut captured = false;
    for _ in 0..90 {
        rt.tick(40, press(RIGHT))?;
        let blending = rt.host.engine.layers.transition().is_some();
        let zooming = rt
            .host
            .engine
            .layers
            .get(ClientId(1), 0x4c55_0500)
            .is_some();
        rt.prepare_canvas_images(|request, _| {
            assert!(!blending && !zooming);
            captured = true;
            assert!(request.layers.iter().all(|l| l.order < [8, 0]));
            Ok(Some(std::sync::Arc::new(
                crysirror_core::service::MemoryAssetReader(vec![255; 1920 * 1080 * 4].into()),
            )))
        })?;
        if captured {
            break;
        }
    }
    ensure!(
        captured,
        "capture failed: {}",
        rt.inspect()["sessions"][0]["native"]["slots"]
    );
    let saved = panel_action("slots", rt, 0, [0, 0])?;
    ensure!(
        saved["state"] == "preview" && saved["slot"] == slot,
        "LUCA save: {saved}"
    );

    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn split_motion_finishes_before_saving_the_held_message() -> Result<()> {
    use crysirror_core::{
        native_restore::OriginalRestoreStatus,
        path::{Mount, VfsPath},
    };
    use crysirror_luca::{
        save::{ChapterIdentity, StoryData},
        script::Record,
    };
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    // Seed a static background and actor at the previous wait, then
    // execute the installed zoom (chapter 2) and shake (chapter 6).
    for (chapter, previous, actor, caption, finish) in [
        (2, 120284, 0x2714, 120478, 120652),
        (6, 73342, 0x289f, 73674, 73778),
    ] {
        let temp = tempfile::tempdir()?;
        let client = ClientId(1);
        let mut rt = boot(&root, temp.path(), Language::SimplifiedChinese)?;
        wait_for_message(&mut rt)?;
        let storage = rt.host.storage(client)?;
        let cx = crysirror_resource::DecodeContext::new(client);
        let game = crysirror_luca::Harmonia::open(
            storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
            storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
            &cx,
        )?;
        let mut frame = wait_frame(
            chapter as u16,
            previous,
            ChapterIdentity::read(&game, &cx, chapter)?,
            &[7, actor],
            0,
            &[],
        );
        frame[290 + 142] = 3;
        frame.extend([0; 6]);
        let (ticket, status) = poll_restore(&mut rt, system::container(frame))?;
        assert_eq!(status, OriginalRestoreStatus::Ready);
        rt.commit_original_save_restore(client, ticket)?;
        rt.release_original_save_restore(client, ticket)?;
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(&mut rt)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], finish);
        assert!(rt.host.engine.layers.get(client, 0x4c55_0500).is_some());
        save_after_transition(&mut rt, 1)?;
        let dat = storage.read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
        let story = StoryData::parse(&game, &cx, &dat)?;
        assert!(story.current().planes().is_empty());
        assert_eq!(story.location().pc, finish);
        assert!(
            story
                .current()
                .images()
                .iter()
                .all(|(address, _)| *address != [4, 0])
        );
        let (ticket, status) = poll_restore(&mut rt, dat.to_vec())?;
        assert_eq!(status, OriginalRestoreStatus::Ready);
        rt.commit_original_save_restore(client, ticket)?;
        rt.release_original_save_restore(client, ticket)?;
        assert!(rt.host.engine.layers.get(client, 0x4c55_0500).is_none());
        let line = Record::at(&game.chapter(chapter, &cx)?, caption)?
            .dialogue()?
            .unwrap();
        let layer = rt.host.engine.layers.get(client, 0x4c55_0101).unwrap();
        assert!(
            matches!(&layer.paint,crysirror_scene::layer::Paint::Text{text,..}
        if text==line.localized(Language::SimplifiedChinese))
        );
        assert!(rt.host.audio_playing(client, 0)?);
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn screen_planes_survive_consecutive_saves_then_release_on_init() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    use crysirror_scene::layer::{Blend, Paint};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    // The previous wait has a solid background. Let the installed
    // scenario create, move, tint and remove all three screens.
    let identity = ChapterIdentity::read(&game, &cx, 7)?;
    install_wait(&mut rt, saved_wait(7, 51332, identity, &[32], 0, &[]))?;
    let advance = |rt: &mut Runtime, pc: usize| -> Result<()> {
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(rt)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
        Ok(())
    };
    let snapshot = |rt: &Runtime| {
        let mut state = Vec::new();
        let mut surfaces = Vec::new();
        for slot in 0..84 {
            let Some(layer) = rt.host.engine.layers.get(client, 0x4c55_0000 + slot) else {
                continue;
            };
            if slot == 60 {
                // At PC 51768 CUSTOMMOVE sets reset=1. The finished
                // flash has no native row even while its host layer exists.
                assert_eq!(layer.blend, Blend::Add);
                assert_eq!(layer.opacity, 0);
                assert!(matches!(
                    layer.paint,
                    Paint::Solid {
                        color: [255, 255, 255, 255]
                    }
                ));
                continue;
            }
            let mut layer = layer.clone();
            let mut capture = |name: &mut String| {
                let surface = rt.assets.surface(client, name).unwrap();
                surfaces.push(surface.rgba.clone());
                name.clear();
            };
            if let Paint::Image { asset, .. } = &mut layer.paint {
                capture(asset);
            }
            if let Some(program) = layer.filter.as_mut().and_then(|f| f.program.as_mut()) {
                for asset in &mut program.images {
                    capture(asset);
                }
            }
            state.push(serde_json::to_value(layer).unwrap());
        }
        (state, surfaces)
    };
    for (slot, pc) in [(1, 51594), (2, 51910), (3, 52176), (4, 52344)] {
        advance(&mut rt, pc)?;
        save_after_transition(&mut rt, slot)?;
        let bytes = storage.read(&VfsPath::new(Mount::Save, &format!("data{slot:03}.dat"))?)?;
        let story = StoryData::parse(&game, &cx, &bytes)?;
        assert_eq!(story.current().planes().len(), usize::from(slot.min(3)));
        assert_eq!(story.location().pc, pc);
        assert_eq!(
            rt.host.engine.layers.get(client, 0x4c55_003c).is_some(),
            slot == 2
        );
        assert!(
            story
                .current()
                .images()
                .iter()
                .all(|(key, _)| *key != [6, 0])
        );
        let before = snapshot(&rt);
        install_wait(&mut rt, bytes.to_vec())?;
        assert!(rt.host.engine.layers.get(client, 0x4c55_003c).is_none());
        let after = snapshot(&rt);
        assert_eq!(before.0, after.0);
        assert!(
            before.1 == after.1,
            "image or tone lookup pixels changed at {pc}"
        );
        if slot >= 3 {
            let actor = rt.host.engine.layers.get(client, 0x4c55_001e).unwrap();
            assert_eq!(actor.parent, Some(0x4c55_0053));
            let program = actor.filter.as_ref().unwrap().program.as_ref().unwrap();
            assert_eq!(program.images.len(), 1);
            assert_eq!(program.params[3], (64f32 / 255.).to_bits());
        }
    }
    advance(&mut rt, 52592)?;
    for id in 0x4c55_0051..=0x4c55_0053 {
        assert!(rt.host.engine.layers.get(client, id).is_none());
    }
    Ok(())
}

#[test]
fn screen_planes_validate_before_publication_and_preserve_the_live_scene() -> Result<()> {
    use crysirror_core::native_restore::OriginalRestoreStatus;
    let temp = tempfile::tempdir()?;
    let client = ClientId(1);
    let mut rt = message_fixture(&temp, true)?;
    restore_font(&mut rt)?;
    wait_for_message(&mut rt)?;
    let identity = crysirror_luca::save::ChapterIdentity { build: 0, tag: 0 };
    let mut row = [0u8; 96];
    row[36..38].copy_from_slice(&(-50i16).to_le_bytes());
    row[38..40].copy_from_slice(&50i16.to_le_bytes());
    row[50] = 255;
    row[60..68].copy_from_slice(&[75, 0, 0, 0, 150, 0, 56, 4]);
    row[68..76].copy_from_slice(&[0, 0, 128, 63, 0, 0, 128, 63]);
    row[88] = 16;
    row[91] = 60;
    let slot = |index: u8, row: [u8; 96], picture: Option<(usize, u8)>| {
        let mut frame = wait_frame(1, 12, identity, &[65001], 0, &[20]);
        if let Some((offset, byte)) = picture {
            frame[292 + offset] = byte;
        }
        frame[286] = 1;
        frame.splice(288..288, std::iter::once(index).chain(row));
        system::resize_frame(&mut frame);
        frame.extend([0; 6]);
        system::container(frame)
    };
    let mut invalid = vec![
        slot(0, row, None),
        slot(4, row, None),
        slot(1, row, Some((94, 1))),
        slot(1, row, Some((98, 1))),
        slot(1, row, Some((101, 5))),
        slot(1, row, Some((113, 0x7c))), // infinite red gain
        slot(1, row, Some((115, 0x7e))), // NaN green gain
        slot(1, row, Some((117, 0xbc))), // negative blue gain
        slot(1, row, Some((119, 0x7e))), // NaN saturation
        slot(1, row, Some((121, 0xfc))), // infinite contrast
        slot(1, row, Some((136, 8))),    // unknown display flag
        slot(1, row, Some((134, 64))),
        slot(1, row, Some((137, 255))),
    ];
    for (index, value) in [(4, 1), (64, 0), (67, 5), (88, 0)] {
        let mut bad = row;
        bad[index] = value;
        invalid.push(slot(1, bad, None));
    }
    let mut orphan = wait_frame(1, 12, identity, &[7], 0, &[20]);
    orphan[292 + 123] = 1;
    orphan.extend([0; 6]);
    invalid.push(system::container(orphan));
    let first_sequence = invalid.len();
    for (base, slot, plane, offset) in [
        (25142, 0, 1, 0),
        (25172, 1, 0, 0),
        (25203, 1, 1, 0),
        (25172, 1, 1, 112),
        (25172, 1, 1, 125),
        (25218, 1, 0, 137),
        (25233, 1, 0, 94),
    ] {
        let mut frame = wait_frame(1, 12, identity, &[base], 0, &[20]);
        frame[291] = slot;
        frame[292 + 123] = plane;
        if offset != 0 {
            frame[292 + offset] = 1;
        }
        frame.extend([0; 6]);
        invalid.push(system::container(frame));
    }
    let before = rt.inspect()["sessions"][0]["native"].clone();
    for (i, dat) in invalid.into_iter().enumerate() {
        let (ticket, status) = poll_restore(&mut rt, dat)?;
        let OriginalRestoreStatus::Failed(error) = status else {
            anyhow::bail!("accepted invalid scene {i}: {status:?}");
        };
        if i >= first_sequence {
            assert!(
                error
                    .to_string()
                    .contains("unsupported saved LUCA sequence"),
                "{error}"
            );
        }
        rt.release_original_save_restore(client, ticket)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"], before);
        assert!(rt.host.engine.layers.get(client, 0x4c55_0051).is_none());
        assert!(rt.host.audio_playing(client, 0)?);
    }
    let (ticket, status) = poll_restore(&mut rt, slot(1, row, None))?;
    assert_eq!(status, OriginalRestoreStatus::Ready);
    rt.commit_original_save_restore(client, ticket)?;
    rt.release_original_save_restore(client, ticket)?;
    let plane = rt.host.engine.layers.get(client, 0x4c55_0051).unwrap();
    assert_eq!(plane.rect, [-75., 75., 1920., 1080.]);
    assert_eq!(plane.clip, Some([75., 0., 150., 1080.]));
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn screen_planes_local_color_and_letterbox_preserve_their_appearance() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    for (chapter, previous, pc, id) in [
        (3, 122378, 122734, 0x4c55_0600),
        (7, 1598, 1872, 0x4c55_0000),
        (8, 2014, 2536, 0x4c55_0009),
    ] {
        let (_temp, mut rt, game, cx) = installed_scene()?;
        let client = ClientId(1);
        let storage = rt.host.storage(client)?;
        let identity = ChapterIdentity::read(&game, &cx, chapter)?;
        install_wait(
            &mut rt,
            saved_wait(chapter as u16, previous, identity, &[32], 0, &[]),
        )?;
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(&mut rt)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
        save_after_transition(&mut rt, 1)?;
        let layer = rt.host.engine.layers.get(client, id).unwrap().clone();
        if chapter != 8 {
            assert!(layer.filter.is_some());
        }
        let dat = storage.read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
        let story = StoryData::parse(&game, &cx, &dat)?;
        if chapter == 3 {
            assert_eq!(story.current().planes()[0].0, 0);
            assert_eq!(story.current().planes()[0].1[94], 255);
        } else if chapter == 7 {
            assert_eq!(story.current().images()[0].1[72..76], [255, 255, 255, 128]);
        } else {
            assert_eq!(layer.rect, [0., 900., 1920., 180.]);
            for slot in [8, 9] {
                let (_, row) = story
                    .current()
                    .images()
                    .iter()
                    .find(|(key, _)| *key == [0, slot])
                    .unwrap();
                assert_eq!(row[94..102], [0, 0, 0, 0, 128, 7, 180, 0]);
                assert_eq!(
                    f32::from_le_bytes(row[60..64].try_into()?),
                    if slot == 8 { 0. } else { 600. }
                );
            }
        }
        install_wait(&mut rt, dat.to_vec())?;
        let restored = rt.host.engine.layers.get(client, id).unwrap();
        assert_eq!(restored.filter, layer.filter);
        assert_eq!(restored.rect, layer.rect);
        if chapter == 8 {
            assert_eq!(
                serde_json::to_value(restored)?,
                serde_json::to_value(&layer)?
            );
            assert_eq!(
                rt.host.engine.layers.get(client, id - 1).unwrap().rect,
                [0., 0., 1920., 180.]
            );
        }
    }
    Ok(())
}

type InstalledScene = (
    tempfile::TempDir,
    Runtime,
    crysirror_luca::Harmonia,
    crysirror_resource::DecodeContext,
);
fn installed_scene() -> Result<InstalledScene> {
    installed_scene_mode(false)
}

fn installed_scene_mode(title: bool) -> Result<InstalledScene> {
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let client = ClientId(1);
    let mut rt = if title {
        title_game(&temp, Language::SimplifiedChinese)?
    } else {
        let root = std::path::PathBuf::from(
            std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
        );
        let mut rt = boot(&root, temp.path(), Language::SimplifiedChinese)?;
        wait_for_message(&mut rt)?;
        rt
    };
    let storage = rt.host.storage(client)?;
    let cx = crysirror_resource::DecodeContext::new(client);
    let game = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?;
    Ok((temp, rt, game, cx))
}

fn install_wait(rt: &mut Runtime, bytes: Vec<u8>) -> Result<()> {
    use crysirror_core::native_restore::OriginalRestoreStatus;
    let client = ClientId(1);
    let (ticket, status) = poll_restore(rt, bytes)?;
    assert_eq!(status, OriginalRestoreStatus::Ready);
    rt.commit_original_save_restore(client, ticket)?;
    rt.release_original_save_restore(client, ticket)?;
    Ok(())
}

#[test]
#[ignore = "needs CRYSIRROR_TEST_HARMONIA_FHD"]
fn installed_voices_restore_the_signed_clip_levels_against_unscaled_pcm() -> Result<()> {
    use crysirror_core::{
        path::{Mount, VfsPath},
        service::{AudioParameters, AudioRequest, EncodedAudio},
    };
    use crysirror_luca::{save::ChapterIdentity, script::Record};
    use crysirror_resource::{ArchiveFormat, luca_pak::LucaPak, read_all};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let storage = rt.host.storage(cx.client)?;
    let bank = LucaPak.open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/voice/VOICE.PAK")?)?,
        &cx,
    )?;
    // All 21 nonzero FHD adjustments, plus a neighboring unadjusted clip.
    let mut checked = std::collections::BTreeSet::new();
    for chapter in [3, 4, 9] {
        let code = game.chapter(chapter, &cx)?;
        let identity = ChapterIdentity::read(&game, &cx, chapter)?;
        let mut pc = 0;
        while pc < code.len() {
            let op = Record::at(&code, pc)?;
            pc = op.next;
            if op.opcode != 0x24 {
                continue;
            }
            let line = op.dialogue()?.unwrap();
            let id = u32::from(line.voice);
            let steps = match id {
                340 => -14,
                2009 => -6,
                1016 | 1018..=1023 | 1027 | 1029 | 1035 => 2,
                1017 => 0,
                1024..=1026 | 1028 | 1031 | 1033 | 1034 => -10,
                1030 => 6,
                1032 => 4,
                _ => continue,
            };
            let at = op.pc + 8 + 2 * (op.flags & 3).count_ones() as usize;
            let mut wait = op.pc;
            if line.control == 5 {
                loop {
                    let end = Record::at(&code, pc)?;
                    pc = end.next;
                    if end.opcode == 0x24 {
                        wait = end.pc;
                        break;
                    }
                }
            }
            install_wait(
                &mut rt,
                saved_wait(chapter as u16, wait, identity, &[], 0, &[at]),
            )?;
            // Play the same encoded bytes at unity decode gain on a muted
            // reference channel. Source meters precede the output mute.
            let bytes = read_all(&*bank.open(id, &cx)?, 16 << 20)?;
            rt.host.submit_audio(
                cx.client,
                AudioRequest::Play {
                    channel: 28,
                    source: EncodedAudio {
                        bytes: bytes.into(),
                        frame_limit: None,
                    },
                    intro: None,
                    parameters: AudioParameters {
                        gain: 0.,
                        ..Default::default()
                    },
                },
            )?;
            let level = bank.entry_metadata(id)["luca_link"]
                .as_u64()
                .context("VOICE level")?;
            let expected =
                (level as f64 * 10f64.powf(f64::from(steps) / 80.)).round() as f32 / 32767.;
            for _ in 0..100 {
                rt.tick(20, InputFrame::default())?;
                let peak = |channel| {
                    rt.host
                        .audio_info(cx.client, channel)
                        .unwrap()
                        .unwrap()
                        .source_peak
                };
                let raw = peak(28);
                if raw > 0.01 {
                    let ratio = peak(0) / raw;
                    ensure!(
                        (ratio - expected).abs() < 0.0001,
                        "voice {id} ratio {ratio}, expected {expected}"
                    );
                    checked.insert(id);
                    break;
                }
            }
            ensure!(checked.contains(&id), "no reference audio for voice {id}");
        }
    }
    assert_eq!(checked.len(), 22);
    Ok(())
}

fn enter_picture_task(
    rt: &mut Runtime,
    game: &crysirror_luca::Harmonia,
    cx: &crysirror_resource::DecodeContext,
    chapter: u8,
    pc: usize,
    target: usize,
) -> Result<Vec<u8>> {
    let before = saved_wait(
        chapter.into(),
        pc,
        crysirror_luca::save::ChapterIdentity::read(game, cx, chapter.into())?,
        &[32],
        0,
        &[],
    );
    install_wait(rt, before.clone())?;
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], target);
    Ok(before)
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn saved_custom_moves_keep_the_base_anchor_across_repeated_loads() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = cx.client;
    let storage = rt.host.storage(client)?;
    // Seed the actor updated by IMAGEUPDATE immediately after mode 3.
    let mut frame = wait_frame(
        6,
        59648,
        ChapterIdentity::read(&game, &cx, 6)?,
        &[7, 0x293f],
        0,
        &[],
    );
    frame[290 + 142] = 3;
    frame.extend([0; 6]);
    install_wait(&mut rt, system::container(frame))?;
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], 59812);
    for (slot, address, mode, id, x, y) in [
        (1, [3, 1], 3, 25038u16, 0f32, -440f32),
        (3, [0, 0], 2, 31, -160., -100.),
    ] {
        if mode == 2 {
            enter_picture_task(&mut rt, &game, &cx, 9, 62552, 63008)?;
            // The vertical displacement continues after the pan settles.
            for _ in 0..16 {
                rt.tick(1000, InputFrame::default())?;
            }
        }
        let layer_id = 0x4c55_0000 + u32::from(address[0]) * 10 + u32::from(address[1]);
        let mut first = None;
        for number in [slot, slot + 1] {
            save_after_transition(&mut rt, number)?;
            let bytes =
                storage.read(&VfsPath::new(Mount::Save, &format!("data{number:03}.dat"))?)?;
            let story = StoryData::parse(&game, &cx, &bytes)?;
            let row = &story
                .current()
                .images()
                .iter()
                .find(|(key, _)| *key == address)
                .context("missing drift owner")?
                .1;
            assert_eq!(row[76..78], id.to_le_bytes());
            assert_eq!(row[84..92], [mode, 0, 0, 0, 0, 0, 0, 0]);
            assert_eq!(row[48..52], x.to_le_bytes());
            assert_eq!(row[60..64], y.to_le_bytes());
            assert_eq!(*first.get_or_insert(*row), *row);
            install_wait(&mut rt, bytes.to_vec())?;
            let base = rt
                .host
                .engine
                .layers
                .get(client, layer_id)
                .context("restored drift")?
                .rect;
            let mut moved = false;
            for _ in 0..10 {
                rt.tick(100, InputFrame::default())?;
                let layer = rt
                    .host
                    .engine
                    .layers
                    .get(client, layer_id)
                    .context("running drift")?;
                if mode == 2 {
                    assert_eq!(layer.rect, base);
                    assert_eq!(layer.transform.scale_x, 1.5);
                    let offset = layer
                        .transform
                        .pose_offset
                        .as_ref()
                        .context("vertical offset")?
                        .translation;
                    assert_eq!(offset[0], 0.);
                    assert!((-2.0..=1.).contains(&offset[1]));
                    moved |= offset[1] != 0.;
                } else {
                    assert_eq!(layer.opacity, 128);
                    for i in 0..2 {
                        assert!((layer.rect[i] - base[i]).abs() <= 1.61);
                    }
                    moved |= layer.rect != base;
                }
            }
            assert!(moved);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn soft_filter_restores_both_children_on_the_original_scaled_background() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::StoryData;
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = cx.client;
    let storage = rt.host.storage(client)?;
    for (slot, chapter, prior, pc) in [(1, 8, 110914, 111122), (2, 9, 2264, 2548)] {
        let start = enter_picture_task(&mut rt, &game, &cx, chapter, prior, pc)?;
        // Both scripts issue a 2100-tick pan. A manual thumbnail waits for it.
        for _ in 0..37 {
            rt.tick(1000, InputFrame::default())?;
        }
        save_after_transition(&mut rt, slot)?;
        let bytes = storage.read(&VfsPath::new(Mount::Save, &format!("data{slot:03}.dat"))?)?;
        let story = StoryData::parse(&game, &cx, &bytes)?;
        let task = story.current().task_bytes();
        assert_eq!(&task[2..6], &[0, 0, 2, 0]);
        assert_eq!(&task[27..33], &[0, 0, 254, 255, 0, 0]);
        let row = &story
            .current()
            .images()
            .iter()
            .find(|(k, _)| *k == [0, 0])
            .context("filter owner")?
            .1;
        assert_eq!(row[76..78], 2u16.to_le_bytes());
        assert_eq!(row[48..52], 320f32.to_le_bytes());
        let bg = |rt: &Runtime| -> Result<_> {
            let layer = rt
                .host
                .engine
                .layers
                .get(client, 0x4c55_0000)
                .context("filter background")?;
            assert_eq!([layer.transform.scale_x, layer.transform.scale_y], [2., 2.]);
            for (id, x) in [(0x4c55_0670, -0.25), (0x4c55_0671, 0.25)] {
                let child = rt
                    .host
                    .engine
                    .layers
                    .get(client, id)
                    .context("filter pass")?;
                assert_eq!(child.rect, [x, 0., layer.rect[2], layer.rect[3]]);
                assert_eq!(child.parent, Some(layer.id));
                assert_eq!(child.opacity, 100);
                assert_eq!(
                    serde_json::to_value(&child.paint)?,
                    serde_json::to_value(&layer.paint)?
                );
            }
            let crysirror_scene::layer::Paint::Image { asset, .. } = &layer.paint else {
                anyhow::bail!("expected filter texture")
            };
            assert!(rt.assets.surface(client, asset).is_some());
            Ok((layer.rect, asset.clone()))
        };
        let old = bg(&rt)?;
        install_wait(&mut rt, bytes.to_vec())?;
        let restored = bg(&rt)?;
        assert_eq!(old.0, restored.0);
        assert!(rt.assets.surface(client, &old.1).is_none());
        install_wait(&mut rt, start)?;
        assert!(rt.assets.surface(client, &restored.1).is_none());
        for id in [0x4c55_0670, 0x4c55_0671] {
            assert!(rt.host.engine.layers.get(client, id).is_none());
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn horror_flash_restores_its_clock_and_thunder_and_retires_mid_pulse() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::StoryData;
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = cx.client;
    let storage = rt.host.storage(client)?;
    let start = enter_picture_task(&mut rt, &game, &cx, 5, 142236, 142544)?;
    let flash = |rt: &Runtime| {
        rt.host
            .engine
            .layers
            .get(client, 0x4c55_0601)
            .map(|l| l.opacity)
    };
    save_after_transition(&mut rt, 1)?;
    let bytes = storage.read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
    let story = StoryData::parse(&game, &cx, &bytes)?;
    let task = story.current().task_bytes();
    assert_eq!(&task[2..6], &[0, 2, 0, 0]);
    assert_eq!(&task[14..20], &[5, 0, 254, 255, 0, 0]);
    assert!(
        story
            .current()
            .images()
            .iter()
            .any(|(k, row)| *k == [5, 0] && row[76..78] == 25251u16.to_le_bytes())
    );
    install_wait(&mut rt, bytes.to_vec())?;
    let pulse = |rt: &mut Runtime| -> Result<()> {
        rt.tick(1, InputFrame::default())?;
        for dt in [1000, 1000, 1000, 999] {
            rt.tick(dt, InputFrame::default())?;
        }
        assert_eq!(flash(rt), None);
        rt.tick(1, InputFrame::default())?;
        ensure!(
            matches!(flash(rt), Some(64..=254)),
            "missing restored flash"
        );
        Ok(())
    };
    pulse(&mut rt)?;
    rt.tick(400, InputFrame::default())?;
    assert!(flash(&rt).is_none());
    for _ in 0..200 {
        if rt.host.audio_playing(client, 9)? {
            break;
        }
        rt.tick(1, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    let gain = rt
        .host
        .audio_info(client, 9)?
        .context("missing thunder")?
        .gain_target;
    assert!(gain > 1.);
    save_after_transition(&mut rt, 2)?;
    let second = storage.read(&VfsPath::new(Mount::Save, "data002.dat")?)?;
    let story = StoryData::parse(&game, &cx, &second)?;
    let thunder = &story.current().audio.effects[7];
    assert_eq!(thunder.id, 200050);
    assert!((thunder.gain - gain).abs() < 0.001);
    install_wait(&mut rt, second.to_vec())?;
    assert!(rt.host.audio_playing(client, 9)?);
    pulse(&mut rt)?;
    // A bad candidate must not retire an already visible pulse. The
    // supplied owner has the right address but the wrong texture.
    let mut bad = wait_frame(
        5,
        142236,
        crysirror_luca::save::ChapterIdentity::read(&game, &cx, 5)?,
        &[32],
        0,
        &[],
    );
    bad[290] = 5;
    bad.truncate(bad.len() - 3);
    bad.extend(task);
    system::resize_frame(&mut bad);
    bad.extend([0; 6]);
    let visible = flash(&rt);
    let (ticket, status) = poll_restore(&mut rt, system::container(bad))?;
    let crysirror_core::native_restore::OriginalRestoreStatus::Failed(reason) = status else {
        anyhow::bail!("accepted invalid lightning owner: {status:?}");
    };
    assert!(
        reason.to_string().contains("picture task owner"),
        "{reason}"
    );
    rt.release_original_save_restore(client, ticket)?;
    assert_eq!(flash(&rt), visible);
    install_wait(&mut rt, start)?;
    assert!(flash(&rt).is_none());
    assert!(!rt.host.audio_playing(client, 9)?);
    for _ in 0..140 {
        rt.tick(100, InputFrame::default())?;
        assert!(flash(&rt).is_none());
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn sandstorm_saves_the_script_attachment_and_rebuilds_all_tiles() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let start = saved_wait(
        2,
        10428,
        ChapterIdentity::read(&game, &cx, 2)?,
        &[32],
        0,
        &[],
    );
    install_wait(&mut rt, start.clone())?;
    let advance = |rt: &mut Runtime| -> Result<()> {
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(rt)
    };
    advance(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], 10786);
    let tiles = |rt: &Runtime| -> Result<std::collections::BTreeSet<String>> {
        let mut paths = std::collections::BTreeSet::new();
        for i in 0..22 {
            let layer = rt
                .host
                .engine
                .layers
                .get(client, 0x4c55_0200 + i)
                .context("missing storm tile")?;
            assert_eq!(layer.parent, Some(0x4c55_0002));
            let crysirror_scene::layer::Paint::Image { asset, .. } = &layer.paint else {
                anyhow::bail!("missing storm texture")
            };
            assert!(rt.assets.surface(client, asset).is_some());
            paths.insert(asset.clone());
        }
        assert_eq!(paths.len(), 7);
        Ok(paths)
    };
    let old = tiles(&rt)?;
    for slot in 1..=2 {
        save_after_transition(&mut rt, slot)?;
        let data = storage.read(&VfsPath::new(Mount::Save, &format!("data{slot:03}.dat"))?)?;
        let story = StoryData::parse(&game, &cx, &data)?;
        let tasks = story.current().task_bytes();
        assert_eq!(tasks.len(), 35);
        assert_eq!(
            &tasks[..14],
            &[6, 0, 32, 0, 0, 0, 0, 0, 0, 2, 254, 255, 0, 0]
        );
        assert!(
            story
                .current()
                .images()
                .iter()
                .any(|(key, row)| *key == [0, 2] && row[76..78] == 65005u16.to_le_bytes())
        );
        if slot == 2 {
            assert_eq!(story.backlog()[0].location.pc, 10786);
            assert_eq!(story.backlog()[0].task_bytes(), tasks);
        }
        install_wait(&mut rt, data.to_vec())?;
        let paths = tiles(&rt)?;
        assert!(
            old.iter()
                .all(|path| rt.assets.surface(client, path).is_none())
        );
        let first = |rt: &Runtime| rt.host.engine.layers.get(client, 0x4c55_0200).unwrap().rect[0];
        let x = first(&rt);
        rt.tick(1000, InputFrame::default())?;
        assert!((first(&rt) - x - 53.25).abs() < 0.1);
        if slot == 1 {
            advance(&mut rt)?;
            assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], 10914);
        } else {
            install_wait(&mut rt, start.clone())?;
            assert!((0..22).all(|i| rt.host.engine.layers.get(client, 0x4c55_0200 + i).is_none()));
            assert!(
                paths
                    .iter()
                    .all(|path| rt.assets.surface(client, path).is_none())
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn noise_slots_restore_the_density_motion_and_base_geometry() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let before = |chapter, pc| -> Result<_> {
        Ok(saved_wait(
            chapter as u16,
            pc,
            ChapterIdentity::read(&game, &cx, chapter)?,
            &[32],
            0,
            &[],
        ))
    };
    let advance = |rt: &mut Runtime| -> Result<()> {
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(rt)
    };
    let count = |rt: &Runtime| {
        (0x4c55_0640..0x4c55_0668)
            .filter(|id| rt.host.engine.layers.get(client, *id).is_some())
            .count()
    };
    let mut first = None;
    for (slot, pc, mode, children, target) in [
        (1, 7494, 1, 25, 4f32),
        (2, 8094, 2, 30, 4.),
        (3, 9640, 4, 40, 4.),
        (4, 15016, 10, 5, 2.),
    ] {
        if slot == 1 {
            install_wait(&mut rt, before(7, 7168)?)?;
        } else if slot == 4 {
            install_wait(&mut rt, before(8, 14662)?)?;
        }
        for _ in 0..14 {
            advance(&mut rt)?;
            if rt.inspect()["sessions"][0]["native"]["pc"] == pc {
                break;
            }
        }
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
        assert_eq!(count(&rt), children);
        rt.tick(320, InputFrame::default())?;
        save_after_transition(&mut rt, slot)?;
        let bytes = storage.read(&VfsPath::new(Mount::Save, &format!("data{slot:03}.dat"))?)?;
        let story = StoryData::parse(&game, &cx, &bytes)?;
        let task = story.current().task_bytes();
        assert_eq!(&task[..6], &[6, 0, 0, 32, 0, 0]);
        let parent = if mode == 10 { 3 } else { 2 };
        assert_eq!(&task[20..27], &[0, parent, 254, 255, 1, 0, mode]);
        let rows = story.current().images();
        let bg = &rows.iter().find(|(k, _)| *k == [0, 0]).unwrap().1;
        assert_eq!(&bg[4..8], &target.to_le_bytes());
        assert_eq!(&bg[8..12], &[1, 0, 9, 0]);
        let overlay = rows.iter().find(|(k, _)| *k == [0, 1]).map(|(_, row)| row);
        // INIT at chapter 7 PC 8890 removes the jittering overlay.
        assert_eq!(overlay.is_none(), slot == 3);
        if let Some(row) = overlay {
            assert_eq!(row[60..64], [0; 4]);
        }
        if slot == 1 {
            first = Some((*bg, *overlay.unwrap()));
        } else if slot < 4 {
            let (base, over) = first.as_ref().unwrap();
            assert_eq!(base, bg);
            if slot == 2 {
                assert_eq!(Some(over), overlay);
            }
        }
        install_wait(&mut rt, bytes.to_vec())?;
        assert_eq!(count(&rt), children);
        assert_eq!(
            rt.host
                .engine
                .layers
                .get(client, 0x4c55_0640)
                .unwrap()
                .parent,
            Some(0x4c55_0000 + u32::from(parent))
        );
        let y = |rt: &Runtime| rt.host.engine.layers.get(client, 0x4c55_0000).unwrap().rect[1];
        let start = y(&rt);
        rt.tick(100, InputFrame::default())?;
        assert_eq!(y(&rt) - start, target);
    }
    install_wait(&mut rt, before(7, 7168)?)?;
    assert_eq!(count(&rt), 0);
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn opacity_cycle_resumes_after_saving_a_settled_pan() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = ClientId(1);
    let start = saved_wait(
        6,
        67432,
        ChapterIdentity::read(&game, &cx, 6)?,
        &[32],
        0,
        &[],
    );
    install_wait(&mut rt, start)?;
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], 67654);
    for _ in 0..14 {
        rt.tick(1000, InputFrame::default())?;
    }
    save_after_transition(&mut rt, 1)?;
    let bytes = rt
        .host
        .storage(client)?
        .read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
    let story = StoryData::parse(&game, &cx, &bytes)?;
    let row = &story
        .current()
        .images()
        .iter()
        .find(|(k, _)| *k == [5, 0])
        .context("opacity cycle")?
        .1;
    assert_eq!(row[8..12], [8, 0, 120, 0]);
    assert_eq!(row[16..20], 64f32.to_le_bytes());
    assert_eq!(row[122], 0);
    install_wait(&mut rt, bytes.to_vec())?;
    for expected in [0, 32, 64, 32, 0] {
        let layer = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_0032)
            .context("opacity layer")?;
        assert_eq!(layer.opacity, expected);
        rt.tick(500, InputFrame::default())?;
    }
    Ok(())
}

fn sequence_frame(rt: &Runtime) -> Result<(String, serde_json::Value)> {
    use crysirror_scene::layer::Paint;
    let client = ClientId(1);
    let layer = rt
        .host
        .engine
        .layers
        .get(client, 0x4c55_0001)
        .context("sequence")?;
    ensure!(layer.parent.is_none(), "sequence must not be a clip child");
    let path = match &layer.paint {
        Paint::Image { asset, .. } => asset,
        _ => {
            &layer
                .filter
                .as_ref()
                .and_then(|f| f.mask.as_ref())
                .context("sequence mask")?
                .asset
        }
    };
    ensure!(
        rt.assets.surface(client, path).is_some(),
        "missing sequence texture"
    );
    Ok((path.clone(), serde_json::to_value(layer)?))
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn rain_sequences_rebuild_from_the_native_base_and_release_between_slots() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let initial = saved_wait(
        4,
        8000,
        ChapterIdentity::read(&game, &cx, 4)?,
        &[32],
        0,
        &[],
    );
    install_wait(&mut rt, initial.clone())?;
    let advance = |rt: &mut Runtime| -> Result<()> {
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(rt)
    };
    let mut previous: Option<String> = None;
    // Continue through the first change of rain intensity from a real
    // slot. For the remaining stretches start at their preceding wait.
    let mut waits = 0;
    for (slot, chapter, previous_pc, pc, base, steps) in [
        (1, 4, 0, 8414, 25172, 1),
        (2, 4, 0, 12182, 25142, 21),
        (3, 4, 0, 16672, 25142, 23),
        (4, 4, 17700, 18322, 25142, 4),
        (5, 5, 31630, 32334, 25172, 3),
        (6, 5, 35772, 36106, 25172, 1),
        (7, 5, 49714, 50056, 25172, 2),
        (8, 5, 54754, 55506, 25142, 4),
        (9, 5, 61804, 62654, 25172, 6),
        (10, 5, 138210, 140404, 25172, 10),
    ] {
        if previous_pc != 0 {
            install_wait(
                &mut rt,
                saved_wait(
                    chapter as u16,
                    previous_pc,
                    ChapterIdentity::read(&game, &cx, chapter)?,
                    &[32],
                    0,
                    &[],
                ),
            )?;
        }
        for _ in 0..steps {
            advance(&mut rt)?;
            assert!(rt.host.engine.layers.get(client, 0x4c55_0001).is_some());
            waits += 1;
        }
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
        if let Some(path) = previous.take()
            && slot != 3
        {
            assert!(
                rt.assets.surface(client, &path).is_none(),
                "prior rain still published"
            );
        }
        if slot == 2 {
            // Cancel the outstanding request while the story still owns
            // the paired shake. The previous slot must not replace this wait.
            let preview = panel_action("slots", &mut rt, buttons::KEY_L, [0, 0])?;
            assert_eq!(preview["state"], "preview");
            rt.tick(
                1,
                InputFrame {
                    buttons_pressed: buttons::KEY_R,
                    ..Default::default()
                },
            )?;
            assert_eq!(
                rt.inspect()["sessions"][0]["native"]["slots"]["loading"],
                true
            );
            rt.tick(
                1,
                InputFrame {
                    buttons_pressed: buttons::ESCAPE,
                    ..Default::default()
                },
            )?;
            let vm = rt.inspect()["sessions"][0]["native"].clone();
            assert!(vm["slots"].is_null());
            assert_eq!(vm["pc"], pc);
        }
        save_after_transition(&mut rt, slot)?;
        let before = sequence_frame(&rt)?.0;
        let dat = storage.read(&VfsPath::new(Mount::Save, &format!("data{slot:03}.dat"))?)?;
        let story = StoryData::parse(&game, &cx, &dat)?;
        assert!(story.current().planes().is_empty());
        if slot == 2 {
            assert!(story.backlog().iter().any(|frame| {
                frame.location.pc == 8414
                    && frame.images().iter().any(|(key, row)| {
                        *key == [0, 1] && u16::from_le_bytes([row[76], row[77]]) == 25172
                    })
            }));
        }
        let (_, row) = story
            .current()
            .images()
            .iter()
            .find(|(key, _)| *key == [0, 1])
            .context("rain row")?;
        assert_eq!(u16::from_le_bytes([row[76], row[77]]), base);
        assert_eq!(row[123], 1);
        install_wait(&mut rt, dat.to_vec())?;
        assert!(rt.assets.surface(client, &before).is_none());
        let first = sequence_frame(&rt)?;
        if slot == 1 {
            let (ticket, status) = poll_restore(&mut rt, dat.to_vec())?;
            assert_eq!(
                status,
                crysirror_core::native_restore::OriginalRestoreStatus::Ready
            );
            assert_eq!(sequence_frame(&rt)?, first);
            rt.cancel_original_save_restore(client, ticket)?;
            rt.release_original_save_restore(client, ticket)?;
            assert_eq!(sequence_frame(&rt)?, first);
        }
        rt.tick(33, InputFrame::default())?;
        assert_eq!(sequence_frame(&rt)?, first);
        rt.tick(1, InputFrame::default())?;
        assert_ne!(sequence_frame(&rt)?, first);
        rt.tick(966, InputFrame::default())?;
        assert_eq!(sequence_frame(&rt)?, first);
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
        previous = Some(first.0);
    }
    assert_eq!(waits, 75);
    install_wait(&mut rt, initial)?;
    assert!(rt.host.engine.layers.get(client, 0x4c55_0001).is_none());
    assert!(rt.assets.surface(client, &previous.unwrap()).is_none());
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn one_shot_sequences_show_all_fifteen_frames_and_retire_before_input_resumes() -> Result<()> {
    use crysirror_luca::save::ChapterIdentity;
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = ClientId(1);
    let identity = ChapterIdentity::read(&game, &cx, 8)?;
    for (previous, next) in [(4080, 4350), (9078, 9350), (11444, 11840)] {
        install_wait(&mut rt, saved_wait(8, previous, identity, &[32], 0, &[]))?;
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        let until = Instant::now() + Duration::from_secs(25);
        while rt.host.engine.layers.get(client, 0x4c55_0001).is_none() {
            ensure!(Instant::now() < until, "missing sequence before {next}");
            rt.tick(16, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut frames = std::collections::BTreeSet::new();
        let mut paths = std::collections::BTreeSet::new();
        let mut elapsed = 0;
        for i in 0..15 {
            let start = (i * 100 + 2) / 3;
            if start > elapsed {
                rt.tick(start - elapsed, InputFrame::default())?;
            }
            let (path, frame) = sequence_frame(&rt)?;
            paths.insert(path);
            assert!(
                frames.insert(frame.to_string()),
                "repeated frame {i} before {next}"
            );
            elapsed = start;
        }
        rt.tick(499 - elapsed, InputFrame::default())?;
        assert!(frames.contains(&sequence_frame(&rt)?.1.to_string()));
        rt.tick(1, InputFrame::default())?;
        assert!(rt.host.engine.layers.get(client, 0x4c55_0001).is_none());
        for path in paths {
            assert!(
                rt.assets.surface(client, &path).is_none(),
                "sequence texture leaked"
            );
        }
        wait_for_message(&mut rt)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], next);
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn one_shot_sequence_ends_on_fast_forward_and_settles_before_slot_capture() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = ClientId(1);
    let identity = ChapterIdentity::read(&game, &cx, 8)?;
    let seed = saved_wait(8, 4080, identity, &[32], 0, &[]);
    for skip in [false, true] {
        install_wait(&mut rt, seed.clone())?;
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(&mut rt)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], 4350);
        let first = sequence_frame(&rt)?.0;
        if skip {
            rt.tick(
                16,
                InputFrame {
                    buttons_down: buttons::CTRL,
                    ..Default::default()
                },
            )?;
        } else {
            save_after_transition(&mut rt, 1)?;
            let dat = rt
                .host
                .storage(client)?
                .read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
            let story = StoryData::parse(&game, &cx, &dat)?;
            assert!(
                story
                    .current()
                    .images()
                    .iter()
                    .all(|(addr, _)| *addr != [0, 1])
            );
            assert_eq!(story.location().pc, 4350);
            install_wait(&mut rt, dat.to_vec())?;
        }
        assert!(rt.host.engine.layers.get(client, 0x4c55_0001).is_none());
        assert!(rt.assets.surface(client, &first).is_none());
        if skip {
            wait_for_message(&mut rt)?;
            assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], 4606);
            assert!(rt.host.engine.layers.transition().is_some());
        }
    }
    // The next MESSAGE overlaps a WIPE. Opening the browser suspends
    // stage polling, so loading must wait for and retire its rule image.
    let press = |key| InputFrame {
        buttons_pressed: key,
        ..Default::default()
    };
    rt.tick(1, press(buttons::KEY_L))?;
    let deadline = Instant::now() + Duration::from_secs(20);
    while rt.inspect()["sessions"][0]["native"]["slots"]["loading"] == true {
        ensure!(Instant::now() < deadline, "slot preview timeout");
        rt.tick(1, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    rt.tick(1, press(buttons::KEY_R))?;
    loop {
        let state = rt.inspect();
        let vm = &state["sessions"][0]["native"];
        if vm["slots"].is_null() {
            assert_eq!(vm["pc"], 4350);
            assert_eq!(vm["input"], true);
            break;
        }
        ensure!(
            vm["slots"]["error"].is_null() && Instant::now() < deadline,
            "load after WIPE failed: {vm}"
        );
        assert_eq!(vm["pc"], 4606);
        rt.tick(16, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(rt.host.engine.layers.transition().is_none());
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn native_two_frame_overlay_keeps_its_four_tick_interval_and_base_id() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let client = ClientId(1);
    // IMAGELOAD uses (4,0) for 25007. The split line normally fades it
    // out, so import a row that retains the overlay across the wait.
    let mut frame = wait_frame(
        2,
        120284,
        ChapterIdentity::read(&game, &cx, 2)?,
        &[32, 25007],
        0,
        &[],
    );
    frame[290 + 142] = 4;
    frame.extend([0; 6]);
    install_wait(&mut rt, system::container(frame))?;
    let image = |rt: &Runtime| {
        serde_json::to_value(rt.host.engine.layers.get(client, 0x4c55_0028).unwrap()).unwrap()
    };
    let first = image(&rt);
    rt.tick(66, InputFrame::default())?;
    assert_eq!(image(&rt), first);
    rt.tick(1, InputFrame::default())?;
    assert_ne!(image(&rt), first);
    rt.tick(67, InputFrame::default())?;
    assert_eq!(image(&rt), first);
    save_after_transition(&mut rt, 1)?;
    let dat = rt
        .host
        .storage(client)?
        .read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
    let story = StoryData::parse(&game, &cx, &dat)?;
    let (_, row) = story
        .current()
        .images()
        .iter()
        .find(|(addr, _)| *addr == [4, 0])
        .context("overlay row")?;
    assert_eq!(u16::from_le_bytes([row[76], row[77]]), 25007);
    assert_eq!(row[123], 0);
    Ok(())
}

fn title_game(temp: &tempfile::TempDir, language: Language) -> Result<Runtime> {
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let mut rt = boot_mode(&root, temp.path(), language, true)?;
    let title = panel_action("title", &mut rt, 0, [0, 0])?;
    assert_eq!(title["selected"], "Start");
    assert_eq!(rt.inspect()["sessions"][0]["native"]["input"], false);
    assert!(rt.host.audio_playing(ClientId(1), 1)?);
    Ok(rt)
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn title_localized_manual_navigation_gallery_and_exit_retire_every_page() -> Result<()> {
    use buttons::*;
    let client = ClientId(1);
    for lang in [
        Language::English,
        Language::SimplifiedChinese,
        Language::Japanese,
    ] {
        let temp = tempfile::tempdir()?;
        let mut rt = title_game(&temp, lang)?;
        let click = |rt: &mut Runtime, x, y| panel_action("title", rt, MOUSE_LEFT, [x, y]);
        let key = |rt: &mut Runtime, b| panel_action("title", rt, b, [0, 0]);
        assert_eq!(click(&mut rt, 779, 335)?["selected"], "Start");
        assert_eq!(key(&mut rt, DOWN)?["selected"], "Load");
        assert!(rt.host.audio_playing(client, 2)?);
        assert_eq!(click(&mut rt, 970, 540)?["page"], "Chapter");
        assert_eq!(key(&mut rt, ENTER)?["page"], "Chapter");
        assert_eq!(key(&mut rt, ESCAPE)?["selected"], "Chapter");
        assert_eq!(click(&mut rt, 970, 650)?["page"], "Options");
        key(&mut rt, RIGHT)?;
        key(&mut rt, LEFT)?;
        key(&mut rt, ESCAPE)?;
        assert_eq!(click(&mut rt, 970, 729)?["manual"], 1);
        panel_action("title", &mut rt, 0, [1310, 380])?;
        assert!(rt.host.engine.layers.get(client, 0x4c55_6005).is_some());
        assert_eq!(click(&mut rt, 1310, 380)?["manual"], 6);
        assert!(rt.host.engine.layers.get(client, 0x4c55_6005).is_none());
        for _ in 0..5 {
            key(&mut rt, PAGE_UP)?;
        }
        for page in 2..=15 {
            assert_eq!(key(&mut rt, PAGE_DOWN)?["manual"], page);
        }
        assert_eq!(key(&mut rt, WHEEL_DOWN)?["manual"], 15);
        assert_eq!(key(&mut rt, LEFT)?["manual"], 14);
        assert_eq!(key(&mut rt, ESCAPE)?["selected"], "Manual");
        assert_eq!(click(&mut rt, 970, 851)?["selected"], "Gallery");
        let album = album_action(&mut rt, ENTER, [0, 0])?;
        assert_eq!(album["unlocked"], 0);
        album_action(&mut rt, ESCAPE, [0, 0])?;
        assert_eq!(key(&mut rt, DOWN)?["selected"], "Music");
        assert_eq!(key(&mut rt, ENTER)?["page"], "Music");
        assert_eq!(key(&mut rt, ENTER)?["track"], 100006);
        key(&mut rt, ESCAPE)?;
        key(&mut rt, ESCAPE)?;
        click(&mut rt, 970, 939)?;
        assert!(rt.vm_sessions_halted());
        assert!(!rt.host.audio_playing(client, 1)?);
        assert!(rt.host.engine.layers.get(client, 0x4c55_6000).is_none());
        assert!(
            rt.host
                .storage(client)?
                .list(crysirror_core::path::Mount::Save, "")?
                .is_empty()
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn title_load_only_commits_story_over_menu_without_consuming_its_first_wait() -> Result<()> {
    use buttons::*;
    let (temp, mut story, _, _) = installed_scene()?;
    let pc = story.inspect()["sessions"][0]["native"]["pc"].clone();
    save_after_transition(&mut story, 1)?;
    drop(story);
    let mut rt = title_game(&temp, Language::SimplifiedChinese)?;
    let client = ClientId(1);
    let slots = |rt: &mut Runtime, key| panel_action("slots", rt, key, [0, 0]);
    assert_eq!(slots(&mut rt, KEY_L)?["state"], "preview");
    let before = rt.inspect()["sessions"][0]["native"].clone();
    let (ticket, status) = poll_restore(&mut rt, vec![0; 32])?;
    assert!(matches!(
        status,
        crysirror_core::native_restore::OriginalRestoreStatus::Failed(_)
    ));
    rt.release_original_save_restore(client, ticket)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"], before);
    assert!(rt.host.audio_playing(client, 1)?);
    assert!(rt.host.engine.layers.get(client, 0x4c55_6000).is_some());
    assert!(rt.host.engine.layers.get(client, 0x4c55_5000).is_some());
    assert_eq!(slots(&mut rt, RIGHT)?["state"], "empty");
    assert_eq!(slots(&mut rt, KEY_S)?["state"], "empty");
    slots(&mut rt, LEFT)?;
    rt.tick(
        16,
        InputFrame {
            buttons_pressed: ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    let vm = &rt.inspect()["sessions"][0]["native"];
    assert_eq!(vm["pc"], pc);
    assert!(vm["title"].is_null() && vm["slots"].is_null());
    for base in [0x4c55_5000, 0x4c55_6000] {
        assert!(rt.host.engine.layers.get(client, base).is_none());
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn title_progress_switches_layout_and_limits_music_and_chapter_replay() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_resource::{ArchiveFormat, DecodeContext, luca_pak::LucaPak};
    let temp = tempfile::tempdir()?;
    let client = ClientId(1);
    let storage = title_game(&temp, Language::English)?.host.storage(client)?;
    let scripts = LucaPak.open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        &DecodeContext::new(client),
    )?;
    let mut profile = system::data(scripts.entries().iter().map(|e| e.path.as_str()));
    profile[25] |= 8; // CLEAR[1]
    profile[26] |= 16; // READ_COMPLETE
    profile[297] |= 1; // First track
    storage.write_atomic(&VfsPath::new(Mount::Save, "data000.info")?, &system::info())?;
    storage.write_atomic(
        &VfsPath::new(Mount::Save, "data000.dat")?,
        &system::wrap(&profile[17..]),
    )?;
    let mut rt = title_game(&temp, Language::English)?;
    let key = |rt: &mut Runtime, b| panel_action("title", rt, b, [0, 0]);
    assert_eq!(key(&mut rt, 0)?["track"], 100002);
    assert_eq!(
        panel_action("title", &mut rt, MOUSE_LEFT, [542, 748])?["page"],
        "Extras"
    );
    let highlight = rt
        .host
        .engine
        .layers
        .get(client, 0x4c55_6005)
        .context("missing Extras focus")?;
    assert_eq!(highlight.uv, Some([1. / 3., 0.7, 2. / 3., 0.8]));
    assert!(rt.host.engine.layers.get(client, 0x4c55_6009).is_none());
    key(&mut rt, DOWN)?;
    key(&mut rt, ENTER)?;
    assert_eq!(key(&mut rt, ENTER)?["track"], 100001);
    key(&mut rt, RIGHT)?;
    assert_eq!(key(&mut rt, ENTER)?["track"], 100001);
    assert_eq!(key(&mut rt, ESCAPE)?["track"], 100002);
    key(&mut rt, ESCAPE)?;
    assert_eq!(
        panel_action("title", &mut rt, MOUSE_LEFT, [542, 550])?["page"],
        "Chapter"
    );
    assert_eq!(key(&mut rt, ENTER)?["page"], "Chapter");
    key(&mut rt, RIGHT)?;
    key(&mut rt, ENTER)?;
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["chapter"], 2);
    let menu = |rt: &mut Runtime, key| panel_action("system_menu", rt, key, [0, 0]);
    let first = rt.inspect()["sessions"][0]["native"]["pc"].clone();
    let cx = DecodeContext::new(client);
    let chapter = crysirror_luca::Harmonia::open(
        storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
        storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
        &cx,
    )?
    .chapter(2, &cx)?;
    // Each intermediate wait adds a line to the same spread. Only a
    // completed page enters the backlog on advance.
    for _ in 0..16 {
        let pc = rt.inspect()["sessions"][0]["native"]["pc"]
            .as_u64()
            .context("missing PC")? as usize;
        let finished = crysirror_luca::script::Record::at(&chapter, pc)?
            .dialogue()?
            .context("expected MESSAGE")?
            .control
            & 8
            != 0;
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(&mut rt)?;
        assert!(menu(&mut rt, KEY_M)?.is_null());
        assert_eq!(
            rt.inspect()["sessions"][0]["native"]["reviewing"],
            finished,
            "history after {pc}"
        );
        if finished {
            break;
        }
    }
    assert_ne!(rt.inspect()["sessions"][0]["native"]["pc"], first);
    assert_eq!(rt.inspect()["sessions"][0]["native"]["reviewing"], true);
    menu(&mut rt, ESCAPE)?;
    menu(&mut rt, ESCAPE)?;
    menu(&mut rt, RIGHT)?;
    menu(&mut rt, RIGHT)?;
    assert_eq!(menu(&mut rt, ENTER)?["page"], "Chapter");
    menu(&mut rt, RIGHT)?;
    assert_eq!(menu(&mut rt, ENTER)?["page"], "Confirm(Chapter(2))");
    assert_eq!(menu(&mut rt, ESCAPE)?["index"], 1);
    menu(&mut rt, ENTER)?;
    menu(&mut rt, RIGHT)?;
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    let vm = &rt.inspect()["sessions"][0]["native"];
    assert_eq!(vm["chapter"], 2);
    assert_eq!(vm["pc"], first);
    assert!(vm["system_menu"].is_null());
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn system_menu_holds_the_line_and_returns_to_a_clean_title() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let client = ClientId(1);
    let mut rt = title_game(&temp, Language::SimplifiedChinese)?;
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    let original = rt.inspect()["sessions"][0]["native"].clone();
    let pc = original["pc"].clone();
    let text = |r: &Runtime| {
        serde_json::to_value(r.host.engine.layers.get(client, 0x4c55_0101).unwrap()).unwrap()
    };
    let message = text(&rt);
    let key = |r: &mut Runtime, k| panel_action("system_menu", r, k, [0, 0]);
    let click = |r: &mut Runtime, x, y| panel_action("system_menu", r, MOUSE_LEFT, [x, y]);
    rt.tick(1, press(KEY_A))?;
    rt.tick(1, press(MOUSE_RIGHT))?;
    let vm = &rt.inspect()["sessions"][0]["native"];
    assert!(vm["system_menu"].is_null() && vm["auto"] == false && vm["input"] == true);
    assert_eq!(key(&mut rt, KEY_H)?["manual"], 1);
    assert_eq!(key(&mut rt, ESCAPE)?["selected"], "Manual");
    assert!(key(&mut rt, ESCAPE)?.is_null());
    assert_eq!(key(&mut rt, KEY_W)?["selected"], "Save");
    assert_eq!(rt.inspect()["sessions"][0]["native"]["input"], false);
    assert!(
        rt.host
            .engine
            .layers
            .get(client, 0x4c55_6001)
            .unwrap()
            .order[0]
            > 8
    );
    let header = rt
        .host
        .engine
        .layers
        .get(client, 0x4c55_600b)
        .context("missing LUCA menu header")?;
    assert_eq!(header.rect, [0., 0., 1920., 100.]);
    for id in [0x4c55_600d, 0x4c55_600e] {
        let [x, y, w, h] = rt
            .host
            .engine
            .layers
            .get(client, id)
            .context("missing LUCA menu text")?
            .rect;
        assert!(x >= 0. && y >= 0. && x + w <= 1920. && y + h <= 100.);
    }
    assert_eq!(key(&mut rt, RIGHT)?["selected"], "Load");
    assert_eq!(
        panel_action("slots", &mut rt, ENTER, [0, 0])?["state"],
        "empty"
    );
    assert_eq!(
        panel_action("slots", &mut rt, KEY_S, [0, 0])?["state"],
        "empty"
    );
    assert!(panel_action("slots", &mut rt, ESCAPE, [0, 0])?.is_null());
    assert_eq!(key(&mut rt, KEY_H)?["manual"], 1);
    assert_eq!(key(&mut rt, PAGE_DOWN)?["manual"], 2);
    assert_eq!(key(&mut rt, ESCAPE)?["selected"], "Manual");
    assert_eq!(click(&mut rt, 1250, 302)?["page"], "Options");
    key(&mut rt, RIGHT)?;
    assert_eq!(key(&mut rt, MOUSE_RIGHT)?["selected"], "Options");
    assert_eq!(click(&mut rt, 944, 300)?["page"], "Chapter");
    assert_eq!(key(&mut rt, ENTER)?["page"], "Chapter"); // locked
    key(&mut rt, ESCAPE)?;
    assert_eq!(click(&mut rt, 1252, 621)?["page"], "Confirm(Exit)");
    assert_eq!(key(&mut rt, ENTER)?["selected"], "Exit");
    assert!(key(&mut rt, ESCAPE)?.is_null());
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
    assert_eq!(text(&rt), message);
    assert!(rt.host.engine.layers.get(client, 0x4c55_6000).is_none());
    assert_eq!(key(&mut rt, MOUSE_RIGHT)?["selected"], "Save");
    assert_eq!(click(&mut rt, 1540, 310)?["page"], "Confirm(Title)");
    assert_eq!(key(&mut rt, ESCAPE)?["selected"], "Title");
    // Another writer claimed a system filename after boot. The failed
    // departure must undo only its own reservation and preserve the line.
    let storage = rt.host.storage(client)?;
    let info = VfsPath::new(Mount::Save, "data000.info")?;
    storage.write_atomic(&info, b"external")?;
    key(&mut rt, ENTER)?;
    key(&mut rt, RIGHT)?;
    let failed = key(&mut rt, ENTER)?;
    assert!(
        failed["failure"]
            .as_str()
            .context("expected conflict")?
            .contains("appeared")
    );
    assert_eq!(storage.read(&info)?, b"external");
    assert!(storage.metadata(Mount::Save, "data000.dat")?.is_none());
    assert_eq!(text(&rt), message);
    storage.remove(&info)?;
    key(&mut rt, RIGHT)?;
    rt.tick(1, press(ENTER))?;
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        rt.tick(10, InputFrame::default())?;
        let state = rt.inspect();
        let vm = &state["sessions"][0]["native"];
        ensure!(
            Instant::now() < until && vm["system_menu"]["failure"].is_null(),
            "return failed {vm}"
        );
        if vm["title"]["loading"] == false {
            assert_eq!(vm["pc"], 0);
            assert_eq!(vm["title"]["selected"], "Start");
            assert_eq!(vm["title"]["clear"], false);
            assert!(vm["system_menu"].is_null() && vm["jump_point"].is_null());
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(rt.host.engine.layers.get(client, 0x4c55_0101).is_none());
    assert!(rt.host.audio_playing(client, 1)?);
    let storage = rt.host.storage(client)?;
    assert!(
        !storage
            .read(&VfsPath::new(Mount::Save, "data000.dat")?)?
            .is_empty()
    );
    assert!(storage.metadata(Mount::Save, "data001.dat")?.is_none());
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
    assert_eq!(text(&rt), message);
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn options_change_live_audio_and_survive_restore_without_changing_native_gain() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::{
        save::{ChapterIdentity, StoryData},
        script::Record,
    };
    let (_temp, mut rt, game, cx) = installed_scene_mode(true)?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let code = game.chapter(2, &cx)?;
    // Voice 5 is followed by a silent line. Voice 1 below is followed by another clip.
    let pc = 28232;
    let op = Record::at(&code, pc)?;
    assert_eq!(op.dialogue()?.unwrap().voice, 5);
    assert_eq!(Record::at(&code, op.next)?.dialogue()?.unwrap().voice, 0);
    let at = pc + 8 + 2 * (op.flags & 3).count_ones() as usize;
    let bytes = saved_wait(2, pc, ChapterIdentity::read(&game, &cx, 2)?, &[7], 1, &[at]);
    let original = StoryData::parse(&game, &cx, &bytes)?;
    let options = |rt: &Runtime| rt.inspect()["sessions"][0]["native"]["options"].clone();
    let click = |rt: &mut Runtime, x, y| panel_action("title", rt, MOUSE_LEFT, [x, y]);
    let key = |rt: &mut Runtime, k| panel_action("title", rt, k, [0, 0]);
    let group = |rt: &Runtime, name: &str| rt.host.audio_mix_group(client, name).unwrap().unwrap();
    let peak = |rt: &mut Runtime| -> Result<f32> {
        rt.tick(40, InputFrame::default())?;
        rt.host.take_pcm_output();
        rt.tick(40, InputFrame::default())?;
        let samples = rt.host.take_pcm_output();
        assert!(!samples.is_empty());
        Ok(samples
            .into_iter()
            .flatten()
            .map(f32::abs)
            .fold(0., f32::max))
    };
    let defaults = options(&rt);
    assert_eq!(click(&mut rt, 970, 650)?["page"], "Options");
    key(&mut rt, RIGHT)?;
    click(&mut rt, 920, 716)?; // silence the menu cues
    rt.tick(300, InputFrame::default())?;
    assert!(peak(&mut rt)? > 0.);
    let position = rt.host.audio_info(client, 1)?.unwrap().transport_frames;
    click(&mut rt, 920, 473)?; // music only
    assert_eq!(peak(&mut rt)?, 0.);
    assert!(rt.host.audio_info(client, 1)?.unwrap().transport_frames > position);
    click(&mut rt, 1128, 392)?; // master
    click(&mut rt, 1128, 554)?; // effects
    click(&mut rt, 920, 635)?; // dialogue
    click(&mut rt, 1040, 797)?; // keep voice on advance
    let changed = options(&rt);
    assert_eq!(changed["levels"], serde_json::json!([8, 0, 8, 0, 0]));
    assert_eq!(changed["keep_voice"], true);
    assert_eq!(changed["auto_timing"]["base"], 5);
    assert_eq!(group(&rt, "luca.effects").effective_gain, 0.25);
    assert_eq!(key(&mut rt, KEY_W)?["reset"], false);
    key(&mut rt, ENTER)?;
    assert_eq!(options(&rt), changed);
    key(&mut rt, ESCAPE)?;
    install_wait(&mut rt, bytes.clone())?;
    assert_eq!(options(&rt), changed);
    assert_eq!(peak(&mut rt)?, 0.);
    assert!(rt.host.audio_playing(client, 0)? && rt.host.audio_playing(client, 1)?);
    save_after_transition(&mut rt, 1)?;
    let saved = StoryData::parse(
        &game,
        &cx,
        &storage.read(&VfsPath::new(Mount::Save, "data001.dat")?)?,
    )?;
    assert_eq!(saved.current().audio, original.current().audio);
    panel_action("slots", &mut rt, ESCAPE, [0, 0])?;
    let menu = |rt: &mut Runtime, key| panel_action("system_menu", rt, key, [0, 0]);
    menu(&mut rt, KEY_W)?;
    panel_action("system_menu", &mut rt, MOUSE_LEFT, [1250, 302])?;
    panel_action("system_menu", &mut rt, MOUSE_LEFT, [1336, 635])?;
    assert_eq!(group(&rt, "luca.dialogue").settings.gain, 1.);
    menu(&mut rt, ESCAPE)?;
    menu(&mut rt, ESCAPE)?;
    install_wait(&mut rt, bytes.clone())?;
    rt.tick(20, InputFrame::default())?;
    let elapsed = rt.host.audio_info(client, 0)?.unwrap().transport_frames;
    let advance = |rt: &mut Runtime, expected: usize| -> Result<()> {
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: ENTER,
                ..Default::default()
            },
        )?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while rt.inspect()["sessions"][0]["native"]["input"] != true {
            ensure!(Instant::now() < deadline, "next message timeout");
            rt.tick(1, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], expected);
        Ok(())
    };
    advance(&mut rt, op.next)?;
    assert!(
        rt.host
            .audio_info(client, 0)?
            .context("voice cut on advance")?
            .transport_frames
            > elapsed
    );
    let voiced = 26944;
    let first = Record::at(&code, voiced)?;
    assert_eq!(
        Record::at(&code, first.next)?.dialogue()?.unwrap().voice,
        1235
    );
    let caption = voiced + 8 + 2 * (first.flags & 3).count_ones() as usize;
    install_wait(
        &mut rt,
        saved_wait(
            2,
            voiced,
            ChapterIdentity::read(&game, &cx, 2)?,
            &[7],
            1,
            &[caption],
        ),
    )?;
    let old = rt.host.audio_info(client, 0)?.unwrap();
    advance(&mut rt, first.next)?;
    let new = rt
        .host
        .audio_info(client, 0)?
        .context("next voice missing")?;
    assert_ne!(new.source_frames, old.source_frames);
    menu(&mut rt, KEY_W)?;
    panel_action("system_menu", &mut rt, MOUSE_LEFT, [1250, 302])?;
    menu(&mut rt, KEY_W)?;
    assert_eq!(menu(&mut rt, RIGHT)?["reset"], true);
    menu(&mut rt, ENTER)?;
    assert_eq!(options(&rt), defaults);
    menu(&mut rt, ESCAPE)?;
    menu(&mut rt, ESCAPE)?;
    install_wait(&mut rt, bytes)?;
    advance(&mut rt, op.next)?;
    assert!(!rt.host.audio_playing(client, 0)?);
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn options_skip_uses_live_read_flags_and_stops_at_the_next_unread_message() -> Result<()> {
    use buttons::*;
    use crysirror_luca::{save::ChapterIdentity, script::Record};
    let (_temp, mut rt, game, cx) = installed_scene_mode(true)?;
    let code = game.chapter(2, &cx)?;
    let pc = 28232;
    let op = Record::at(&code, pc)?;
    let at = pc + 8 + 2 * (op.flags & 3).count_ones() as usize;
    let bytes = saved_wait(2, pc, ChapterIdentity::read(&game, &cx, 2)?, &[7], 1, &[at]);
    panel_action("title", &mut rt, MOUSE_LEFT, [970, 650])?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["options"]["skip_read_only"],
        true
    );
    panel_action("title", &mut rt, KEY_T, [0, 0])?;
    panel_action("title", &mut rt, MOUSE_LEFT, [1000, 385])?;
    panel_action("title", &mut rt, MOUSE_LEFT, [920, 464])?;
    panel_action("title", &mut rt, ESCAPE, [0, 0])?;
    let ink = |rt: &Runtime| -> Result<[u8; 4]> {
        let layer = rt
            .host
            .engine
            .layers
            .get(ClientId(1), 0x4c55_0101)
            .context("message")?;
        let crysirror_scene::layer::Paint::Text { color, .. } = &layer.paint else {
            anyhow::bail!("caption")
        };
        Ok(*color)
    };
    panel_action("title", &mut rt, ESCAPE, [0, 0])?;

    let hold = InputFrame {
        buttons_down: CTRL,
        ..Default::default()
    };
    let current = |rt: &Runtime| rt.inspect()["sessions"][0]["native"].clone();
    install_wait(&mut rt, bytes.clone())?;
    assert_eq!(ink(&rt)?, [255; 4]);
    rt.tick(1, InputFrame::default())?; // release the post-restore skip guard
    for _ in 0..3 {
        rt.tick(10, hold)?;
        assert_eq!(current(&rt)["pc"], pc);
        assert_eq!(current(&rt)["input"], true);
    }
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    assert_eq!(current(&rt)["pc"], op.next);

    // The same saved PC is now read, but the adjacent wait is still new.
    install_wait(&mut rt, bytes)?;
    assert_eq!(ink(&rt)?, [255, 255, 70, 255]);
    rt.tick(10, hold)?;
    assert_eq!(current(&rt)["pc"], pc); // held across restore
    rt.tick(1, InputFrame::default())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        rt.tick(10, hold)?;
        let state = current(&rt);
        if state["input"] == true {
            assert_eq!(state["pc"], op.next);
            assert_eq!(ink(&rt)?, [255; 4]);
            break;
        }
        ensure!(Instant::now() < deadline, "fast-forward timeout");
        std::thread::sleep(Duration::from_millis(1));
    }
    rt.tick(10, hold)?;
    assert_eq!(current(&rt)["input"], true);
    assert_eq!(current(&rt)["pc"], op.next);
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn options_skip_checks_opening_voice_before_publication_marks_it_read() -> Result<()> {
    use buttons::*;
    use crysirror_luca::script::Record;
    let client = ClientId(1);
    for read_only in [false, true] {
        let (_temp, mut rt, game, cx) = installed_scene_mode(true)?;
        let chapter = game.chapter(1, &cx)?;
        if !read_only {
            panel_action("title", &mut rt, MOUSE_LEFT, [970, 650])?;
            panel_action("title", &mut rt, MOUSE_LEFT, [1050, 878])?;
            panel_action("title", &mut rt, ESCAPE, [0, 0])?;
        }
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: MOUSE_LEFT,
                pointer_x: 970,
                pointer_y: 335,
                ..Default::default()
            },
        )?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let pc = |rt: &Runtime| {
            rt.inspect()["sessions"][0]["native"]["pc"]
                .as_u64()
                .map(|pc| pc as usize)
        };
        let end = loop {
            rt.tick(20, InputFrame::default())?;
            // The PC can reach LOG_END before the worker delivers it.
            if rt.host.audio_playing(client, 0)?
                && rt.inspect()["sessions"][0]["native"]["log_wait"] == true
                && let Some(at) = pc(&rt)
                && Record::at(&chapter, at)?.opcode == 0x2d
            {
                break at;
            }
            ensure!(Instant::now() < deadline, "opening LOG_END timeout");
            std::thread::sleep(Duration::from_millis(1));
        };
        rt.tick(
            1,
            InputFrame {
                buttons_down: CTRL,
                ..Default::default()
            },
        )?;
        assert_eq!(rt.host.audio_playing(client, 0)?, read_only);
        if read_only {
            assert_eq!(pc(&rt), Some(end));
            rt.tick(
                1,
                InputFrame {
                    buttons_pressed: ENTER,
                    ..Default::default()
                },
            )?;
            assert!(!rt.host.audio_playing(client, 0)?);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn options_speaker_samples_and_mixed_history_keep_their_own_levels() -> Result<()> {
    use buttons::*;
    use crysirror_luca::save::ChapterIdentity;
    let (_temp, mut rt, game, cx) = installed_scene_mode(true)?;
    let client = ClientId(1);
    let key = |rt: &mut Runtime, k| panel_action("title", rt, k, [0, 0]);
    let click = |rt: &mut Runtime, x, y| panel_action("title", rt, MOUSE_LEFT, [x, y]);
    click(&mut rt, 970, 650)?;
    assert_eq!(key(&mut rt, KEY_V)?["page"], "Speakers");
    let mut lengths = std::collections::BTreeSet::new();
    for (i, row) in [0, 1, 2, 3, 4, 4].into_iter().enumerate() {
        if i == 0 {
            key(&mut rt, SPACE)?;
        } else {
            click(&mut rt, 600, 269 + 118 * row)?;
        }
        let info = rt.host.audio_info(client, 27)?.context("missing preview")?;
        assert!(info.source_playing && lengths.insert(info.source_frames.unwrap()));
    }
    click(&mut rt, 920, 741)?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["options"]["speakers"],
        serde_json::json!([16, 16, 16, 16, 0])
    );
    assert_eq!(key(&mut rt, ESCAPE)?["page"], "Options");
    assert!(!rt.host.audio_playing(client, 27)?);
    assert_eq!(click(&mut rt, 1210, 135)?["page"], "Speakers");
    key(&mut rt, KEY_V)?;
    key(&mut rt, ESCAPE)?;

    // Chapter 02, a seven-voice spread. The son (Misc) and Madd alternate.
    let identity = ChapterIdentity::read(&game, &cx, 3)?;
    let offsets = [123620, 123752, 123902, 124140, 124422, 124642, 124900];
    install_wait(
        &mut rt,
        saved_wait(3, 123608, identity, &[], 0, &offsets[..1]),
    )?;
    let first = rt
        .host
        .audio_info(client, 0)?
        .context("missing first voice")?
        .source_frames
        .unwrap();
    rt.tick(60, InputFrame::default())?;
    rt.host.take_pcm_output();
    rt.tick(150, InputFrame::default())?;
    assert!(rt.host.take_pcm_output().iter().flatten().all(|v| *v == 0.));
    install_wait(&mut rt, saved_wait(3, 124888, identity, &[], 0, &offsets))?;
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    rt.tick(1, press(ENTER))?;
    wait_for_message(&mut rt)?;
    rt.tick(1, press(PAGE_UP))?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["review_voices"],
        serde_json::json!([1058, 346, 1059, 347, 1060, 348, 1061])
    );
    rt.tick(1, press(KEY_V))?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut silent = false;
    loop {
        ensure!(Instant::now() < deadline, "mixed history timeout");
        rt.tick(20, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
        if let Some(audio) = rt.host.audio_info(client, 0)?
            && audio.source_playing
        {
            if audio.position_frames < first {
                assert_eq!(audio.source_peak, 0.);
                silent |= audio.position_frames > first / 2;
            } else if audio.source_peak > 0.001 {
                break;
            }
        }
    }
    assert!(silent);
    rt.tick(1, press(ESCAPE))?;
    let menu = |rt: &mut Runtime, k| panel_action("system_menu", rt, k, [0, 0]);
    menu(&mut rt, KEY_W)?;
    panel_action("system_menu", &mut rt, MOUSE_LEFT, [1250, 302])?;
    assert_eq!(menu(&mut rt, KEY_V)?["page"], "Speakers");
    menu(&mut rt, SPACE)?;
    assert!(rt.host.audio_playing(client, 27)?);
    menu(&mut rt, KEY_W)?;
    menu(&mut rt, RIGHT)?;
    menu(&mut rt, ENTER)?;
    assert_eq!(
        rt.host
            .audio_mix_group(client, "luca.voice.misc")?
            .unwrap()
            .settings
            .gain,
        1.
    );
    menu(&mut rt, ESCAPE)?;
    assert!(!rt.host.audio_playing(client, 27)?);
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn options_persist_across_boot_and_reject_a_stale_write() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let boot = || title_game(&temp, Language::English);
    let mut rt = boot()?;
    let storage = rt.host.storage(ClientId(1))?;
    let path = VfsPath::new(Mount::Save, "config.dat")?;
    let other = VfsPath::new(Mount::Save, "config2.dat")?;
    storage.write_atomic(&other, b"unrelated")?;
    let options = |rt: &Runtime| rt.inspect()["sessions"][0]["native"]["options"].clone();
    let click = |rt: &mut Runtime, x, y| panel_action("title", rt, MOUSE_LEFT, [x, y]);
    let key = |rt: &mut Runtime, k| panel_action("title", rt, k, [0, 0]);
    let defaults = options(&rt);
    assert_eq!(defaults["levels"], serde_json::json!([13, 7, 5, 14, 6]));
    let gain = |rt: &Runtime, name: &str| {
        rt.host
            .audio_mix_group(ClientId(1), name)
            .unwrap()
            .unwrap()
            .settings
            .gain
    };
    assert_eq!(gain(&rt, "luca.music"), 7. / 32.);
    assert_eq!(gain(&rt, "luca.system"), 6. / 32.);
    assert_eq!(gain(&rt, "luca.effects"), 5. / 16.);
    assert_eq!(gain(&rt, "luca.master"), 13. / 16.);
    assert_eq!(gain(&rt, "luca.voice.shiona"), 14. / 16.);
    assert_eq!(gain(&rt, "luca.voice.rei"), 15. / 16.);
    assert_eq!(defaults["skip_read_only"], true);
    click(&mut rt, 970, 650)?;
    key(&mut rt, RIGHT)?;
    click(&mut rt, 1128, 473)?;
    click(&mut rt, 1040, 797)?;
    click(&mut rt, 1050, 878)?;
    key(&mut rt, KEY_V)?;
    click(&mut rt, 920, 741)?;
    key(&mut rt, ESCAPE)?;
    assert!(storage.metadata(Mount::Save, "config.dat")?.is_none());
    key(&mut rt, ESCAPE)?;
    let changed = options(&rt);
    assert_eq!(changed["speakers"][4], 0);
    assert_eq!(changed["levels"][1], 8);
    assert_eq!(gain(&rt, "luca.music"), 8. / 32.);
    assert_eq!(changed["auto_timing"]["base"], 5);
    assert_eq!(changed["skip_read_only"], false);
    assert_eq!(changed["keep_voice"], true);
    drop(rt);
    let mut data = storage.read(&path)?;
    assert_eq!(data.len(), 217);
    data.extend_from_slice(b"opaque tail");
    storage.write_atomic(&path, &data)?;
    let mut rt = boot()?;
    assert_eq!(options(&rt), changed);
    assert_eq!(
        rt.host
            .audio_mix_group(ClientId(1), "luca.music")?
            .unwrap()
            .settings
            .gain,
        8. / 32.
    );
    click(&mut rt, 970, 650)?;
    key(&mut rt, KEY_W)?;
    key(&mut rt, RIGHT)?;
    key(&mut rt, ENTER)?;
    key(&mut rt, ESCAPE)?;
    assert_eq!(options(&rt), defaults);
    assert!(storage.read(&path)?.ends_with(b"opaque tail"));
    drop(rt);
    let mut rt = boot()?;
    assert_eq!(options(&rt), defaults);
    click(&mut rt, 970, 650)?;
    key(&mut rt, RIGHT)?;
    storage.write_atomic(&path, &data)?;
    let notice = key(&mut rt, ESCAPE)?;
    assert!(
        notice["failure"]
            .as_str()
            .unwrap()
            .contains("config.dat changed")
    );
    let dismissed = key(&mut rt, ENTER)?;
    assert!(dismissed["failure"].is_null());
    assert_eq!(dismissed["page"], "Main");
    assert_eq!(key(&mut rt, ENTER)?["page"], "Options");
    assert_eq!(storage.read(&path)?, data);
    assert_eq!(storage.read(&other)?, b"unrelated");
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn black_local_tone_survives_the_chapter_five_flash_and_slot_reload() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::StoryData;
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let storage = rt.host.storage(cx.client)?;
    enter_picture_task(&mut rt, &game, &cx, 5, 141346, 141816)?;
    let program = |rt: &Runtime| -> Result<_> {
        rt.host
            .engine
            .layers
            .get(cx.client, 0x4c55_001e)
            .and_then(|layer| layer.filter.as_ref())
            .and_then(|filter| filter.program.clone())
            .context("missing local filter")
    };
    assert_eq!(program(&rt)?.images.len(), 1);
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    wait_for_message(&mut rt)?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], 142036);
    for _ in 0..4 {
        rt.tick(1000, InputFrame::default())?;
    }
    let black = program(&rt)?;
    assert!(black.images.is_empty());
    assert_eq!(&black.params[20..24], &[0, 0, 0, 1f32.to_bits()]);
    for slot in 1..=2 {
        save_after_transition(&mut rt, slot)?;
        let bytes = storage.read(&VfsPath::new(Mount::Save, &format!("data{slot:03}.dat"))?)?;
        let story = StoryData::parse(&game, &cx, &bytes)?;
        let row = &story
            .current()
            .images()
            .iter()
            .find(|(key, _)| *key == [3, 0])
            .context("missing character")?
            .1;
        assert_eq!(&row[112..120], &[0, 0, 0, 0, 0, 0, 0, 60]);
        assert_eq!(row[137], 10);
        install_wait(&mut rt, bytes.to_vec())?;
        assert_eq!(program(&rt)?, black);
    }
    for target in [142136, 142236, 142544] {
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(&mut rt)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], target);
        if target == 142544 {
            assert_eq!(program(&rt)?.images.len(), 1);
        } else {
            assert_eq!(program(&rt)?, black);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn saved_color_curve_and_overridden_strength_remain_independent() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::save::{ChapterIdentity, StoryData};
    let (_temp, mut rt, game, cx) = installed_scene()?;
    let storage = rt.host.storage(cx.client)?;
    let identity = ChapterIdentity::read(&game, &cx, 7)?;
    let mut frame = wait_frame(7, 51332, identity, &[32, 32], 0, &[]);
    let mut screen = [0u8; 96];
    screen[50] = 255;
    screen[64..68].copy_from_slice(&[128, 7, 56, 4]);
    screen[68..76].copy_from_slice(&[0, 0, 128, 63, 0, 0, 128, 63]);
    screen[88] = 16;
    screen[91] = 60;
    screen[94] = 64;
    frame[286] = 1;
    let row = &mut frame[292..432];
    row[72..76].copy_from_slice(&[192, 128, 48, 32]);
    row[123] = 1;
    row[125] = 192;
    row[137] = 11;
    // Without SEPIA, the packed color hides both the local table and
    // the base curve. The file still needs both for a later clear.
    let hidden_gain = [0, 56, 0, 60, 0, 64];
    let second = &mut frame[434..574];
    second[72..76].copy_from_slice(&[16, 32, 64, 128]);
    second[112..118].copy_from_slice(&hidden_gain);
    second[137] = 10;
    frame.splice(288..288, std::iter::once(1).chain(screen));
    system::resize_frame(&mut frame);
    frame.extend([0; 6]);
    install_wait(&mut rt, system::container(frame))?;
    for slot in 1..=2 {
        let layer = rt
            .host
            .engine
            .layers
            .get(cx.client, 0x4c55_0000)
            .context("missing child")?;
        let program = layer
            .filter
            .as_ref()
            .and_then(|f| f.program.as_ref())
            .context("missing combined filter")?;
        assert_eq!(program.images.len(), 1);
        assert_eq!(program.params[3], (64f32 / 255.).to_bits());
        assert_eq!(
            &program.params[16..20],
            &[192f32, 128., 48., 32.].map(|v| (v / 255.).to_bits())
        );
        let color_only = rt
            .host
            .engine
            .layers
            .get(cx.client, 0x4c55_000a)
            .and_then(|layer| layer.filter.as_ref())
            .context("missing COLORLEVEL")?;
        assert!(color_only.program.is_none());
        assert_eq!(color_only.color_rate, 128. / 255.);
        save_after_transition(&mut rt, slot)?;
        let bytes = storage.read(&VfsPath::new(Mount::Save, &format!("data{slot:03}.dat"))?)?;
        let story = StoryData::parse(&game, &cx, &bytes)?;
        assert_eq!(story.current().planes()[0].1, screen);
        let row = &story.current().images()[0].1;
        assert_eq!(&row[72..76], &[192, 128, 48, 32]);
        assert_eq!((row[123], row[125], row[137]), (1, 192, 11));
        let second = &story.current().images()[1].1;
        assert_eq!(&second[72..76], &[16, 32, 64, 128]);
        assert_eq!(&second[112..118], &hidden_gain);
        assert_eq!(second[137], 10);
        install_wait(&mut rt, bytes.to_vec())?;
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn localized_intro_preserves_story_clock_and_retires_each_card() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_resource::{ArchiveFormat, DecodeContext, luca_pak::LucaPak};
    use crysirror_scene::layer::Paint;
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
    );
    let client = ClientId(1);
    let base = 0x4c55_6000;
    let inspect = |rt: &Runtime| rt.inspect()["sessions"][0]["native"].clone();
    let key = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    for (lang, warning, clear) in [
        (Language::Japanese, 60047, false),
        (Language::English, 60048, true),
        (Language::SimplifiedChinese, 60049, false),
    ] {
        let temp = tempfile::tempdir()?;
        if clear {
            let storage = boot_mode(&root, temp.path(), lang, true)?
                .host
                .storage(client)?;
            let scripts = LucaPak.open(
                storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
                &DecodeContext::new(client),
            )?;
            let mut profile = system::data(scripts.entries().iter().map(|e| e.path.as_str()));
            profile[26] |= 16;
            storage.write_atomic(&VfsPath::new(Mount::Save, "data000.info")?, &system::info())?;
            storage.write_atomic(
                &VfsPath::new(Mount::Save, "data000.dat")?,
                &system::wrap(&profile[17..]),
            )?;
        }
        let mut rt = boot_profile(&root, temp.path(), lang, true, true)?;
        let blocked = rt
            .begin_original_save_restore(client, Vec::new().into())
            .unwrap_err();
        assert!(format!("{blocked:#}").contains("requires the title menu"));
        let until = Instant::now() + Duration::from_secs(20);
        for (i, id) in [warning, 60029, 60030, 60031, 60028]
            .into_iter()
            .enumerate()
        {
            let native = inspect(&rt);
            assert_eq!(native["pc"], 0);
            assert_eq!(native["title"]["intro"]["image"], id);
            assert!(native["title"]["selected"].is_null());
            assert!(!rt.host.audio_playing(client, 1)?);
            let pic = rt
                .host
                .engine
                .layers
                .get(client, base + 1)
                .context("card")?;
            let Paint::Image { asset, .. } = &pic.paint else {
                anyhow::bail!("missing intro image")
            };
            let path = asset.clone();
            assert_eq!(pic.opacity, 0);
            for (slot, white) in [(base, i > 1), (base + 2, i > 0 && (i < 4 || clear))] {
                let Paint::Solid { color } = rt
                    .host
                    .engine
                    .layers
                    .get(client, slot)
                    .context("missing matte")?
                    .paint
                else {
                    anyhow::bail!("expected solid")
                };
                assert_eq!(color, if white { [255; 4] } else { [0, 0, 0, 255] });
            }
            rt.tick(1500, key(0))?;
            assert_eq!(
                rt.host.engine.layers.get(client, base + 1).unwrap().opacity,
                255
            );
            assert_eq!(
                rt.host.engine.layers.get(client, base + 2).unwrap().opacity,
                0
            );
            if lang == Language::SimplifiedChinese {
                // One press covers one card. It must not select Start.
                rt.tick(1, key(buttons::ENTER))?;
                assert_eq!(inspect(&rt)["title"]["intro"]["skipping"], true);
                rt.tick(150, key(0))?;
            } else {
                for _ in 0..if i == 0 { 9 } else { 3 } {
                    rt.tick(1000, key(0))?;
                }
                rt.tick(if i == 0 { 999 } else { 299 }, key(0))?;
                assert_eq!(inspect(&rt)["title"]["intro"]["image"], id);
                rt.tick(1, key(0))?;
            }
            while inspect(&rt)["title"]["intro"]["image"] == id {
                ensure!(Instant::now() < until, "stalled on startup image {id}");
                std::thread::sleep(Duration::from_millis(1));
                rt.tick(1, key(0))?;
            }
            assert!(rt.host.published_image_resource(client, &path)?.is_none());
        }
        let overlay = rt
            .host
            .engine
            .layers
            .get(client, base + 9)
            .context("missing title close-up")?;
        let Paint::Image { asset, .. } = &overlay.paint else {
            anyhow::bail!("missing title art")
        };
        let close_up = asset.clone();
        assert_eq!(overlay.transform.scale_x, 1.3);
        assert_eq!(
            [overlay.transform.pivot_x, overlay.transform.pivot_y],
            [960., 540.]
        );
        let opacity = |rt: &Runtime, id: u32| {
            rt.host
                .engine
                .layers
                .get(client, base + id)
                .unwrap()
                .opacity
        };
        assert_eq!(opacity(&rt, 10), 255);
        assert_eq!(opacity(&rt, 2), 0);
        assert!(inspect(&rt)["title"]["selected"].is_null());
        assert!(
            rt.begin_original_save_restore(client, Vec::new().into())
                .is_err()
        );
        // Input before the 30-tick guard is consumed without opening the story.
        rt.tick(400, key(buttons::ENTER))?;
        assert_eq!(inspect(&rt)["title"]["revealing"], true);
        if lang == Language::SimplifiedChinese {
            rt.tick(200, key(buttons::MOUSE_LEFT))?;
        } else {
            rt.tick(600, key(0))?;
            assert_eq!(opacity(&rt, 10), 128);
            rt.tick(1500, key(0))?;
            let transform = &rt
                .host
                .engine
                .layers
                .get(client, base + 9)
                .unwrap()
                .transform;
            assert!((transform.scale_x - 1.075).abs() < 0.0001);
            assert_eq!(opacity(&rt, 10), 0);
            rt.tick(1500, key(0))?;
            assert_eq!(opacity(&rt, 10), if clear { 255 } else { 0 });
            assert_eq!(opacity(&rt, 9), if clear { 0 } else { 255 });
            rt.tick(1000, key(0))?;
            assert_eq!(opacity(&rt, 2), 127);
            if clear {
                assert_eq!(opacity(&rt, 11), 63);
            }
            assert_eq!(opacity(&rt, 6), 25);
            assert_eq!(opacity(&rt, 8), 0);
            rt.tick(500, key(0))?;
            assert_eq!(opacity(&rt, 1), if clear { 255 } else { 127 });
            assert_eq!(opacity(&rt, 2), 255);
            assert_eq!(opacity(&rt, 8), 102);
            assert_eq!(inspect(&rt)["pc"], 0);
            if clear {
                assert_eq!(opacity(&rt, 11), 217);
                rt.tick(500, key(buttons::DOWN))?;
                assert_eq!(inspect(&rt)["title"]["selected"], "Load");
                rt.tick(1, key(buttons::UP))?;
            } else {
                rt.tick(1000, key(0))?;
            }
        }
        assert_eq!(inspect(&rt)["title"]["revealing"], false);
        assert!(rt.host.engine.layers.get(client, base + 11).is_none());
        if clear {
            let glow = rt
                .host
                .engine
                .layers
                .get(client, base + 9)
                .context("missing title highlight")?;
            let label = rt.host.engine.layers.get(client, base + 2).unwrap();
            assert_eq!(glow.rect, label.rect);
            assert!(glow.order < label.order);
            assert_eq!(glow.uv, Some([1. / 3., 0., 2. / 3., 0.1]));
            let Paint::Image { asset, .. } = &glow.paint else {
                anyhow::bail!("missing title sheet")
            };
            let sheet = rt
                .host
                .published_image_resource(client, &asset.clone())?
                .context("missing cleared title buttons")?;
            assert_eq!(sheet.size(), [1080, 1100]);
            // The label must leave visible highlight pixels on every row.
            let pixels = sheet.rgba();
            for row in pixels.chunks_exact(1080 * 110 * 4) {
                assert!(row.chunks_exact(1080 * 4).any(|line| {
                    line[360 * 4..720 * 4]
                        .chunks_exact(4)
                        .zip(line[720 * 4..].chunks_exact(4))
                        .any(|(middle, right)| middle[3] != 0 && right[3] < 255)
                }));
            }
            assert_eq!(opacity(&rt, 9), 1);
            rt.tick(667, key(0))?;
            assert_eq!(opacity(&rt, 9), 255);
            assert_eq!(opacity(&rt, 2), 255);
        } else {
            assert!(rt.host.engine.layers.get(client, base + 9).is_none());
        }
        assert!(rt.host.engine.layers.get(client, base + 10).is_none());
        assert_eq!(
            rt.host
                .published_image_resource(client, &close_up)?
                .is_some(),
            !clear
        );
        let menu = panel_action("title", &mut rt, 0, [0, 0])?;
        assert_eq!(menu["selected"], "Start");
        assert_eq!(menu["clear"], clear);
        assert_eq!(inspect(&rt)["pc"], 0);
        assert!(rt.host.audio_playing(client, 1)?);
        rt.tick(1, key(buttons::ENTER))?;
        wait_for_message(&mut rt)?;
        assert_eq!(inspect(&rt)["pc"], 4364);
        assert!(rt.host.engine.layers.get(client, base).is_none());
        if lang == Language::Japanese {
            panel_action("system_menu", &mut rt, buttons::KEY_W, [0, 0])?;
            let confirm = panel_action("system_menu", &mut rt, buttons::MOUSE_LEFT, [1540, 310])?;
            assert_eq!(confirm["page"], "Confirm(Title)");
            panel_action("system_menu", &mut rt, buttons::RIGHT, [0, 0])?;
            rt.tick(1, key(buttons::ENTER))?;
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                rt.tick(16, key(0))?;
                let vm = inspect(&rt);
                ensure!(Instant::now() < deadline, "return to title timeout");
                assert!(vm["title"]["intro"].is_null());
                assert_ne!(vm["title"]["revealing"], true);
                if vm["title"]["loading"] == false {
                    assert_eq!(vm["title"]["selected"], "Start");
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    Ok(())
}

#[test]
fn cold_boot_requires_a_title_and_preserves_existing_project_defaults() -> Result<()> {
    use crysirror_luca::adapter::Config;
    let mut config: Config = serde_json::from_value(serde_json::json!({
        "font":"default", "language":"ja"
    }))?;
    assert!(!config.title && !config.intro);
    config.validate()?;
    config.intro = true;
    assert!(config.validate().is_err());
    config.title = true;
    config.validate()
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn text_options_switch_all_native_strikes_and_preserve_each_language_bank() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let client = ClientId(1);
    let path = VfsPath::new(Mount::Save, "config.dat")?;
    for (lang, count, ch) in [
        (Language::English, 5, 'A'),
        (Language::SimplifiedChinese, 3, '心'),
    ] {
        let mut rt = title_game(&temp, lang)?;
        let library = rt.host.font_library(client)?;
        let key = |rt: &mut Runtime, k| panel_action("title", rt, k, [0, 0]);
        let mut variants = std::collections::HashSet::new();
        let mut previous: Vec<String> = vec![];
        for i in 0..count {
            if i != 0 {
                panel_action("title", &mut rt, MOUSE_LEFT, [970, 650])?;
                assert_eq!(key(&mut rt, KEY_T)?["page"], "Text");
                key(&mut rt, RIGHT)?;
                let preview = library
                    .resolve(&format!("luca-dialogue-40-style-{i}"))?
                    .context("missing preview font")?;
                let mut samples = 0;
                for layer in rt
                    .host
                    .engine
                    .layers
                    .prefix_snapshot_specs(client, [7, 0])?
                {
                    if let crysirror_scene::layer::Paint::Text {
                        font, text, size, ..
                    } = layer.paint
                        && font == preview.alias
                    {
                        assert_eq!(size, 40);
                        for ch in text.chars().filter(|c| !c.is_whitespace()) {
                            assert_ne!(library.glyph_id(&font, ch)?, 0);
                        }
                        samples += 1;
                    }
                }
                assert_eq!(samples, 2);
                key(&mut rt, ESCAPE)?;
                let state = key(&mut rt, ESCAPE)?;
                ensure!(state["failure"].is_null(), "{state}");
                for old in previous.drain(..) {
                    assert!(library.resolve(&old)?.is_none());
                }
            }
            assert_eq!(
                rt.inspect()["sessions"][0]["native"]["options"]["font_style"],
                i
            );
            let mut coverage = vec![];
            for size in [35, 40, if lang == Language::English { 44 } else { 46 }] {
                let name = if i == 0 {
                    format!("luca-dialogue-{size}")
                } else {
                    format!("luca-dialogue-{size}-style-{i}")
                };
                let face = library
                    .resolve(&name)?
                    .context("missing font after switch")?;
                let glyph = library.glyph_id(&face.alias, ch)?;
                assert_ne!(glyph, 0);
                let cell = library.glyph_cell(&face.alias, size as f32, glyph)?;
                assert_eq!(cell.width, size);
                coverage.extend(cell.coverage.iter().map(|v| v.to_bits()));
                previous.push(name);
            }
            assert!(
                variants.insert(coverage),
                "style {i} duplicates another font"
            );
        }
        let data = rt.host.storage(client)?.read(&path)?;
        assert_eq!(&data[168..170], &[4, if count == 3 { 2 } else { 0 }]);
        assert_eq!(&data[181..183], &160u16.to_le_bytes());
    }
    let mut rt = title_game(&temp, Language::Japanese)?;
    assert!(
        rt.host
            .font_library(client)?
            .resolve("luca-dialogue-40-style-4")?
            .is_some()
    );
    panel_action("title", &mut rt, MOUSE_LEFT, [970, 650])?;
    for key in [KEY_T, KEY_W, RIGHT, ENTER, ESCAPE, ESCAPE] {
        panel_action("title", &mut rt, key, [0, 0])?;
    }
    assert_eq!(&rt.host.storage(client)?.read(&path)?[168..170], &[0, 2]);
    assert!(
        rt.host
            .font_library(client)?
            .resolve("luca-dialogue-40")?
            .is_some()
    );
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn single_message_window_uses_saved_mode_and_retires_only_at_commit() -> Result<()> {
    use crysirror_core::{
        native_restore::OriginalRestoreStatus,
        path::{Mount, VfsPath},
    };
    use crysirror_luca::{
        save::{ChapterIdentity, StoryData},
        script::Record,
    };
    use crysirror_scene::layer::Paint;
    let (_temp, mut rt, game, cx) = installed_scene_mode(true)?;
    let client = cx.client;
    let pc = 89398;
    let code = game.chapter(4, &cx)?;
    let op = Record::at(&code, pc)?;
    let at = pc + 8 + 2 * (op.flags & 3).count_ones() as usize;
    let identity = ChapterIdentity::read(&game, &cx, 4)?;
    let slot = |mode: u16| {
        let mut frame = wait_frame(4, pc, identity, &[7], 0, &[at]);
        // The 64-byte scenario word bank starts at byte 35.
        frame[51..53].copy_from_slice(&mode.to_le_bytes());
        frame.extend([0; 6]);
        system::container(frame)
    };
    let inspect = |rt: &Runtime| -> Result<_> {
        let window = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_0100)
            .context("window")?;
        let text = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_0101)
            .context("caption")?;
        let Paint::Image { asset, tint } = &window.paint else {
            anyhow::bail!("missing window image")
        };
        Ok((
            asset.clone(),
            [window.rect[1], window.rect[3], text.rect[1]],
            tint[3],
        ))
    };
    install_wait(&mut rt, slot(0))?;
    let (ordinary, bounds, alpha) = inspect(&rt)?;
    assert_eq!((bounds, alpha), ([675., 405., 845.], 160));
    let (ticket, status) = poll_restore(&mut rt, slot(9))?;
    assert!(
        matches!(status, OriginalRestoreStatus::Failed(_)),
        "{status:?}"
    );
    rt.release_original_save_restore(client, ticket)?;
    let (ticket, status) = poll_restore(&mut rt, slot(2))?;
    assert_eq!(status, OriginalRestoreStatus::Ready);
    assert_eq!(inspect(&rt)?.0, ordinary);
    assert!(
        rt.host
            .published_image_resource(client, &ordinary)?
            .is_some()
    );
    rt.commit_original_save_restore(client, ticket)?;
    rt.release_original_save_restore(client, ticket)?;
    assert!(
        rt.host
            .published_image_resource(client, &ordinary)?
            .is_none()
    );
    let (full, bounds, alpha) = inspect(&rt)?;
    assert_eq!((bounds, alpha), ([0., 1080., 517.], 255));
    assert_eq!(
        rt.host
            .published_image_resource(client, &full)?
            .context("NWIN")?
            .size(),
        [1920, 1080]
    );
    save_after_transition(&mut rt, 1)?;
    let data = rt
        .host
        .storage(client)?
        .read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
    assert_eq!(
        StoryData::parse(&game, &cx, &data)?
            .current()
            .variable(30009),
        Some(2)
    );
    install_wait(&mut rt, slot(0))?;
    assert!(rt.host.published_image_resource(client, &full)?.is_none());
    install_wait(&mut rt, data)?;
    assert_eq!(inspect(&rt)?.1, bounds);
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn text_options_repaint_a_held_line_without_advancing_and_survive_restore() -> Result<()> {
    use buttons::*;
    use crysirror_luca::{save::ChapterIdentity, script::Record};
    use crysirror_scene::layer::Paint;
    let (_temp, mut rt, game, cx) = installed_scene_mode(true)?;
    let client = ClientId(1);
    let pc = 28232;
    let code = game.chapter(2, &cx)?;
    let op = Record::at(&code, pc)?;
    let at = pc + 8 + 2 * (op.flags & 3).count_ones() as usize;
    let bytes = saved_wait(2, pc, ChapterIdentity::read(&game, &cx, 2)?, &[7], 1, &[at]);
    install_wait(&mut rt, bytes.clone())?;
    let inspect = |rt: &Runtime| -> Result<_> {
        let layer = |id| {
            rt.host
                .engine
                .layers
                .get(client, id)
                .context("missing caption layer")
        };
        let Paint::Text { font, text, .. } = &layer(0x4c55_0101)?.paint else {
            anyhow::bail!("missing text")
        };
        let Paint::Image { tint: color, .. } = &layer(0x4c55_0100)?.paint else {
            anyhow::bail!("missing panel")
        };
        Ok((font.clone(), text.clone(), color[3]))
    };
    let (old, text, alpha) = inspect(&rt)?;
    assert_eq!(alpha, 160);
    let menu = |rt: &mut Runtime, k, p| panel_action("system_menu", rt, k, p);
    menu(&mut rt, KEY_W, [0, 0])?;
    menu(&mut rt, MOUSE_LEFT, [1250, 302])?;
    assert_eq!(menu(&mut rt, MOUSE_LEFT, [850, 134])?["page"], "Text");
    menu(&mut rt, MOUSE_LEFT, [1100, 222])?;
    menu(&mut rt, MOUSE_LEFT, [1336, 301])?;
    menu(&mut rt, ESCAPE, [0, 0])?;
    let voice = rt
        .host
        .audio_info(client, 0)?
        .context("missing voice")?
        .transport_frames;
    let state = menu(&mut rt, ESCAPE, [0, 0])?;
    ensure!(state["failure"].is_null(), "{state}");
    let (new, line, alpha) = inspect(&rt)?;
    assert_ne!(new, old);
    assert_eq!(line, text);
    assert_eq!(alpha, 0);
    assert!(
        rt.host
            .audio_info(client, 0)?
            .context("voice lost")?
            .transport_frames
            >= voice
    );
    menu(&mut rt, ESCAPE, [0, 0])?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], pc);
    install_wait(&mut rt, bytes)?;
    assert_eq!(inspect(&rt)?, (new, line, 0));
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn text_options_failed_switch_keeps_all_faces_and_retries_without_writing_bad_config() -> Result<()>
{
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let mut rt = title_game(&temp, Language::English)?;
    let client = ClientId(1);
    let storage = rt.host.storage(client)?;
    let library = rt.host.font_library(client)?;
    let face = |size| -> Result<_> {
        Ok(library
            .resolve(&format!("luca-dialogue-{size}"))?
            .context("lost active face")?
            .handle)
    };
    let original = [face(35)?, face(40)?, face(44)?];
    // Overlay only this client's next read. The installation stays untouched.
    let path = VfsPath::new(Mount::Asset, "files/font_win32_1920/FONT_GOTHIC2.PAK")?;
    storage.retain_asset_bytes(&path, vec![0; 32].into(), 32)?;
    let key = |rt: &mut Runtime, k| panel_action("title", rt, k, [0, 0]);
    let change = |rt: &mut Runtime| -> Result<_> {
        for k in [KEY_T, RIGHT, ESCAPE] {
            key(rt, k)?;
        }
        key(rt, ESCAPE)
    };
    panel_action("title", &mut rt, MOUSE_LEFT, [970, 650])?;
    key(&mut rt, KEY_T)?;
    let failure = key(&mut rt, RIGHT)?;
    assert_eq!(failure["page"], "Options");
    assert!(failure["failure"].is_string());
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["options"]["font_style"],
        0
    );
    assert_eq!([face(35)?, face(40)?, face(44)?], original);
    assert!(storage.metadata(Mount::Save, "config.dat")?.is_none());
    storage.release_asset_bytes(Some(&path))?;
    key(&mut rt, ENTER)?;
    let restored = change(&mut rt)?;
    assert_eq!(restored["page"], "Main");
    assert!(restored["failure"].is_null());
    assert_eq!(
        storage.read(&VfsPath::new(Mount::Save, "config.dat")?)?[168],
        1
    );
    assert!(library.resolve("luca-dialogue-35-style-1")?.is_some());
    assert!(library.resolve("luca-dialogue-44-style-1")?.is_some());
    assert!(library.resolve("luca-dialogue-40-style-1")?.is_some());
    Ok(())
}

#[test]
#[ignore = "needs CRYSIRROR_TEST_HARMONIA_FHD"]
fn spread_retains_each_messages_read_color_on_advance_restyle_and_restore() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::{save::ChapterIdentity, script::Record};
    use crysirror_scene::layer::Paint;
    let (_temp, mut rt, game, cx) = installed_scene_mode(true)?;
    let code = game.chapter(2, &cx)?;
    let mut pc = 0;
    let (first, second) = loop {
        ensure!(pc < code.len(), "missing two-row spread");
        let a = Record::at(&code, pc)?;
        pc = a.next;
        if a.opcode != 0x24 || a.point.is_none() || a.dialogue()?.unwrap().control != 3 {
            continue;
        }
        let b = Record::at(&code, pc)?;
        if b.opcode == 0x24
            && b.point.is_some()
            && a.point != b.point
            && matches!(b.dialogue()?.unwrap().control, 3 | 11)
        {
            break (a, b);
        }
    };
    let at = |op: &Record| op.pc + 8 + 2 * (op.flags & 3).count_ones() as usize;
    let identity = ChapterIdentity::read(&game, &cx, 2)?;
    let mut frame = wait_frame(2, first.pc, identity, &[7], 1, &[at(&first)]);
    frame[51..53].copy_from_slice(&1u16.to_le_bytes()); // word 30009
    frame.extend([0; 6]);
    let start = system::container(frame);

    let a = first.dialogue()?.unwrap();
    let b = second.dialogue()?.unwrap();
    let language = Language::SimplifiedChinese;
    let text = format!("{}{}", a.localized(language), b.localized(language));
    let split = a.localized(language).trim_end_matches('\n').chars().count();
    let paint = |rt: &Runtime| -> Result<Paint> {
        Ok(rt
            .host
            .engine
            .layers
            .get(ClientId(1), 0x4c55_0101)
            .context("spread layer")?
            .paint
            .clone())
    };
    let positions = |rt: &Runtime, ink, next| -> Result<_> {
        let Paint::GlyphRun { glyphs, size, .. } = paint(rt)? else {
            anyhow::bail!("missing mixed spread at {}", second.pc)
        };
        assert_eq!(size, 46.);
        assert_eq!(
            glyphs.iter().map(|g| g.character).collect::<String>(),
            text.replace('\n', "")
        );
        assert!(glyphs[..split].iter().all(|g| g.color == Some(ink)));
        assert!(glyphs[split..].iter().all(|g| g.color == Some(next)));
        assert_eq!(
            glyphs[split].baseline[1] - glyphs[split - 1].baseline[1],
            65.
        );
        Ok(glyphs.into_iter().map(|g| g.baseline).collect::<Vec<_>>())
    };
    let advance = |rt: &mut Runtime, previous: Option<[u8; 4]>| -> Result<()> {
        let origin = |rt: &Runtime| {
            rt.host
                .engine
                .layers
                .get(ClientId(1), 0x4c55_0101)
                .unwrap()
                .rect
        };
        let before = origin(rt);
        assert_eq!(before, [147., 159., 1550., 780.]);
        rt.tick(1, InputFrame::default())?;
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: ENTER,
                ..Default::default()
            },
        )?;
        if let Some(ink) = previous {
            let deadline = Instant::now() + Duration::from_secs(10);
            while rt.inspect()["sessions"][0]["native"]["revealing_text"] != true {
                ensure!(Instant::now() < deadline, "second row did not fade");
                rt.tick(1, InputFrame::default())?;
                std::thread::sleep(Duration::from_millis(1));
            }
            assert_eq!(origin(rt), before);
            let Paint::GlyphRun { glyphs, .. } = paint(rt)? else {
                anyhow::bail!("missing live spread")
            };
            assert_eq!(
                glyphs[..split]
                    .iter()
                    .map(|g| g.character)
                    .collect::<String>(),
                a.localized(language).trim_end_matches('\n')
            );
            assert!(glyphs[..split].iter().all(|g| g.color == Some(ink)));
            assert_eq!(glyphs.last().unwrap().color, Some([255, 255, 255, 5]));
        }
        wait_for_message(rt)
    };
    panel_action("title", &mut rt, MOUSE_LEFT, [970, 650])?;
    panel_action("title", &mut rt, KEY_T, [0, 0])?;
    panel_action("title", &mut rt, MOUSE_LEFT, [1000, 385])?;
    panel_action("title", &mut rt, ESCAPE, [0, 0])?;
    panel_action("title", &mut rt, ESCAPE, [0, 0])?;

    // The first row stays white on this visit, even after acknowledgment.
    install_wait(&mut rt, start.clone())?;
    advance(&mut rt, Some([255; 4]))?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], second.pc);
    let layout = positions(&rt, [255; 4], [255; 4])?;
    install_wait(&mut rt, start)?;
    advance(&mut rt, Some([98, 188, 255, 255]))?;
    assert_eq!(rt.inspect()["sessions"][0]["native"]["pc"], second.pc);
    assert_eq!(positions(&rt, [98, 188, 255, 255], [255; 4])?, layout);
    let set_text = |rt: &mut Runtime, point| -> Result<()> {
        let mut menu = |k, p| panel_action("system_menu", rt, k, p);
        menu(KEY_W, [0, 0])?;
        menu(MOUSE_LEFT, [1250, 302])?;
        menu(KEY_T, [0, 0])?;
        menu(MOUSE_LEFT, point)?;
        for _ in 0..3 {
            menu(ESCAPE, [0, 0])?;
        }
        Ok(())
    };
    set_text(&mut rt, [1000, 385])?;
    assert_eq!(positions(&rt, [255; 4], [255; 4])?, layout);
    set_text(&mut rt, [1000, 385])?;
    assert_eq!(positions(&rt, [98, 188, 255, 255], [255; 4])?, layout);
    set_text(&mut rt, [920, 464])?;
    let yellow = [255, 255, 70, 255];
    assert_eq!(positions(&rt, yellow, [255; 4])?, layout);
    save_after_transition(&mut rt, 1)?;
    let spread = rt
        .host
        .storage(ClientId(1))?
        .read(&VfsPath::new(Mount::Save, "data001.dat")?)?;
    let saved = crysirror_luca::save::StoryData::parse(&game, &cx, &spread)?;
    assert_eq!(saved.current().captions.len(), 2);
    assert_eq!(saved.location().pc, second.pc);
    install_wait(&mut rt, spread.to_vec())?;
    assert_eq!(positions(&rt, yellow, [255; 4])?, layout);
    // Story saves have no embedded ink. Once the second message has
    // been read, this same slot should use a uniform read color.
    advance(&mut rt, None)?;
    install_wait(&mut rt, spread.to_vec())?;
    assert_eq!(positions(&rt, yellow, yellow)?, layout);
    assert_eq!(saved.current().variable(30009), Some(1));
    // The stored caption references select the translated lines and
    // the destination language determines the viewport and bitmap face.
    for lang in [Language::Japanese, Language::English] {
        let dir = tempfile::tempdir()?;
        let mut target = title_game(&dir, lang)?;
        install_wait(&mut target, spread.to_vec())?;
        let state = target.inspect();
        let vm = &state["sessions"][0]["native"];
        assert_eq!(vm["pc"], second.pc);
        assert_eq!(vm["input"], true);
        assert_eq!(vm["revealing_text"], false);
        let layer = target
            .host
            .engine
            .layers
            .get(ClientId(1), 0x4c55_0101)
            .context("missing localized page")?;
        let expected = format!("{}{}", a.localized(lang), b.localized(lang));
        check_message(layer, &expected, lang, 1)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn native_text_speed_fades_one_cell_and_consumes_the_first_click() -> Result<()> {
    use buttons::*;
    use crysirror_luca::{save::ChapterIdentity, script::Record};
    use crysirror_scene::layer::Paint;
    let (_root, original, game, cx) = installed_scene_mode(true)?;
    drop(original);
    let code = game.chapter(2, &cx)?;
    let prev = Record::at(&code, 28232)?;
    let at = prev.pc + 8 + 2 * (prev.flags & 3).count_ones() as usize;
    let slot = saved_wait(
        2,
        prev.pc,
        ChapterIdentity::read(&game, &cx, 2)?,
        &[7],
        1,
        &[at],
    );
    let next = Record::at(&code, prev.next)?
        .dialogue()?
        .context("adjacent line")?;
    let native = |rt: &Runtime| rt.inspect()["sessions"][0]["native"].clone();
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    let layer = |rt: &Runtime| -> Result<Paint> {
        Ok(rt
            .host
            .engine
            .layers
            .get(ClientId(1), 0x4c55_0101)
            .context("caption")?
            .paint
            .clone())
    };
    for (lang, edge, period) in [
        (Language::Japanese, ENTER, 48),
        (Language::SimplifiedChinese, MOUSE_LEFT, 48),
        (Language::English, SPACE, 31),
    ] {
        let temp = tempfile::tempdir()?;
        let mut rt = title_game(&temp, lang)?;
        assert_eq!(native(&rt)["options"]["text_speed"], 6);
        install_wait(&mut rt, slot.clone())?;
        assert_eq!(native(&rt)["revealing_text"], false);
        rt.tick(1, press(0))?;
        rt.tick(1, press(ENTER))?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while native(&rt)["revealing_text"] != true {
            ensure!(
                Instant::now() < deadline && native(&rt)["input"] != true,
                "expected a new fade"
            );
            rt.tick(1, press(0))?;
            std::thread::sleep(Duration::from_millis(1));
        }
        let text = next.localized(lang);
        let start = text
            .trim_start_matches([' ', '\u{3000}'])
            .chars()
            .next()
            .unwrap();
        for (ms, units) in [(0, 1), (25, 25)] {
            if ms != 0 {
                rt.tick(ms, press(0))?;
            }
            let Paint::GlyphRun { glyphs, .. } = layer(&rt)? else {
                anyhow::bail!("no fade")
            };
            let glyph = glyphs.last().context("empty reveal")?;
            assert_eq!(glyph.character, start);
            assert_eq!(glyph.color.unwrap()[3] as u32, 255 * units / period);
            assert_eq!(native(&rt)["input"], false);
            assert_eq!(native(&rt)["pc"], prev.next);
        }
        rt.tick(1, press(edge))?;
        wait_for_message(&mut rt)?;
        assert_eq!(native(&rt)["pc"], prev.next);
        assert_eq!(native(&rt)["revealing_text"], false);
        assert!(matches!(layer(&rt)?,Paint::Text{text:body,..} if body==text));
        rt.tick(1, press(edge))?;
        wait_for_message(&mut rt)?;
        assert_ne!(native(&rt)["pc"], prev.next);
    }
    Ok(())
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn native_text_speed_round_trips_and_auto_waits_for_full_ink() -> Result<()> {
    use buttons::*;
    use crysirror_core::path::{Mount, VfsPath};
    use crysirror_luca::{save::ChapterIdentity, script::Record};
    let (root, mut rt, game, cx) = installed_scene_mode(true)?;
    let code = game.chapter(2, &cx)?;
    let prev = Record::at(&code, 28232)?;
    let at = prev.pc + 8 + 2 * (prev.flags & 3).count_ones() as usize;
    let slot = saved_wait(
        2,
        prev.pc,
        ChapterIdentity::read(&game, &cx, 2)?,
        &[7],
        1,
        &[at],
    );
    let native = |rt: &Runtime| rt.inspect()["sessions"][0]["native"].clone();
    let press = |buttons_pressed| InputFrame {
        buttons_pressed,
        ..Default::default()
    };
    let client = ClientId(1);
    let path = VfsPath::new(Mount::Save, "config.dat")?;
    let change = |rt: &mut Runtime, x, expected| -> Result<()> {
        panel_action("title", rt, MOUSE_LEFT, [970, 650])?;
        panel_action("title", rt, KEY_T, [0, 0])?;
        panel_action("title", rt, MOUSE_LEFT, [x, 550])?;
        assert_eq!(native(rt)["options"]["text_speed"], expected);
        panel_action("title", rt, ESCAPE, [0, 0])?;
        panel_action("title", rt, ESCAPE, [0, 0])?;
        assert_eq!(rt.host.storage(client)?.read(&path)?[170], expected);
        Ok(())
    };
    change(&mut rt, 1336, 0)?;
    drop(rt);
    let mut rt = title_game(&root, Language::SimplifiedChinese)?;
    assert_eq!(native(&rt)["options"]["text_speed"], 0);
    install_wait(&mut rt, slot.clone())?;
    rt.tick(1, press(0))?;
    rt.tick(1, press(ENTER))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while native(&rt)["input"] != true {
        ensure!(Instant::now() < deadline, "instant text timeout");
        assert_eq!(native(&rt)["revealing_text"], false);
        rt.tick(1, press(0))?;
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(native(&rt)["pc"], prev.next);
    drop(rt);
    let mut rt = title_game(&root, Language::SimplifiedChinese)?;
    change(&mut rt, 920, 17)?;
    install_wait(&mut rt, slot)?;
    rt.tick(1, press(0))?;
    rt.tick(1, press(ENTER))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while native(&rt)["revealing_text"] != true {
        ensure!(
            Instant::now() < deadline && native(&rt)["input"] != true,
            "slow text timeout"
        );
        rt.tick(1, press(0))?;
        std::thread::sleep(Duration::from_millis(1));
    }
    rt.tick(1, press(KEY_A))?;
    assert_eq!(native(&rt)["auto"], true);
    while native(&rt)["revealing_text"] == true {
        ensure!(Instant::now() < deadline, "auto pending reveal timeout");
        assert_eq!(native(&rt)["pc"], prev.next);
        assert!(rt.host.engine.layers.get(client, 0x4c55_0105).is_none());
        rt.tick(50, press(0))?;
        std::thread::sleep(Duration::from_millis(1));
    }
    wait_for_message(&mut rt)?;
    assert_eq!(native(&rt)["pc"], prev.next);
    assert!(rt.host.engine.layers.get(client, 0x4c55_0105).is_some());
    rt.tick(999, press(0))?;
    assert_eq!(native(&rt)["pc"], prev.next);
    assert_eq!(native(&rt)["input"], true);
    Ok(())
}

#[test]
fn fade_window_keeps_both_layers_and_advances_during_the_ramp() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut caption = vec![0, 0];
    for _ in 0..3 {
        caption.extend([2, 0, b'Y', 0, 10, 0, 0, 0]);
    }
    caption.extend([3, 0, 0, 0, 0]);
    let (mut rt, last) = sound_game(
        &temp,
        &[
            (0x24, &caption),
            (0x2a, &[0, 0, 60, 0]),
            (0x30, &[90, 0]),
            (0x2a, &[140, 0]),
            (0x30, &[90, 0]),
        ],
    )?;
    wait_for_message(&mut rt)?;
    rt.tick(1000, InputFrame::default())?;
    rt.tick(
        1,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )?;
    sound_until(&mut rt, |v| v["timer_wait"] == true)?;
    let opacity = |rt: &Runtime| {
        [0x4c55_0100, 0x4c55_0101].map(|id| {
            rt.host
                .engine
                .layers
                .get(ClientId(1), id)
                .expect("window retained")
                .opacity
        })
    };
    rt.tick(500, InputFrame::default())?;
    assert!(opacity(&rt).iter().all(|a| (120..=130).contains(a)));
    rt.tick(500, InputFrame::default())?;
    assert_eq!(opacity(&rt), [0; 2]);
    rt.tick(500, InputFrame::default())?;
    sound_until(&mut rt, |v| v["pc"] == last && v["timer_wait"] == true)?;
    assert_eq!(opacity(&rt), [140; 2]);
    Ok(())
}

#[test]
fn count_wait_releases_on_advance_unless_forced_or_inhibited() -> Result<()> {
    for (mode, inhibit) in [(0, 0), (0, 1), (255, 0)] {
        let temp = tempfile::tempdir()?;
        let (mut rt, at) = sound_game(
            &temp,
            &[
                (0x01, &[157, 101, inhibit, 0]), // #26013
                (0x25, &[]),
                (0x32, &[]),
                (0x26, &[]),
                (0x27, &[]),
                (0x30, &[6, 0, mode, mode]),
            ],
        )?;
        sound_until(&mut rt, |v| v["pc"] == at && v["timer_wait"] == true)?;
        rt.tick(
            99,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        assert_eq!(
            rt.inspect()["sessions"][0]["native"]["timer_wait"],
            inhibit != 0 || mode != 0
        );
        rt.tick(1, InputFrame::default())?;
        sound_until(&mut rt, |v| v["input"] == true)?;
    }
    Ok(())
}

#[test]
fn clock_origins_and_skip_scope_have_session_lifetime() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, at) = sound_game(
        &temp,
        &[
            (0x33, &[0, 0, 250, 255]), // counter starts at -6
            (0x33, &[1, 0, 0, 0]),
            (0x31, &[]),
            (0x31, &[100, 0, 0, 0, 0]),
            (0x68, &[]),
            (0x49, &[240, 0]),
            (0x30, &[240, 0]),
            (0x69, &[]),
            (0x30, &[6, 0]),
        ],
    )?;
    for pc in [20, 32, 46] {
        sound_until(&mut rt, |v| v["pc"] == pc && v["timer_wait"] == true)?;
        if pc == 46 {
            rt.tick(
                1,
                InputFrame {
                    buttons_pressed: buttons::ENTER,
                    ..Default::default()
                },
            )?;
        } else {
            rt.tick(70, InputFrame::default())?;
            assert_eq!(rt.inspect()["sessions"][0]["native"]["timer_wait"], true);
            rt.tick(30, InputFrame::default())?;
        }
    }
    sound_until(&mut rt, |v| v["pc"] == at && v["timer_wait"] == true)?;
    rt.tick(100, InputFrame::default())?;
    sound_until(&mut rt, |v| v["input"] == true)?;
    Ok(())
}

#[test]
fn se_count_releases_without_stopping_the_loop() -> Result<()> {
    for key in [0, buttons::ENTER] {
        let temp = tempfile::tempdir()?;
        let (mut rt, at) = sound_game(
            &temp,
            &[
                (0x71, &[1, 233, 3, 0, 0, 2]),
                (0x74, &[0, 240, 0]),
                (0x74, &[255, 6, 0]),
            ],
        )?;
        wait_for_audio_command(&mut rt, at)?;
        rt.tick(
            99,
            InputFrame {
                buttons_pressed: key,
                ..Default::default()
            },
        )?;
        assert_eq!(
            rt.inspect()["sessions"][0]["native"]["audio_wait"],
            key == 0
        );
        rt.tick(1, InputFrame::default())?;
        sound_until(&mut rt, |v| v["input"] == true)?;
        assert!(rt.host.audio_playing(ClientId(1), 3)?);
    }
    Ok(())
}

#[test]
fn standalone_voice_wait_releases_on_eof_or_advance() -> Result<()> {
    for skip in [false, true] {
        let temp = tempfile::tempdir()?;
        let mut rt = message_fixture_with_scene(
            &temp,
            true,
            None,
            &[
                6, 0, 0x2e, 0, 2, 0, 4, 0, 0x2e, 0, 4, 0, 0x2f, 0, 4, 0, 0x2c, 0, 6, 0, 0x30, 0,
                60, 0,
            ],
        )?;
        sound_until(&mut rt, |v| v["voice_wait"] == true)?;
        assert!(rt.host.audio_playing(ClientId(1), 0)?);
        rt.tick(100, InputFrame::default())?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["voice_wait"], true);
        if skip {
            rt.tick(
                1,
                InputFrame {
                    buttons_pressed: buttons::ENTER,
                    ..Default::default()
                },
            )?;
        } else {
            for _ in 0..2 {
                rt.tick(100, InputFrame::default())?;
            }
        }
        sound_until(&mut rt, |v| v["timer_wait"] == true)?;
        assert!(!rt.host.audio_playing(ClientId(1), 0)?);
    }
    Ok(())
}

#[test]
fn arflag_updates_all_four_banks_without_unlocking_media() -> Result<()> {
    for value in [0, 1] {
        let temp = tempfile::tempdir()?;
        let (mut rt, _) = sound_game(
            &temp,
            &[
                (0x1f, &[1, 0, 73, 0, 0, 0, 1, 0, 0, 0]),
                (0x1f, &[0, 0, 1 - value, 0]),
                (0x1f, &[0, 0, value, 0]),
                (0x01, &[225, 46, 1, 0]),
            ],
        )?;
        let client = ClientId(1);
        let storage = rt.host.storage(client)?;
        sound_until(&mut rt, |v| v["input"] == true)?;
        rt.tick(
            16,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        let until = Instant::now() + Duration::from_secs(10);
        while !rt.vm_sessions_halted() {
            ensure!(Instant::now() < until, "ARFLAGSET timeout");
            rt.tick(16, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        }
        use crysirror_core::path::{Mount, VfsPath};
        let cx = crysirror_resource::DecodeContext::new(client);
        let game = crysirror_luca::Harmonia::open(
            storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
            storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
            &cx,
        )?;
        let after = crysirror_luca::save::SystemData::parse(
            &game,
            &cx,
            storage.read(&VfsPath::new(Mount::Save, "data000.dat")?)?,
        )?;
        for (chapter, point) in [(1, 72), (2, 1032), (9, 0x8001), (10, 0x8002)] {
            assert_eq!(after.is_read(chapter, point)?, value == 1);
        }
        assert!(!after.cg_unlocked(101));
        assert!(!after.music_unlocked(100001)?);
    }
    Ok(())
}

#[test]
fn display_priority_and_color_controls_survive_native_restore() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let mut rt = message_fixture_with_scene(
        &temp,
        false,
        None,
        &[
            8, 0, 0x37, 0, 0, 1, 0xe8, 0xfd, 8, 0, 0x37, 0, 0, 2, 0xe9, 0xfd, 7, 0, 0x57, 0, 0,
            255, 0, 0, 7, 0, 0x57, 0, 0, 1, 1, 0, 8, 0, 0x62, 0, 0, 1, 254, 255, 8, 0, 0x60, 0, 0,
            1, 0, 0x38, 8, 0, 0x61, 0, 0, 1, 0, 0xb8, 7, 0, 0x66, 0, 0, 1, 1, 0, 4, 0, 0x4a, 0,
        ],
    )?;
    restore_font(&mut rt)?;
    rt.set_canvas_image_presenter(true);
    wait_for_message(&mut rt)?;
    let client = ClientId(1);
    for pass in 0..2 {
        let layer = rt.host.engine.layers.get(client, 0x4c55_0001).unwrap();
        assert!(layer.visible);
        assert_eq!(layer.order, [0, -19]);
        let filter = layer.filter.as_ref().unwrap();
        assert_eq!(
            (filter.mono, filter.invert, filter.color_rate),
            (0.5, 1., 0.5)
        );
        assert!(
            !rt.host
                .engine
                .layers
                .get(client, 0x4c55_0002)
                .unwrap()
                .visible
        );
        if pass == 0 {
            panel_action("slots", &mut rt, buttons::F1, [0, 0])?;
            confirm_blank_quick_save(&mut rt)?;
            let bytes = rt
                .host
                .storage(client)?
                .read(&VfsPath::new(Mount::Save, "data121.dat")?)?;
            let (ticket, status) = poll_restore(&mut rt, bytes)?;
            assert_eq!(
                status,
                crysirror_core::native_restore::OriginalRestoreStatus::Ready
            );
            rt.commit_original_save_restore(client, ticket)?;
        }
    }
    Ok(())
}

#[test]
fn closing_preloaded_textures_keeps_published_images_alive() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = [
        b'C', b'Z', b'0', 0, 28, 0, 0, 0, 1, 0, 1, 0, 32, 0, 4, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1,
        0, 1, 2, 3, 255,
    ];
    let parts = common::pak(300, &["sample".into()], &data);
    let mut rt = message_fixture_with_scene(
        &temp,
        false,
        Some(parts.0.to_vec()),
        &[
            12, 0, 0x85, 0, 0, 0, 2, 0, 44, 1, 44, 1, 8, 0, 0x37, 0, 0, 3, 44, 1, 4, 0, 0x4a, 0,
            10, 0, 0x86, 0, 0, 0, 1, 0, 44, 1, 8, 0, 0x37, 0, 0, 4, 44, 1, 4, 0, 0x4a, 0,
        ],
    )?;
    wait_for_message(&mut rt)?;
    for slot in [3, 4] {
        let layer = rt
            .host
            .engine
            .layers
            .get(ClientId(1), 0x4c55_0000 + slot)
            .unwrap();
        assert_eq!(layer.rect, [959.5, 539.5, 1., 1.]);
    }
    Ok(())
}

#[test]
fn registered_spline_uses_last_offset_and_swap_preserves_draw_order() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, _) = sound_game(
        &temp,
        &[
            (0x21, &[7, 0, 1, 0, 50, 0, 48, 0, 1, 0, 10, 0, 20, 0, 0, 0]),
            (0x22, &[7, 0, 0, 0]),
            (0x23, &[0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0]),
            (0x37, &[0, 1, 0xe8, 0xfd]),
            (0x37, &[0, 2, 0xe9, 0xfd]),
            (0x56, &[0, 1, 0, 0, 7, 0]),
            (0x4a, &[]),
            (0x5d, &[0, 1, 0, 2]),
        ],
    )?;
    wait_for_message(&mut rt)?;
    let first = rt.host.engine.layers.get(ClientId(1), 0x4c55_0001).unwrap();
    let second = rt.host.engine.layers.get(ClientId(1), 0x4c55_0002).unwrap();
    assert_eq!(first.order, [0, 1]);
    assert_eq!(second.order, [0, 2]);
    assert_eq!(first.rect[..2], [0., 0.]);
    assert_eq!(second.rect[..2], [15., 30.]);
    Ok(())
}

#[test]
fn move_skip_settles_both_axes_and_printf_evaluates_on_the_worker() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut p = vec![0, 0];
    p.extend(
        "%04X %d %u"
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes),
    );
    for expr in ["#8001", "-2", "-1"] {
        p.extend((-(expr.len() as i16)).to_le_bytes());
        p.extend(expr.bytes());
        p.push(0);
    }
    let mut movement = vec![0, 1, 0, 0, 120, 0];
    movement.extend(10f32.to_le_bytes());
    movement.extend((-20f32).to_le_bytes());
    let (mut rt, _) = sound_game(
        &temp,
        &[
            (1, &[65, 31, 42, 0]),
            (0x7d, &p),
            (0x37, &[0, 1, 0xe8, 0xfd]),
            (0x3a, &movement),
            (0x4a, &[]),
            (0x3b, &[0, 1]),
        ],
    )?;
    wait_for_message(&mut rt)?;
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["printf"],
        "002a -2 4294967295"
    );
    let layer = rt.host.engine.layers.get(ClientId(1), 0x4c55_0001).unwrap();
    assert_eq!(layer.rect[..2], [15., -30.]);
    Ok(())
}

#[test]
fn vibration_reaches_only_the_first_controller_and_expires_or_stops() -> Result<()> {
    use crysirror_core::service::{ControllerInputSample, InputSourcesFrame};
    for stop in [false, true] {
        let temp = tempfile::tempdir()?;
        let mut ops: Vec<(u8, &[u8])> = vec![(0x7f, &[0, 0, 128, 63, 12, 0]), (0x30, &[3, 0])];
        if stop {
            ops.push((0x81, &[]));
        }
        ops.push((0x30, &[60, 0]));
        let (mut rt, at) = sound_game(&temp, &ops)?;
        let sample = InputSourcesFrame {
            controller_backend: true,
            controllers: [7, 12]
                .map(|id| ControllerInputSample {
                    id,
                    ..Default::default()
                })
                .to_vec(),
            ..Default::default()
        };
        let until = Instant::now() + Duration::from_secs(5);
        for pc in [22, at] {
            loop {
                rt.host.publish_input_sources(sample.clone())?;
                rt.tick(1, InputFrame::default())?;
                let inspect = rt.inspect();
                let vm = &inspect["sessions"][0]["native"];
                if vm["timer_wait"] == true && vm["pc"] == pc {
                    break;
                }
                ensure!(Instant::now() < until, "LUCA vibration timeout");
                std::thread::sleep(Duration::from_millis(1));
            }
            let motors = rt.host.controller_rumble();
            if pc == at && stop {
                assert!(motors.is_empty());
            } else {
                assert_eq!(motors.into_iter().collect::<Vec<_>>(), [(7, [45874; 2])]);
            }
        }
        rt.host.publish_input_sources(sample)?;
        rt.tick(200, InputFrame::default())?;
        assert!(rt.host.controller_rumble().is_empty());
    }
    Ok(())
}

#[test]
fn volume_ramps_music_and_persistent_effects_independently() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, at) = sound_game(
        &temp,
        &[
            (0x6b, &[161, 134, 1, 0]),
            (0x71, &[1, 233, 3, 0, 0, 2]),
            (0x71, &[16, 233, 3, 0, 0, 2]),
            (0x76, &[0, 0, 0, 0x38]), // music at half gain
            (0x76, &[1, 255, 0, 0x34, 12, 0]),
            (0x75, &[1]),
        ],
    )?;
    wait_for_audio_command(&mut rt, at)?;
    let client = ClientId(1);
    let info = rt.host.audio_info(client, 3)?.unwrap();
    assert!(info.gain_fade_frames > 0);
    assert_eq!(info.gain_target, 0.25);
    rt.tick(220, InputFrame::default())?;
    wait_for_message(&mut rt)?;
    for (ch, gain) in [(1, 0.5), (3, 0.25), (18, 1.)] {
        let info = rt.host.audio_info(client, ch)?.unwrap();
        assert_eq!(info.gain_target, gain);
        assert_eq!(info.gain_fade_frames, 0);
    }
    Ok(())
}

#[test]
fn dialog_waits_for_a_fresh_choice_and_writes_the_native_button_number() -> Result<()> {
    for (mode, select, key, answer) in [
        (0, false, buttons::ENTER, "1"),
        (0, true, buttons::SPACE, "2"),
        (0, false, buttons::MOUSE_LEFT, "2"),
        (0, false, buttons::ESCAPE, "0"),
        (2, false, buttons::ENTER, "1"),
    ] {
        let temp = tempfile::tempdir()?;
        let prompt = vec![65, 31, mode, 0, 2, 0, b'Y', 0, b'?', 0, 0, 0];
        let print = [
            0, 0, b'%', 0, b'd', 0, 0, 0, 251, 255, b'#', b'8', b'0', b'0', b'1', 0,
        ];
        let (mut rt, _) = sound_game(
            &temp,
            &[(1, &[65, 31, 9, 0]), (0x7e, &prompt), (0x7d, &print)],
        )?;
        sound_until(&mut rt, |v| v["dialog"] == true)?;
        let client = ClientId(1);
        assert!(rt.host.engine.layers.get(client, 0x4c55_0107).is_some());
        rt.tick(
            250,
            InputFrame {
                buttons_pressed: if select {
                    buttons::RIGHT
                } else {
                    buttons::MOUSE_LEFT
                },
                pointer_x: 0,
                pointer_y: 0,
                ..Default::default()
            },
        )?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["dialog"], true);
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: key,
                pointer_x: 1100,
                pointer_y: 650,
                ..Default::default()
            },
        )?;
        wait_for_message(&mut rt)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["printf"], answer);
        assert!(
            (0x4c55_0107..=0x4c55_010c).all(|id| rt.host.engine.layers.get(client, id).is_none())
        );
    }
    Ok(())
}

#[test]
fn select_uses_localized_rows_and_zero_based_results() -> Result<()> {
    use crysirror_scene::layer::Paint;
    for (steps, answer) in [(0, "0"), (1, "1"), (2, "2")] {
        let temp = tempfile::tempdir()?;
        let mut options = vec![65, 31, 255, 255, 0, 0, 0, 0];
        for text in ["一$d二$d三", "A$dB$dC$d", "甲$d乙$d丙"] {
            options.extend((text.encode_utf16().count() as u16).to_le_bytes());
            options.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        }
        options.extend([0; 4]);
        let print = [
            0, 0, b'%', 0, b'd', 0, 0, 0, 251, 255, b'#', b'8', b'0', b'0', b'1', 0,
        ];
        let (mut rt, _) = sound_game(
            &temp,
            &[(1, &[65, 31, 9, 0]), (0x28, &options), (0x7d, &print)],
        )?;
        sound_until(&mut rt, |v| v["dialog"] == true)?;
        let client = ClientId(1);
        let label = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_010a)
            .context("missing second choice")?;
        assert!(matches!(&label.paint, Paint::Text {text,..} if text=="B"));
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ESCAPE,
                ..Default::default()
            },
        )?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["dialog"], true);
        for _ in 0..steps {
            rt.tick(
                1,
                InputFrame {
                    buttons_pressed: buttons::DOWN,
                    ..Default::default()
                },
            )?;
        }
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        wait_for_message(&mut rt)?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["printf"], answer);
        assert!(
            (0x4c55_0107..=0x4c55_010c).all(|id| rt.host.engine.layers.get(client, id).is_none())
        );
    }
    Ok(())
}

#[test]
fn native_cycles_apply_while_waiting_and_keep_the_script_clock() -> Result<()> {
    use crysirror_scene::layer::Distortion;
    let temp = tempfile::tempdir()?;
    let mut arc = vec![0, 1, 60, 0, 0, 0, 104, 1];
    for f in [10f32, 20.] {
        arc.extend(f.to_le_bytes());
    }
    let (mut rt, after_draw) = sound_game(
        &temp,
        &[
            (0x37, &[0, 1, 232, 253]),
            (0x44, &arc),
            (0x37, &[0, 2, 233, 253]),
            (0x45, &[0, 2, 60, 0]),
            (0x37, &[0, 3, 232, 253]),
            (0x46, &[0, 3, 60, 0, 2, 0, 8, 0, 0, 0, 0, 0, 0, 0, 1]),
            (0x37, &[0, 4, 233, 253]),
            (0x51, &[0, 4, 1, 0, 8, 0, 120, 0, 60, 0]),
            (0x64, &[0, 4, 0]),
            (0x4a, &[]),
            (0x30, &[240, 0]),
        ],
    )?;
    // DRAW publishes this PC before the next worker job starts.
    // Sampling from timer admission would include worker latency.
    sound_until(&mut rt, |v| v["pc"] == after_draw)?;
    rt.tick(246, InputFrame::default())?;
    assert_eq!(
        rt.host
            .engine
            .layers
            .get(ClientId(1), 0x4c55_0001)
            .unwrap()
            .rect[..2],
        [-13., -30.]
    );
    rt.tick(4, InputFrame::default())?;
    let layer = |i: u32| {
        rt.host
            .engine
            .layers
            .get(ClientId(1), 0x4c55_0000 + i)
            .unwrap()
    };

    assert_eq!(layer(1).rect[..2], [-15., -30.]);
    assert!((layer(2).transform.rotate - std::f32::consts::FRAC_PI_2).abs() < 0.04);
    assert!((layer(3).rect[0] - 12.).abs() < 0.2);
    assert!(
        matches!(&layer(4).filter.as_ref().unwrap().distortion,Some(Distortion::Wave{amplitude,..}) if *amplitude>0.)
    );
    Ok(())
}

#[test]
fn finite_shakes_restore_the_resting_position_and_release_wait() -> Result<()> {
    for (op, params) in [
        (0x40, vec![0, 1, 60, 0, 2, 0, 8, 0, 0, 0]),
        (0x41, vec![0, 1, 0, 0, 5, 0]),
    ] {
        let temp = tempfile::tempdir()?;
        let (mut rt, _) = sound_game(
            &temp,
            &[
                (0x22, &[5, 0, 15, 0, 8, 0, 0, 0, 45, 0, 0, 0, 0, 0, 0, 0]),
                (0x37, &[0, 1, 232, 253]),
                (op, &params),
                (0x4a, &[]),
                (0x48, &[]),
            ],
        )?;
        sound_until(&mut rt, |v| v["pc"] == 12 + 20 + 8 + 4 + params.len() + 4)?;
        let x = |rt: &Runtime| {
            rt.host
                .engine
                .layers
                .get(ClientId(1), 0x4c55_0001)
                .unwrap()
                .rect[0]
        };
        rt.tick(250, InputFrame::default())?;
        assert!((x(&rt) - 12.).abs() < 0.1);
        rt.tick(750, InputFrame::default())?;
        wait_for_message(&mut rt)?;
        assert_eq!(x(&rt), 0.);
    }
    Ok(())
}

#[test]
fn secondary_plane_origin_extent_pend_and_scale_stay_local() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, after_draw) = sound_game(
        &temp,
        &[
            (0x55, &[255, 1, 128, 2, 104, 1]),
            (0x42, &[255, 1, 64, 1, 180, 0]),
            (0x3d, &[255, 1, 30, 0, 0, 0, 0, 0, 0, 0, 30, 0]),
            (
                0x53,
                &[
                    255, 1, 0, 0, 0, 0, 60, 0, 60, 0, 100, 0, 0, 0, 120, 0, 0, 0, 0, 0,
                ],
            ),
            (0x37, &[0, 1, 232, 253]),
            (0x4a, &[]),
            (0x30, &[240, 0]),
        ],
    )?;
    // DRAW publishes this PC before the next worker job starts.
    // Sampling from timer admission would include worker latency.
    sound_until(&mut rt, |v| v["pc"] == after_draw)?;
    rt.tick(250, InputFrame::default())?;
    let layer = rt
        .host
        .engine
        .layers
        .get(ClientId(1), 0x4c55_0051)
        .context("plane")?;
    assert_eq!(layer.rect, [0., 0., 960., 540.]);
    let t = &layer.transform;
    assert_eq!([t.pivot_x, t.pivot_y], [480., 270.]);
    assert!((t.rotate.to_degrees() - 30.).abs() < 0.1);
    assert!((t.scale_x - 1.1).abs() < 0.01 && t.scale_x == t.scale_y);
    let other = rt.host.engine.layers.get(ClientId(1), 0x4c55_0001).unwrap();
    assert_eq!(other.transform.rotate, 0.);
    assert_eq!(other.transform.scale_x, 1.);
    Ok(())
}

#[test]
fn async_music_stop_retires_only_outgoing_voices() -> Result<()> {
    for stop in [false, true] {
        let temp = tempfile::tempdir()?;
        let (mut rt, _) = sound_game(
            &temp,
            &[
                (0x6b, &[161, 134, 1, 0, 0, 0]),
                (0x6b, &[162, 134, 1, 0, 60, 0, 2, 0, 60, 1]),
                (if stop { 0x70 } else { 0x6c }, &[]),
                (0x30, &[120, 0]),
            ],
        )?;
        sound_until(&mut rt, |v| v["timer_wait"] == true)?;
        let c = ClientId(1);
        rt.tick(50, InputFrame::default())?;
        assert!(rt.host.audio_playing(c, 1)?);
        assert!(rt.host.audio_fade_in_frames(c, 1)?.unwrap() > 0);
        assert_eq!(rt.host.audio_playing(c, 28)?, !stop);
        rt.tick(1000, InputFrame::default())?;
        assert!(!rt.host.audio_playing(c, 28)?);
        assert!(rt.host.audio_playing(c, 1)?);
    }
    Ok(())
}

#[test]
fn task_string_and_profile_controls_validate_before_resuming() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (mut rt, _) = sound_game(
        &temp,
        &[
            (0x1c, b"Task::AllOut\0\x03\xff\xffX\0"),
            (0x1c, b"task::endroll\0\x02\x01\0Y\0\0\0"),
            (0x79, &998i16.to_le_bytes()),
            (0x82, &[0, 0]),
            (0x30, &[60, 0]),
        ],
    )?;
    sound_until(&mut rt, |v| v["timer_wait"] == true)?;
    for (op, args, expected) in [
        (0x1c, &b"bad\0\x02\0\0"[..], "TASKSCRVAR target"),
        (0x82, &[1, 0], "CHAR_VOLUME"),
        (0x79, &[0, 0], "0x79"),
        (2, &[1], "EQUV"),
        (0x4c, &[1], "FRAMEON"),
        (0x4d, &[1], "FRAMEOFF"),
        (0x4e, &[1], "FW"),
        (0x89, &[], "0x89"),
    ] {
        let temp = tempfile::tempdir()?;
        let (mut rt, _) = sound_game(&temp, &[(op, args), (0x30, &[60, 0])])?;
        let err = sound_until(&mut rt, |v| v["timer_wait"] == true).unwrap_err();
        assert!(format!("{err:#}").contains(expected), "{err:#}");
    }
    Ok(())
}

#[test]
fn fhd_undispatched_empty_records_keep_the_next_pc_and_report_their_location() -> Result<()> {
    for (op, name) in [
        (2, "EQUV"),
        (0x4c, "FRAMEON"),
        (0x4d, "FRAMEOFF"),
        (0x4e, "FW"),
    ] {
        let temp = tempfile::tempdir()?;
        let (mut rt, after) = sound_game(&temp, &[(op, &[]), (0x30, &[60, 0])])?;
        sound_until(&mut rt, |v| v["timer_wait"] == true)?;
        let state = rt.inspect();
        let vm = &state["sessions"][0]["native"];
        assert_eq!(
            vm["last_undispatched"],
            serde_json::json!([name, 1, after - 4])
        );
        assert_eq!(vm["pc"], after);
        assert!(!rt.host.media.has_resources());
    }
    Ok(())
}

#[test]
fn face_and_mask_use_independent_image_publications() -> Result<()> {
    let data = [
        b'C', b'Z', b'0', 0, 28, 0, 0, 0, 1, 0, 1, 0, 32, 0, 4, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1,
        0, 1, 2, 3, 128,
    ];
    for remove in [false, true] {
        let temp = tempfile::tempdir()?;
        let mut setup = vec![
            8, 0, 0x37, 0, 0, 3, 44, 1, 8, 0, 0x37, 0, 0, 4, 44, 1, 8, 0, 0x58, 0, 0, 3, 4, 1, 4,
            0, 0x4a, 0, 6, 0, 0x59, 0, 44, 1,
        ];
        if remove {
            setup.extend([6, 0, 0x59, 0, 0, 0, 6, 0, 0x58, 0, 0, 3, 4, 0, 0x4a, 0]);
        }
        let parts = common::pak(300, &["test".into()], &data);
        let mut rt = message_fixture_with_scene(&temp, false, Some(parts.0.to_vec()), &setup)?;
        wait_for_message(&mut rt)?;
        let layer = |id| rt.host.engine.layers.get(ClientId(1), id);
        let mask = layer(0x4c55_0003)
            .unwrap()
            .filter
            .as_ref()
            .and_then(|f| f.mask.as_ref());
        assert_eq!(mask.is_some(), !remove);
        assert_eq!(layer(0x4c55_010d).is_some(), !remove);
        if let Some(mask) = mask {
            assert!(mask.preserve_source_alpha);
            assert_eq!(mask.channel, crysirror_scene::layer::MaskChannel::Alpha);
            assert_eq!(layer(0x4c55_010d).unwrap().rect, [959.5, 539.5, 1., 1.]);
        }
    }
    Ok(())
}

fn movie_game(temp: &tempfile::TempDir, installed: bool) -> Result<Runtime> {
    let root = temp.path().join("game");
    let files = root.join("files");
    banks(&files)?;
    let movie = files.join("image/BGMOVIE.PAK");
    let param = files.join("PARAM.PAK");
    if installed {
        let game = std::path::PathBuf::from(
            std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
        );
        std::fs::copy(game.join("files/image/BGMOVIE.PAK"), movie)?;
        std::fs::copy(game.join("files/PARAM.PAK"), param)?;
        std::fs::copy(
            game.join("files/voice/VOICE.PAK"),
            files.join("voice/VOICE.PAK"),
        )?;
    } else {
        let clip = include_bytes!("../../crysirror-video/tests/fixtures/matte_vp9.webm");
        let mut data = b"MVT\0".to_vec();
        for n in [32u16, 32, 1920, 1080, 0, 0, 0, 0, 15, 257, 0, 0, 0] {
            data.extend(n.to_le_bytes());
        }
        data.extend((clip.len() as u32).to_le_bytes());
        data.extend(clip);
        std::fs::write(movie, &common::pak(701, &["intro1".into()], &data).0)?;
        std::fs::write(param, &common::param_pak(None).0)?;
    }
    let mut code = vec![
        4, 0, 0x1a, 0, 4, 0, 0x1b, 0, 4, 0, 0x18, 0, 6, 0, 0x82, 0, 0, 0, 17, 0, 0x77, 0, 250, 255,
    ];
    code.extend(b"intro1\0");
    code.extend([0, 3, 232, 253, 0, 6, 0, 0x30, 0, 120, 0, 4, 0, 0x19, 0]);
    std::fs::write(files.join("SCRIPT.PAK"), system::script(code)?.0)?;
    boot(&root, &temp.path().join("state"), Language::English)
}

fn check_movie_playback(installed: bool, skip: bool) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut rt = movie_game(&temp, installed)?;
    let client = ClientId(1);
    sound_until(&mut rt, |v| v["movie_wait"] == true)?;
    let until = Instant::now() + Duration::from_secs(30);
    while rt.host.engine.layers.get(client, 0x4c55_0602).is_none() {
        rt.tick(1, InputFrame::default())?;
        ensure!(Instant::now() < until, "no LUCA MOVIE first frame");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(rt.host.media_info(client, 368)?.published_frames > 0);
    assert_eq!(rt.inspect()["sessions"][0]["native"]["movie_wait"], true);
    let mut input = InputFrame::default();
    if skip {
        input.buttons_pressed = buttons::ENTER;
    }
    while rt.inspect()["sessions"][0]["native"]["movie_wait"] == true {
        rt.tick(50, input)?;
        input = InputFrame::default();
        ensure!(Instant::now() < until, "LUCA MOVIE timeout");
        std::thread::sleep(Duration::from_millis(1));
    }
    sound_until(&mut rt, |v| v["timer_wait"] == true)?;
    assert!(rt.host.engine.layers.get(client, 0x4c55_0602).is_none());
    assert!(rt.host.engine.layers.get(client, 0x4c55_0000).is_some());
    assert!(rt.host.media_info(client, 368).is_err());
    Ok(())
}

#[test]
fn foreground_movie_overrides_loop_and_commits_end_picture() -> Result<()> {
    check_movie_playback(false, false)?;
    check_movie_playback(false, true)
}

#[test]
#[ignore = "requires installed Harmonia FHD"]
fn foreground_movie_uses_installed_bank_and_character_profile() -> Result<()> {
    check_movie_playback(true, false)?;
    check_movie_playback(true, true)
}

#[test]
fn mask_and_raster_rebind_images_on_native_restore() -> Result<()> {
    use crysirror_core::path::{Mount, VfsPath};
    let temp = tempfile::tempdir()?;
    let data = [
        b'C', b'Z', b'0', 0, 28, 0, 0, 0, 1, 0, 1, 0, 32, 0, 4, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1,
        0, 1, 2, 3, 128,
    ];
    let parts = common::pak(300, &["test".into()], &data);
    let mut rt = message_fixture_with_scene(
        &temp,
        false,
        Some(parts.0.to_vec()),
        &[
            10, 0, 0x55, 0, 255, 1, 128, 2, 104, 1, 10, 0, 0x42, 0, 255, 1, 160, 0, 90, 0, 8, 0,
            0x45, 0, 255, 1, 196, 255, 8, 0, 0x37, 0, 0, 1, 44, 1, 8, 0, 0x37, 0, 0, 2, 44, 1, 8,
            0, 0x37, 0, 0, 3, 44, 1, 8, 0, 0x58, 0, 0, 1, 2, 1, 14, 0, 0x51, 0, 0, 3, 1, 0, 1, 0,
            3, 0, 60, 0, 7, 0, 0x64, 0, 0, 3, 0, 0, 4, 0, 0x4a, 0,
        ],
    )?;
    restore_font(&mut rt)?;
    rt.set_canvas_image_presenter(true);
    wait_for_message(&mut rt)?;
    let client = ClientId(1);
    let mut first = None;
    for pass in 0..2 {
        let filter = |slot: u32| {
            rt.host
                .engine
                .layers
                .get(client, 0x4c55_0000 + slot)
                .unwrap()
                .filter
                .as_ref()
                .unwrap()
        };
        let screen = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_0051)
            .context("saved screen")?;
        assert_eq!(screen.rect, [0., 0., 960., 540.]);
        assert_eq!(
            [screen.transform.pivot_x, screen.transform.pivot_y],
            [240., 135.]
        );
        let asset = &filter(1).mask.as_ref().unwrap().asset;
        assert!(filter(3).distortion.is_some());
        if pass == 0 {
            first = Some(asset.clone());
            panel_action("slots", &mut rt, buttons::F1, [0, 0])?;
            confirm_blank_quick_save(&mut rt)?;
            let bytes = rt
                .host
                .storage(client)?
                .read(&VfsPath::new(Mount::Save, "data121.dat")?)?;
            let (ticket, status) = poll_restore(&mut rt, bytes)?;
            assert_eq!(
                status,
                crysirror_core::native_restore::OriginalRestoreStatus::Ready
            );
            rt.commit_original_save_restore(client, ticket)?;
        } else {
            assert_ne!(Some(asset), first.as_ref());
            rt.tick(250, InputFrame::default())?;
            let screen = rt.host.engine.layers.get(client, 0x4c55_0051).unwrap();
            assert!((screen.transform.rotate + std::f32::consts::FRAC_PI_2).abs() < 0.001);
        }
    }
    Ok(())
}

#[test]
fn direct_script_opens_without_harmonia_files_or_saves() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("game");
    std::fs::create_dir(&root)?;
    // LB_EN MESSAGE, two terminated UTF-16 fields, control, alignment and END.
    let bytes = [
        15, 0, 0x1f, 0, 0, 0, 74, 0, 0, 0, 69, 0, 0, 0, 5, 0, 4, 0, 0x18, 0,
    ];
    let pak = common::pak(31, &["opening".into()], &bytes);
    std::fs::write(root.join("Scenario.Pak"), &pak.0)?;
    let state = temp.path().join("state");
    let mut rt = boot_config(
        &root,
        &state,
        serde_json::json!({
            "font":"default","language":"en",
            "scenario":{"dialect":"lb_en","entry":"opening","archive":"scenario.pak"}
        }),
    )?;
    wait_for_message(&mut rt)?;
    assert!(!state.join("game/data000.info").exists());
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_LB_EN with the Win32 English edition"]
fn lb_en_installation_runs_battles_movie_choice_and_mgna() -> Result<()> {
    let root = std::path::PathBuf::from(
        std::env::var_os("CRYSIRROR_TEST_LB_EN").context("LB_EN installation")?,
    );
    let tmp = tempfile::tempdir()?;
    let mut rt = boot_config(
        &root,
        tmp.path(),
        serde_json::json!({
            "language":"en","font":"default","scenario":{"dialect":"lb_en","entry":"SEEN0513"}
        }),
    )?;
    wait_for_message(&mut rt)?;
    let state = rt.inspect();
    let native = &state["sessions"][0]["native"];
    assert_eq!(native["dialect"], "lb_en");
    assert!(native["error"].is_null());
    assert_eq!(native["chapter"], 1);
    assert_eq!(native["pc"], 8730);
    let mut count = 1;
    let mut last = 8730;
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut voiced = false;
    let mut battle_frames = 0;
    let mut entered = false;
    let mut resumed = false;
    let mut calendar = false;
    let mut encounters = 0;
    let mut next_day = false;
    let mut choice_step = 0;
    let mut meigen = 0;
    let mut in_meigen = false;
    let mut mission = false;
    let mut info_step = 0;
    let mut meters = false;
    let mut result = None;
    let mut resumed_after_game = false;
    let mut branch = false;
    let mut third_day = false;
    let mut practice = std::collections::BTreeSet::new();
    let (mut popup, mut results) = (false, false);
    let mut merged = false;
    let mut after_mission = false;
    let mut movie = false;
    let mut was_active = false;
    let mut hit = false;
    loop {
        let s = rt.inspect();
        let n = &s["sessions"][0]["native"];
        ensure!(n["error"].is_null(), "LB_EN player error at {last}");
        if n["battle_vs"] == true {
            battle_frames += 1;
            hit |= rt
                .host
                .audio_info(ClientId(1), 23)?
                .is_some_and(|a| a.source_peak > 0.);
        }
        if n["battle"] == true {
            entered = true;
        }
        if entered && !resumed && n["battle"] == false && n["chapter"] == 1 && n["input"] == true {
            assert_eq!(n["pc"], 33228);
            assert_eq!(count, 117);
            resumed = true;
        }
        if !was_active && n["battle"] == true {
            encounters += 1;
        }
        was_active = n["battle"] == true;
        calendar |= n["calendar"] == true;
        if n["meigen"] == true && !in_meigen {
            assert_eq!(
                n["pc"],
                [92832, 95508, 98416, 101086, 101910, 103916, 104518][meigen]
            );
            meigen += 1;
        }
        in_meigen = n["meigen"] == true;
        if n["mission"] == true {
            if !mission {
                assert_eq!(n["pc"], 113720);
            }
            assert_eq!(meigen, 7);
            mission = true;
        }
        if !next_day && n["chapter"] == 2 && n["input"] == true && n["revealing_text"] == false {
            assert!(calendar);
            assert_eq!(encounters, 2);
            assert_eq!(count, 225);
            assert_eq!(n["pc"], 170);
            next_day = true;
        }
        ensure!(
            Instant::now() < deadline,
            "LB_EN timeout after {count} messages at {last}, chapter {} PC {} battle {} practice {}",
            n["chapter"],
            n["pc"],
            n["battle"],
            n["practice"]
        );
        voiced |= rt
            .host
            .audio_info(ClientId(1), 0)?
            .is_some_and(|a| a.source_peak > 0.);
        let pressed = if n["movie_wait"] == true {
            if rt.host.media_info(ClientId(1), 368)?.published_frames > 0 {
                movie = true;
                buttons::ENTER
            } else {
                0
            }
        } else if n["mgna"]["phase"] == "intro" {
            assert!(third_day);
            assert_eq!(n["pc"], 14254);
            buttons::ENTER
        } else if n["mgna"]["phase"] == "timing" {
            let left = n["mgna"]["levels"][0].as_u64().unwrap();
            if left > 100 {
                meters = true;
                buttons::ENTER
            } else {
                0
            }
        } else if n["mgna"]["phase"] == "result" {
            assert!(meters);
            assert_eq!(n["pc"], 14686);
            result = Some(n["mgna"]["result"].as_u64().context("MgNA score")? as usize);
            0
        } else if n["popup"] == true {
            popup |= n["pc"] == 148688;
            buttons::ENTER
        } else if n["training_results"] == true {
            assert_eq!(n["pc"], 150474);
            results = true;
            buttons::ENTER
        } else if n["practice"].is_object() {
            let state = &n["practice"];
            let id = state["drill"].as_u64().unwrap();
            if state["hits"] == 1 {
                practice.insert(id);
            }
            if state["ready"] == true
                || (state["swung"] == false && state["elapsed"].as_u64().unwrap() >= 60)
            {
                buttons::ENTER
            } else {
                0
            }
        } else if third_day && (n["dialog"] == true || n["info_select"].is_number()) {
            buttons::ENTER
        } else if n["info_select"].is_number() {
            assert_eq!(n["pc"], 152302);
            match info_step {
                0 => {
                    assert_eq!(n["info_select"], 0);
                    info_step = 1;
                    buttons::RIGHT
                }
                1 => {
                    assert_eq!(n["info_select"], 1);
                    info_step = 2;
                    buttons::ENTER
                }
                _ => 0,
            }
        } else if n["dialog"] == true && mission {
            assert_eq!(n["pc"], 119226);
            buttons::ENTER
        } else if n["dialog"] == true {
            assert!(movie);
            assert_eq!(n["chapter"], 2);
            assert_eq!(n["pc"], 28708);
            choice_step += 1;
            if choice_step == 1 {
                buttons::DOWN
            } else {
                buttons::ENTER
            }
        } else if n["input"] == true && n["revealing_text"] == false {
            if choice_step == 2 {
                assert_eq!(n["pc"], 43296);
                choice_step = 3;
            }
            if mission && !after_mission {
                assert_eq!(n["pc"], 113730);
                after_mission = true;
            }
            if !third_day && n["chapter"] == 3 {
                assert_eq!(n["pc"], 218);
                assert_eq!(info_step, 2);
                assert!(encounters >= 3);
                third_day = true;
            }
            let pc = n["pc"].as_u64().context("LB_EN PC")?;
            if let Some(score) = result {
                if !resumed_after_game {
                    assert_eq!(pc, 14696);
                    resumed_after_game = true;
                }
                if pc > 14830 && !branch {
                    assert_eq!(pc, [14852, 15818, 19224, 20984, 20984][score]);
                    branch = true;
                }
                if pc >= 23074 && !merged {
                    assert!(branch);
                    assert_eq!(pc, 23284);
                    merged = true;
                }
                if pc >= 150582 && n["chapter"] == 3 {
                    assert!(
                        popup && results,
                        "missing Popup or PtParameterUp at {pc} ({popup}, {results})"
                    );
                    assert_eq!(practice.into_iter().collect::<Vec<_>>(), [0, 10, 11, 12]);
                    break;
                }
            }
            if pc != last {
                count += 1;
                last = pc;
            }
            buttons::ENTER
        } else {
            0
        };
        rt.tick(
            80,
            InputFrame {
                buttons_pressed: pressed,
                ..Default::default()
            },
        )
        .with_context(|| {
            format!(
                "LB_EN after {count} messages at {last} {}",
                rt.inspect()["media"]
            )
        })?;
        std::thread::sleep(Duration::from_millis(1));
    }
    ensure!(resumed && battle_frames > 0 && hit, "BattleVS missing");
    assert!(next_day && movie && choice_step == 3 && meigen == 7);
    ensure!(voiced, "LB_EN opening speech missing");
    Ok(())
}

#[test]
fn lb_en_screen_and_caption_quakes_do_not_wait_for_draw() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("game");
    std::fs::create_dir(&root)?;
    let mut code = vec![];
    for plane in [0, 9] {
        code.extend([14, 0, 0x4d, 0, 255, plane, 1, 60, 0, 200, 0, 0, 3, 1]);
    }
    code.extend([
        15, 0, 0x1f, 0, 0, 0, 74, 0, 0, 0, 69, 0, 0, 0, 5, 0, 4, 0, 0x18, 0,
    ]);
    let pak = common::pak(31, &["opening".into()], &code);
    std::fs::write(root.join("SCRIPT.PAK"), &pak.0)?;
    let mut rt = boot_config(
        &root,
        &temp.path().join("state"),
        serde_json::json!({
            "font":"default","language":"en","scenario":{"dialect":"lb_en","entry":"opening"}
        }),
    )?;
    wait_for_message(&mut rt)?;
    let y = |rt: &Runtime, id| {
        rt.host
            .engine
            .layers
            .get(ClientId(1), id)
            .map(|l| l.rect[1])
    };
    let mut moved = false;
    let mut observed = vec![];
    for _ in 0..12 {
        rt.tick(50, InputFrame::default())?;
        moved |= y(&rt, 0x4c55_0500).is_some_and(|v| v.abs() > 1.);
        observed.push([y(&rt, 0x4c55_0100).unwrap(), y(&rt, 0x4c55_0101).unwrap()]);
    }
    assert!(moved);
    for _ in 0..15 {
        rt.tick(200, InputFrame::default())?;
    }
    assert!(y(&rt, 0x4c55_0500).is_none());
    let rest = [y(&rt, 0x4c55_0100).unwrap(), y(&rt, 0x4c55_0101).unwrap()];
    assert!(observed.iter().any(|v| (v[0] - rest[0]).abs() > 1.));
    for pos in observed {
        assert!(((pos[0] - rest[0]) - (pos[1] - rest[1])).abs() < 0.01);
    }
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_LB_EN with the Win32 English edition"]
fn lb_en_installation_weapon_reels_sight_and_popup_cleanup() -> Result<()> {
    let source = std::path::PathBuf::from(std::env::var("CRYSIRROR_TEST_LB_EN")?);
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("game");
    std::fs::create_dir(&root)?;
    std::fs::copy(source.join("files/BATTLE.PAK"), root.join("BATTLE.PAK"))?;
    let mut code = vec![];
    let mut emit = |op: u8, body: &[u8]| {
        code.extend([4 + body.len() as u8, 0, op, 0]);
        code.extend(body);
        code.resize(code.len().next_multiple_of(2), 0);
    };
    for (id, n) in [
        (6254u16, 2u16),
        (6255, 1),
        (22122, 3),
        (22123, 4),
        (22152, 5),
    ] {
        emit(1, &[id.to_le_bytes(), n.to_le_bytes()].concat());
    }
    for sel in [1u16, 10, 500, u16::MAX] {
        emit(0x5c, &sel.to_le_bytes());
    }
    for (mode, label) in [(4, 65), (5, 66)] {
        emit(0x5a, &[1, 0, mode, 0, 0, 0, label, 0, 0, 0, label, 0, 0, 0]);
        emit(0x27, &[30, 0]);
    }
    emit(0x5a, &[1, 0, 5, 0]);
    emit(0x1f, &[0, 0, 74, 0, 0, 0, 69, 0, 0, 0, 5]);
    emit(0x18, &[]);
    let pak = common::pak_rows(31, &["opening".into(), "_TASK".into()], |i| {
        if i == 0 { &code } else { b"task::Popup\0" }
    });
    std::fs::write(root.join("SCRIPT.PAK"), &pak.0)?;
    let mut rt = boot_config(
        &root,
        &tmp.path().join("state"),
        serde_json::json!({
            "font":"default","language":"en","scenario":{"dialect":"lb_en","entry":"opening"}
        }),
    )?;
    let mut reels = false;
    let mut sight = false;
    let mut popup = false;
    for _ in 0..2000 {
        let state = rt.inspect();
        let n = &state["sessions"][0]["native"];
        let layer = |id| rt.host.engine.layers.get(ClientId(1), id).is_some();
        reels |= layer(0x4c55_4100 + 64 + 30);
        sight |= layer(0x4c55_4100 + 64 + 4);
        popup |= layer(0x4c55_4001);
        if n["input"] == true {
            assert!(reels && sight && popup);
            assert!(!layer(0x4c55_4100 + 64) && !layer(0x4c55_4001));
            return Ok(());
        }
        rt.tick(
            80,
            InputFrame {
                buttons_pressed: if n["battle"] == true {
                    buttons::ENTER
                } else {
                    0
                },
                ..Default::default()
            },
        )?;
        std::thread::sleep(Duration::from_millis(1));
    }
    anyhow::bail!("reels={reels} sight={sight} popup={popup}")
}

#[test]
fn lb_en_accessory_dialog_skips_empty_slots_and_preserves_row_numbers() -> Result<()> {
    use crysirror_scene::layer::Paint;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("game");
    std::fs::create_dir(&root)?;
    let mut code = vec![];
    for (id, n) in [(6411u16, 1u16), (6426, 141), (6441, 2)] {
        code.extend([8, 0, 1, 0]);
        code.extend(id.to_le_bytes());
        code.extend(n.to_le_bytes());
    }
    code.extend([14, 0, 0x5e, 0, 0x71, 0x17, 0, 0, 0, 0, 1, 0, 65, 0]);
    // IFN skips the message when the result is not the third native slot.
    let condition = b"(#6001==2)\0";
    code.extend([(8 + condition.len()) as u8, 0, 0x12, 0]);
    code.extend(condition);
    let end = (code.len() + 4).next_multiple_of(2) + 16;
    code.extend((end as u32).to_le_bytes());
    code.resize(code.len().next_multiple_of(2), 0);
    code.extend([
        15, 0, 0x1f, 0, 0, 0, 74, 0, 0, 0, 69, 0, 0, 0, 5, 0, 4, 0, 0x18, 0,
    ]);
    let mut table = vec![0, 0, 0x5b, 1, 1, 0, 0, 0, 0, 0];
    for _ in 0..142 {
        table.extend([0, 0, 0, 74, 0, 0, 0, 69, 0, 0, 0]);
    }
    table.extend([4, 0, 0x18, 0]);
    let pak = common::pak_rows(31, &["opening".into(), "SEEN8500".into()], |i| {
        if i == 0 { &code } else { &table }
    });
    std::fs::write(root.join("SCRIPT.PAK"), &pak.0)?;
    let mut rt = boot_config(
        &root,
        &tmp.path().join("state"),
        serde_json::json!({
            "font":"default","language":"en","scenario":{"dialect":"lb_en","entry":"opening"}
        }),
    )?;
    sound_until(&mut rt, |v| v["dialog"] == true)?;
    let label = rt
        .host
        .engine
        .layers
        .get(ClientId(1), 0x4c55_010e)
        .context("cancel row")?;
    assert!(matches!(&label.paint,Paint::Text{text,..} if text=="Cancel"));
    for key in [buttons::DOWN, buttons::ENTER] {
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: key,
                ..Default::default()
            },
        )?;
    }
    wait_for_message(&mut rt)?;
    Ok(())
}

#[test]
fn lb_en_anime_lifetime_and_wait() -> Result<()> {
    anime_sequence(None)
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_LB_EN with original OTHCG.PAK"]
fn lb_en_installation_anime() -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var("CRYSIRROR_TEST_LB_EN")?);
    anime_sequence(Some(&root.join("files/OTHCG.PAK")))
}

fn anime_sequence(original: Option<&Path>) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("game");
    std::fs::create_dir(&root)?;
    let archive = root.join("OTHCG.PAK");
    if let Some(original) = original {
        std::fs::copy(original, archive)?;
    } else {
        let mut frame = vec![b'C', b'Z', b'0', 0, 28, 0, 0, 0, 4, 0, 4, 0, 32];
        frame.resize(28, 0);
        frame[14] = 3;
        frame[20..28].copy_from_slice(&[4, 0, 4, 0, 4, 0, 4, 0]);
        frame.resize(28 + 4 * 4 * 4, 255);
        let mut sheet = frame.clone();
        for at in [10, 22, 26] {
            sheet[at..at + 2].copy_from_slice(&512u16.to_le_bytes());
        }
        sheet.resize(28 + 4 * 512 * 4, 255);
        let names = (25671..=25990).map(|i| format!("a{i}")).collect::<Vec<_>>();
        std::fs::write(
            archive,
            &common::pak_rows(25671, &names, |i| if i < 299 { &sheet } else { &frame }).0,
        )?;
    }
    let mut code = vec![];
    let mut task = |body: &[u8]| {
        code.extend([6 + body.len() as u8, 0, 0x5a, 0, 1, 0]);
        code.extend(body);
        code.resize(code.len().next_multiple_of(2), 0);
    };
    for pass in 0..2 {
        let load = [
            1, 149i16, -80, 25972, 128, 100, 25971, 255, 100, 25970, 128, 100,
        ]
        .map(i16::to_le_bytes)
        .concat();
        task(&load);
        if pass == 0 {
            task(&[2, 0, 200, 0, 128, 2, 104, 1, 12, 0, 2, 0]);
            task(&[3, 0, 44, 1]);
            task(&[4, 0, 0, 30, 0, 255, 150, 0, 0, 50, 0]);
        }
        task(&[0, 0]);
        task(&[255, 255]);
    }
    for base in [25985u16, 25988] {
        code.extend([8, 0, 0x5a, 0, 2, 0]);
        code.extend(base.to_le_bytes());
        code.extend([6, 0, 0x27, 0, 120, 0]);
    }
    for args in [
        &[200, 0, 1, 2, 0, 128, 255][..],
        &[200, 0, 0, 2],
        &[200, 0, 75, 3, 0],
        &[200, 0, 76, 3, 2],
        &[200, 0, 0],
    ] {
        code.extend([6 + args.len() as u8, 0, 0x5a, 0, 3, 0]);
        code.extend(args);
        code.resize(code.len().next_multiple_of(2), 0);
    }
    code.extend([6, 0, 0x27, 0, 18, 0]);
    code.extend([
        15, 0, 0x1f, 0, 0, 0, 74, 0, 0, 0, 69, 0, 0, 0, 5, 0, 4, 0, 0x18, 0,
    ]);
    let pak = common::pak_rows(31, &["opening".into(), "_TASK".into()], |i| {
        if i == 0 {
            &code
        } else {
            b"task::Anime\0task::Densen\0task::Moji\0"
        }
    });
    std::fs::write(root.join("SCRIPT.PAK"), &pak.0)?;
    let mut rt = boot_config(
        &root,
        &temp.path().join("state"),
        serde_json::json!({
            "font":"default","language":"en","scenario":{"dialect":"lb_en","entry":"opening"}
        }),
    )?;
    let (mut zoom, mut reset, mut faded) = (false, false, false);
    let (mut stagger, mut spin) = (false, false);
    let (mut rows, mut pair, mut reverse) = (0u16, false, false);
    for _ in 0..3000 {
        rt.tick(10, InputFrame::default())?;
        let id = 0x4c55_4200;
        let base = 0x4c55_4300;
        let moji = 0x4c55_4400;
        if let Some(line) = rt.host.engine.layers.get(ClientId(1), moji + 1) {
            let row = (line.uv.unwrap()[1] * 16.) as u16;
            if rt.host.engine.layers.get(ClientId(1), moji).is_some() {
                reverse |= rows == u16::MAX && row < 15;
                rows |= 1 << row;
            }
            if let Some(bottom) = rt.host.engine.layers.get(ClientId(1), moji + 2) {
                assert_eq!(row, 15);
                pair |= bottom.opacity == 255 && bottom.uv.unwrap()[1] == 15. / 16.;
            }
        }
        if let Some(first) = rt.host.engine.layers.get(ClientId(1), base) {
            let second = rt.host.engine.layers.get(ClientId(1), base + 1).unwrap();
            let third = rt.host.engine.layers.get(ClientId(1), base + 2).unwrap();
            stagger |= first.opacity > second.opacity
                && second.opacity > third.opacity
                && first.transform.scale_x == 1.5;
            spin |=
                first.transform.rotate > 3. && third.opacity > 0 && first.transform.scale_x == 2.;
        }
        if let Some(layer) = rt.host.engine.layers.get(ClientId(1), id) {
            if layer.transform.rotate != 0. {
                assert!((layer.transform.rotate - 30f32.to_radians()).abs() < 0.001);
                zoom |= layer.transform.scale_x > 1.5;
                faded |= zoom && layer.opacity == 0;
            } else {
                assert_eq!(layer.transform.scale_x, 1.);
                reset |= layer.opacity == 255;
            }
        }
        if rt.inspect()["sessions"][0]["native"]["input"] == true {
            assert!(
                zoom && reset && faded && stagger && spin,
                "zoom={zoom} reset={reset} faded={faded} stagger={stagger} spin={spin}"
            );
            assert!(
                pair && reverse,
                "pair={pair} reverse={reverse} rows={rows:x}"
            );
            for first in [base, moji] {
                assert!(
                    (0..3).all(|i| rt.host.engine.layers.get(ClientId(1), first + i).is_none())
                );
            }
            assert!(rt.host.engine.layers.get(ClientId(1), id).is_none());
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    anyhow::bail!("Anime sequence did not release its wait")
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_LB_EN"]
fn lb_en_installation_named_scenes() -> Result<()> {
    use crysirror_core::service::MemoryAssetReader;
    use crysirror_luca::profile::Dialect;
    use crysirror_resource::{DecodeContext, read_all};
    use std::{collections::BTreeSet, sync::Arc};
    let source = std::path::PathBuf::from(std::env::var("CRYSIRROR_TEST_LB_EN")?).join("files");
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("game");
    std::fs::create_dir(&root)?;
    let d = Dialect::named("lb_en")?;
    let cx = DecodeContext::new(ClientId(1));
    let bank = d.open_archive(
        Arc::new(MemoryAssetReader(
            std::fs::read(source.join("SCRIPT.PAK"))?.into(),
        )),
        &cx,
    )?;
    let table = read_all(
        &*bank.open(bank.resolve("_task").context("_TASK")?, &cx)?,
        1 << 20,
    )?;
    let names = table
        .split(|b| *b == 0)
        .map(std::str::from_utf8)
        .collect::<Result<Vec<_>, _>>()?;
    // This standalone task sequence skips the story prologue. Supply the
    // two player-name references used by _SAYAVOICE before entering a task.
    let mut code = vec![
        10, 0, 0x19, 0, 1, 0, 74, 0, 0, 0, 10, 0, 0x19, 0, 2, 0, 69, 0, 0, 0, 10, 0, 0x0b, 0, 1, 0,
        1, 0, 2, 0,
    ];
    let mut visited = BTreeSet::new();
    let mut seen_names = BTreeSet::new();
    let mut offsets = std::collections::BTreeMap::new();
    for (id, v) in [(6073u16, 3u16), (6074, 0), (6076, 1), (8003, 680)] {
        code.extend([8, 0, 1, 0]);
        code.extend(id.to_le_bytes());
        code.extend(v.to_le_bytes());
    }
    for row in bank.entries().iter().filter(|r| {
        r.path.len() == 8
            && r.path.starts_with("SEEN")
            && r.path.as_bytes()[4..].iter().all(u8::is_ascii_digit)
    }) {
        let bytes = read_all(&*bank.open(row.id, &cx)?, 4 << 20)?;
        let mut pc = 0;
        while pc < bytes.len() {
            let raw = d.record(&bytes, pc)?;
            pc = raw.next;
            if raw.opcode != 0x5a {
                continue;
            }
            let body = raw.operands;
            let name = names[usize::from(u16::from_le_bytes([body[0], body[1]])) - 1];
            if matches!(
                name,
                "task::Calender"
                    | "task::Meigen"
                    | "task::InfoSelect"
                    | "task::Popup"
                    | "task::Mission"
                    | "task::Densen"
                    | "task::Anime"
                    | "task::Moji"
                    | "task::PtParameterUp"
                    | "task::MgNA"
                    | "task::BattleVS"
            ) {
                continue;
            }
            if !visited.insert(body.to_vec()) {
                continue;
            }
            seen_names.insert(name);
            offsets.insert(code.len(), (name, row.id, raw.pc));
            code.extend((4 + body.len() as u16).to_le_bytes());
            code.extend([0x5a, 0]);
            code.extend(body);
            code.resize(code.len().next_multiple_of(2), 0);
        }
    }
    assert_eq!((seen_names.len(), visited.len()), (57, 581));
    code.extend([
        15, 0, 0x1f, 0, 0, 0, 74, 0, 0, 0, 69, 0, 0, 0, 5, 0, 4, 0, 0x18, 0,
    ]);
    let captions = read_all(
        &*bank.open(bank.resolve("_SAYAVOICE").context("_SAYAVOICE")?, &cx)?,
        1 << 20,
    )?;
    let pak = common::pak_rows(
        31,
        &["opening".into(), "_TASK".into(), "_SAYAVOICE".into()],
        |i| match i {
            0 => &code,
            1 => &table,
            _ => &captions,
        },
    );
    std::fs::write(root.join("SCRIPT.PAK"), &pak.0)?;
    for name in ["GM.PAK", "BATTLE.PAK", "OTHCG.PAK"] {
        std::fs::copy(source.join(name), root.join(name))?;
    }
    // VOICE0 is several gigabytes. Mount it read-only through the
    // test asset root without duplicating it on the same volume.
    for name in ["VOICE0.PAK", "VOICE2.PAK"] {
        if std::fs::hard_link(source.join(name), root.join(name)).is_err() {
            std::fs::copy(source.join(name), root.join(name))?;
        }
    }
    for lang in ["en", "ja"] {
        let mut rt = boot_config(
            &root,
            &temp.path().join(lang),
            serde_json::json!({"font":"default","language":lang,"scenario":{"dialect":"lb_en","entry":"opening"}}),
        )?;
        let deadline = Instant::now() + Duration::from_secs(200);
        let mut spoken = false;
        loop {
            let pc = rt.inspect()["sessions"][0]["native"]["pc"]
                .as_u64()
                .unwrap_or(0) as usize;
            let at = offsets.range(..=pc).last();
            ensure!(
                Instant::now() < deadline,
                "named scene timeout {lang} {at:?}"
            );
            let voice_task = at.is_some_and(|(_, (name, _, _))| *name == "task::Tnr");
            rt.tick(
                if voice_task { 50 } else { 1000 },
                InputFrame {
                    buttons_pressed: buttons::ESCAPE,
                    ..Default::default()
                },
            )
            .with_context(|| format!("scene {lang} {at:?}"))?;
            if voice_task {
                spoken |= rt
                    .host
                    .audio_info(ClientId(1), 17)?
                    .is_some_and(|info| info.source_peak > 0.);
            }
            if rt.inspect()["sessions"][0]["native"]["input"] == true {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        ensure!(spoken, "missing Tnr speech for {lang}");
    }
    Ok(())
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_LB_EN"]
fn lb_en_installation_match() -> Result<()> {
    let root = std::path::PathBuf::from(std::env::var("CRYSIRROR_TEST_LB_EN")?);
    let tmp = tempfile::tempdir()?;
    let mut rt = boot_config(
        &root,
        tmp.path(),
        serde_json::json!({"language":"en","font":"default","scenario":{"dialect":"lb_en","entry":"SEEN8030"}}),
    )?;
    let deadline = Instant::now() + Duration::from_secs(240);
    let mut played = false;
    let mut tactics = false;
    loop {
        let state = rt.inspect();
        let n = &state["sessions"][0]["native"];
        let (entry, pc) = (
            n["chapter"].as_u64().unwrap_or_default(),
            n["pc"].as_u64().unwrap_or_default(),
        );
        played |= entry == 103 && pc > 3000;
        tactics |= entry == 111 && n["dialog"] == true;
        // SEEN8030 draws the cleared scoreboard and waits before FARRETURN.
        if entry == 103 && (2750..2769).contains(&pc) {
            ensure!(played && tactics, "match ended without play or tactics");
            return Ok(());
        }
        ensure!(
            n["error"].is_null() && Instant::now() < deadline,
            "match {entry} {pc} {:?}",
            n["error"]
        );
        rt.tick(
            500,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )
        .with_context(|| format!("match {entry} {pc}"))?;
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_LB_EN with GM.PAK"]
fn lb_en_installation_match_concession() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("game");
    std::fs::create_dir(&root)?;
    let original = std::path::PathBuf::from(std::env::var("CRYSIRROR_TEST_LB_EN")?);
    std::fs::copy(original.join("files/GM.PAK"), root.join("GM.PAK"))?;
    let mut code = vec![];
    for (id, value) in [(1012u16, 1u16), (20001, 0)] {
        code.extend([8, 0, 1, 0]);
        code.extend(id.to_le_bytes());
        code.extend(value.to_le_bytes());
    }
    // Take a checkpoint. Reaching the final message requires returning
    // through that checkpoint with the confirmed concession flag set.
    code.extend([8, 0, 0x5a, 0, 1, 0, 0xe6, 3]);
    let condition = b"(#20001==0)\0";
    code.extend([(8 + condition.len()) as u8, 0, 0x12, 0]);
    code.extend(condition);
    let target = (code.len() + 4).next_multiple_of(2) + 12 + 4;
    code.extend((target as u32).to_le_bytes());
    code.resize(code.len().next_multiple_of(2), 0);
    code.extend([12, 0, 0x5a, 0, 1, 0, 10, 0, b'1', 0, b'0', 0, 4, 0, 0x18, 0]);
    code.extend([
        15, 0, 0x1f, 0, 0, 0, 74, 0, 0, 0, 69, 0, 0, 0, 5, 0, 4, 0, 0x18, 0,
    ]);
    let pak = common::pak_rows(31, &["opening".into(), "_TASK".into()], |i| {
        if i == 0 { &code } else { b"task::Gm\0" }
    });
    std::fs::write(root.join("SCRIPT.PAK"), &pak.0)?;
    let mut rt = boot_config(
        &root,
        &tmp.path().join("state"),
        serde_json::json!({"language":"en","font":"default","scenario":{"dialect":"lb_en","entry":"opening"}}),
    )?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let client = ClientId(1);
    const BOARD: u32 = 0x4c56_0000 + 66 * 512;
    const PROMPT: u32 = 0x4c56_0000 + 85 * 512;
    while rt.host.engine.layers.get(client, BOARD).is_none() {
        ensure!(
            Instant::now() < deadline,
            "match checkpoint skipped the board"
        );
        rt.tick(1, InputFrame::default())?;
        std::thread::sleep(Duration::from_millis(1));
    }
    for (key, prompt) in [
        (buttons::ESCAPE, true),
        (buttons::ESCAPE, false),
        (buttons::ESCAPE, true),
        (buttons::ENTER, false),
    ] {
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: key,
                ..Default::default()
            },
        )?;
        assert_eq!(rt.host.engine.layers.get(client, PROMPT).is_some(), prompt);
    }
    wait_for_message(&mut rt)?;
    assert!(rt.host.engine.layers.get(client, BOARD).is_none());
    Ok(())
}

#[test]
fn lb_en_select_keeps_source_rows_and_has_a_separate_timeout_answer() -> Result<()> {
    for (key, expected) in [(buttons::ENTER, 2), (0, 3)] {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("game");
        std::fs::create_dir(&root)?;
        let mut code = vec![8, 0, 1, 0, 0x72, 0x17, 1, 0];
        let mut select = vec![0, 0, 0x21, 0, 0x71, 0x17, 3, 0, 1, 0, 0, 0];
        for _ in 0..2 {
            select.extend(
                "[(#6002==0),]hidden$d[,(#6002==1)]locked$d$S024visible"
                    .encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_le_bytes),
            );
        }
        select.extend([1, 0, 4, 0, 0, 0]);
        let size = select.len() as u16;
        select[..2].copy_from_slice(&size.to_le_bytes());
        code.extend(select);
        let condition = format!("(#6001=={expected})\0");
        code.extend([(8 + condition.len()) as u8, 0, 0x12, 0]);
        code.extend(condition.bytes());
        let end = (code.len() + 4).next_multiple_of(2) + 16;
        code.extend((end as u32).to_le_bytes());
        code.resize(code.len().next_multiple_of(2), 0);
        code.extend([
            15, 0, 0x1f, 0, 0, 0, 74, 0, 0, 0, 69, 0, 0, 0, 5, 0, 4, 0, 0x18, 0,
        ]);
        let pak = common::pak(31, &["opening".into()], &code);
        std::fs::write(root.join("SCRIPT.PAK"), &pak.0)?;
        let mut rt = boot_config(
            &root,
            &tmp.path().join("state"),
            serde_json::json!({"language":"en","font":"default","scenario":{"dialect":"lb_en","entry":"opening"}}),
        )?;
        sound_until(&mut rt, |v| v["dialog"] == true)?;
        rt.tick(1500, InputFrame::default())?;
        rt.tick(1499, InputFrame::default())?;
        assert_eq!(rt.inspect()["sessions"][0]["native"]["dialog"], true);
        rt.tick(
            if key == 0 { 1 } else { 0 },
            InputFrame {
                buttons_pressed: key,
                ..Default::default()
            },
        )?;
        wait_for_message(&mut rt)?;
    }
    Ok(())
}

#[test]
fn lb_en_secondary_move_frame_and_log_reach_the_player() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("game");
    std::fs::create_dir(&root)?;
    let mut frame = vec![b'C', b'Z', b'0', 0, 28, 0, 0, 0, 4, 0, 4, 0, 32];
    frame.resize(28, 0);
    frame[14] = 3;
    frame[20..28].copy_from_slice(&[4, 0, 4, 0, 4, 0, 4, 0]);
    frame.resize(28 + 64, 255);
    let id = 25201u16;
    let [lo, hi] = id.to_le_bytes();
    std::fs::write(
        root.join("OTHCG.PAK"),
        &common::pak(id.into(), &["image".into()], &frame).0,
    )?;
    for clear in [false, true] {
        let mut code = vec![];
        let mut emit = |op, data: &[u8]| {
            code.extend([4 + data.len() as u8, 0, op, 0]);
            code.extend(data);
            code.resize(code.len().next_multiple_of(2), 0);
        };
        emit(0x2c, &[1, 0, lo, hi, 0, 0, 128, 2, 208, 2]);
        emit(0x30, &[1, 0, 0, 12, 0, 7, 0, 253, 255]);
        emit(0x3e, &[]);
        emit(0x42, &[lo, hi, 111, 2]);
        if clear {
            emit(0x42, &[0, 0]);
            emit(0x30, &[1, 0, 0, 0, 0, 0, 128]);
        }
        emit(0x23, &[0, 0, 74, 0, 0, 0, 69, 0, 0, 0]);
        emit(0x24, &[]);
        emit(0x23, &[0, 0, 75, 0, 0, 0, 70, 0, 0, 0]);
        emit(0x25, &[]);
        emit(0x5f, &[]);
        emit(0x1f, &[0, 0, 65, 0, 0, 0, 66, 0, 0, 0, 5]);
        emit(0x18, &[]);
        let pak = common::pak(31, &["opening".into()], &code);
        std::fs::write(root.join("SCRIPT.PAK"), &pak.0)?;
        let mut rt = boot_config(
            &root,
            &temp.path().join(format!("state{clear}")),
            serde_json::json!({
                "font":"default","language":"en","scenario":{"dialect":"lb_en","entry":"opening"}
            }),
        )?;
        wait_for_message(&mut rt)?;
        let client = ClientId(1);
        let layer = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_000a)
            .context("image")?;
        assert_eq!(layer.rect, [957., 537., 6., 6.]);
        assert_eq!(
            layer
                .transform
                .pose_offset
                .as_ref()
                .context("MOVE2")?
                .translation,
            if clear {
                [960., 1080., 0.]
            } else {
                [10., -4., 0.]
            }
        );
        let fw = rt.host.engine.layers.get(client, 0x4c56_0000 + 60 * 512);
        if clear {
            assert!(fw.is_none());
        } else {
            let fw = fw.context("FW")?;
            assert_eq!(fw.opacity, 111);
            assert_eq!([fw.transform.scale_x, fw.transform.scale_y], [1., -1.]);
            assert_eq!(fw.rect, [0., 780., 6., 6.]);
        }
        review_key(&mut rt, buttons::PAGE_UP)?;
        let layer = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_0104)
            .context("log was lost after UNDO_CLEAR")?;
        assert!(
            matches!(&layer.paint,crysirror_scene::layer::Paint::Text{text,..} if text.starts_with("2 / 2"))
        );
    }
    Ok(())
}
