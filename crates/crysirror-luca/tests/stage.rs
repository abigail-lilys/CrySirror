// SPDX-License-Identifier: MPL-2.0
mod common;

use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{EngineQuery, HostServices},
    state::ClientId,
};
use crysirror_luca::{
    Harmonia, Language,
    media::Media,
    script::Kind,
    stage::{Pictures, Stage},
    vm::{Operation, Scenario},
    voice::{LogVoice, VoiceChannel},
};
use crysirror_resource::{ArchiveFormat, DecodeContext, luca_pak::LucaPak};
use crysirror_runtime::Runtime;
use crysirror_scene::layer::{LayerSpec, Paint};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const CLIENT: ClientId = ClientId(1);
const BASE: u32 = 0x4c55_0000;
fn layer(rt: &Runtime, slot: u32) -> Option<&LayerSpec> {
    rt.host.engine.layers.get(CLIENT, BASE + slot)
}
fn tick(
    stage: &mut Stage,
    vm: &mut Scenario,
    rt: &mut Runtime,
    now: &mut u64,
    ms: u64,
) -> Result<()> {
    rt.host.engine.layers.tick(ms);
    *now += ms;
    stage.poll(vm, &mut rt.host, *now)
}

#[test]
fn staged_solid_rejects_stale_receipt_and_retires_after_delay() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("assets"))?;
    let mut rt = common::runtime(temp.path())?;
    let cx = DecodeContext::new(CLIENT);
    let game = common::game(
        &[
            4, 0, 0x1a, 0, 8, 0, 0x37, 0, 0, 1, 0xe8, 0xfd, 14, 0, 0x3e, 0, 0, 1, 0, 60, 0, 0, 0,
            30, 0, 1, 6, 0, 0x4a, 0, 60, 0, 4, 0, 0x48, 0, 4, 0, 0x19, 0,
        ],
        &cx,
    )?;
    let mut vm = Scenario::start(&game, &cx)?;
    let mut stale = Scenario::start(&game, &cx)?;
    for machine in [&mut vm, &mut stale] {
        let begin = machine.run(&cx, |_| unreachable!())?.unwrap();
        machine.complete(begin)?;
    }
    let bank = |id| LucaPak.open(common::pak(id, &["item".to_string()], b"x"), &cx);
    let (other, movies) = (bank(50)?, bank(51)?);
    let pictures = Pictures::new(&*other, &*movies, &[])?;
    let mut stage = Stage::new(&vm);
    let prepare = |vm: &mut Scenario| {
        pictures.prepare(
            vm.run(&cx, |_| unreachable!())?.unwrap(),
            Language::English,
            &cx,
        )
    };
    let mut now = 0;
    let job = prepare(&mut vm)?;
    assert!(stage.poll(&mut stale, &mut rt.host, 5000).is_err());
    assert!(
        stage
            .submit(&mut vm, &mut rt.host, prepare(&mut stale)?, 0)
            .is_err()
    );
    stage.submit(&mut vm, &mut rt.host, job, 0)?;
    assert!(layer(&rt, 1).is_none());
    for _ in 0..3 {
        let job = prepare(&mut vm)?;
        stage.submit(&mut vm, &mut rt.host, job, 0)?;
    }
    assert!(stage.waiting());
    assert_eq!(
        rt.host
            .query_engine(ClientId(2), EngineQuery::LayerTransition)?,
        b"null"
    );
    assert!(matches!(
        layer(&rt, 1).unwrap().paint,
        Paint::Solid {
            color: [255, 255, 255, 255]
        }
    ));
    tick(&mut stage, &mut vm, &mut rt, &mut now, 500)?;
    assert_eq!(layer(&rt, 1).unwrap().opacity, 255);
    tick(&mut stage, &mut vm, &mut rt, &mut now, 500)?;
    assert!(rt.host.engine.layers.transition().is_none());
    assert!(stage.waiting());
    assert!((127..=128).contains(&layer(&rt, 1).unwrap().opacity));
    tick(&mut stage, &mut vm, &mut rt, &mut now, 499)?;
    assert!(stage.waiting() && layer(&rt, 1).is_some());
    tick(&mut stage, &mut vm, &mut rt, &mut now, 1)?;
    assert!(!stage.waiting() && layer(&rt, 1).is_none());
    assert!(vm.run(&cx, |_| unreachable!())?.is_none());
    stage.close(&mut rt.host)
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn opening_to_first_background_uses_the_shared_scene() -> Result<()> {
    opening(false)
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn opening_waits_for_all_fifteen_log_voices() -> Result<()> {
    opening(true)
}

// Let the two decoders catch up at a fixed simulation instant. No wall
// clock duration is asserted and no device is opened.
fn wait_video(
    rt: &mut Runtime,
    now: u64,
    ids: &[u32],
    ready: impl Fn(&crysirror_runtime::media::MediaStatus) -> bool,
) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(25);
    loop {
        assert!(rt.host.media.tick(now)?.audio.is_empty());
        let mut done = true;
        for &id in ids {
            let status = rt.host.media.status(CLIENT, id).context("missing movie")?;
            ensure!(
                status.error.is_none() && Instant::now() < until,
                "movie {id} at {now}: {status:?}"
            );
            done &= ready(&status);
        }
        if done {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn opening(voiced: bool) -> Result<()> {
    let source =
        PathBuf::from(std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?);
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    std::fs::create_dir_all(root.join("assets/files/image"))?;
    for file in [
        "files/SCRIPT.PAK",
        "files/PARAM.PAK",
        "files/image/BGMOVIE.PAK",
        "files/image/OTHCG.PAK",
        "files/image/EVENTCG.PAK",
        "files/image/BGCG.PAK",
    ] {
        std::fs::copy(source.join(file), root.join("assets").join(file))?;
    }
    if voiced {
        std::fs::create_dir_all(root.join("assets/files/voice"))?;
        std::fs::copy(
            source.join("files/voice/VOICE.PAK"),
            root.join("assets/files/voice/VOICE.PAK"),
        )?;
    }
    let mut rt = common::runtime(root)?;
    let storage = rt.host.storage(CLIENT)?;
    let read = |name: &str| storage.open_read(&VfsPath::new(Mount::Asset, name)?);
    let cx = DecodeContext::new(CLIENT);
    let game = Harmonia::open(read("files/SCRIPT.PAK")?, read("files/PARAM.PAK")?, &cx)?;
    let bank = |name: &str| LucaPak.open(read(&format!("files/image/{name}.PAK"))?, &cx);
    let (other, movies, events, bg) = (
        bank("OTHCG")?,
        bank("BGMOVIE")?,
        bank("EVENTCG")?,
        bank("BGCG")?,
    );
    let pictures = Pictures::new(&*other, &*movies, &[&*events, &*bg])?;
    let mut vm = Scenario::start(&game, &cx)?;
    let mut stage = Stage::new(&vm);
    let mut now = 0;
    let mut panels = 0;
    let voices = if voiced {
        Some(LucaPak.open(read("files/voice/VOICE.PAK")?, &cx)?)
    } else {
        None
    };
    let mut channel = VoiceChannel::new(&vm, 0);
    let mut completed = 0;
    loop {
        let event = vm
            .run(&cx, |_| anyhow::bail!("unexpected query"))?
            .context("premature end")?;
        let pc = event.location.pc;
        ensure!(pc <= 4256, "unexpected PC {pc}");
        if !Pictures::accepts(&event.operation) {
            match &event.operation {
                Operation::Text(line) if matches!(line.kind, Kind::Log(_)) => {
                    if let Some(voices) = &voices {
                        let voice = LogVoice::prepare(event, &**voices, &cx)?;
                        channel.begin(&vm, &mut rt.host, voice)?;
                        let until = Instant::now() + Duration::from_secs(10);
                        while channel.waiting() {
                            ensure!(Instant::now() < until, "voice publication timeout");
                            channel.poll(&mut vm, &mut rt.host, false)?;
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        assert!(rt.host.audio_playing(CLIENT, 0)?);
                        assert!(!rt.host.audio_playing(ClientId(2), 0)?);
                        panels += 1;
                        continue;
                    }
                    // Isolate scene time. The LOG service and voice clock are
                    // external to this test. Allow two seconds for both fades.
                    let alpha = |rt: &Runtime| [30, 31].map(|id| layer(rt, id).unwrap().opacity);
                    assert_eq!(alpha(&rt), [0, 0]);
                    if panels == 0 {
                        assert_eq!(layer(&rt, 30).unwrap().rect, [600., 480., 736., 128.]);
                        assert_eq!(layer(&rt, 31).unwrap().rect, [608., 480., 728., 120.]);
                    }
                    tick(&mut stage, &mut vm, &mut rt, &mut now, 1000)?;
                    assert_eq!(alpha(&rt), [170, 0]);
                    tick(&mut stage, &mut vm, &mut rt, &mut now, 500)?;
                    assert!(matches!(alpha(&rt), [255, 127..=128]));
                    tick(&mut stage, &mut vm, &mut rt, &mut now, 500)?;
                    assert_eq!(alpha(&rt), [255, 255]);
                    let frame = rt.host.engine.layers.frame([1920, 1080])?;
                    let order: Vec<_> = frame.iter().map(|p| p.id).collect();
                    assert!(order.ends_with(&[BASE + 30, BASE + 31]));
                    panels += 1;
                }
                Operation::LogEnd {
                    mode: 1,
                    timing_ms: [0, 0, 1000],
                } => {
                    if voiced {
                        channel.end(&vm, event)?;
                        channel.poll(&mut vm, &mut rt.host, false)?;
                        assert!(channel.waiting());
                        assert!(vm.run(&cx, |_| unreachable!()).is_err());
                        let start = now;
                        let mut audible = false;
                        while channel.waiting() {
                            ensure!(now - start < 60_000, "voice did not finish at {pc}");
                            rt.host.channel_audio.render(20)?;
                            let output = rt.host.channel_audio.take_output();
                            audible |= output.iter().flatten().any(|s| s.abs() > 0.0001);
                            tick(&mut stage, &mut vm, &mut rt, &mut now, 20)?;
                            rt.host.media.tick(now)?;
                            channel.poll(&mut vm, &mut rt.host, false)?;
                        }
                        assert!(audible, "empty voice at {pc}");
                        assert!(!rt.host.audio_playing(CLIENT, 0)?);
                        completed += 1;
                        continue;
                    }
                }
                Operation::Native {
                    opcode: 0x18 | 0x1a | 0x1b,
                    ..
                }
                | Operation::Media(Media::Music { .. } | Media::Effect { .. }) => {}
                _ => anyhow::bail!("unexpected event at {pc}"),
            }
            vm.complete(event)?;
            continue;
        }
        let wait = if let Operation::Wait(frames) = event.operation {
            Some(frames)
        } else {
            None
        };
        let job = pictures
            .prepare(event, Language::SimplifiedChinese, &cx)
            .with_context(|| format!("prepare at {pc}"))?;
        stage
            .submit(&mut vm, &mut rt.host, job, now)
            .with_context(|| format!("submit at {pc}"))?;
        match wait {
            Some(-1) => {
                let duration = rt
                    .host
                    .engine
                    .layers
                    .transition()
                    .context("expected screen transition")?
                    .spec
                    .duration_ms;
                assert!(stage.waiting());
                tick(&mut stage, &mut vm, &mut rt, &mut now, duration - 1)?;
                assert!(stage.waiting());
                tick(&mut stage, &mut vm, &mut rt, &mut now, 1)?;
                if pc == 3114 && voiced {
                    let start = now;
                    while stage.waiting() {
                        ensure!(now - start < 3500, "unresolved overlay");
                        tick(&mut stage, &mut vm, &mut rt, &mut now, 10)?;
                    }
                } else if pc == 3114 {
                    // The white overlay outlasts the screen transition. Its
                    // delay + duration is 444 ticks, of which 360 have elapsed.
                    assert!(stage.waiting());
                    assert!(layer(&rt, 2).is_none());
                    tick(&mut stage, &mut vm, &mut rt, &mut now, 1399)?;
                    assert!(stage.waiting());
                    tick(&mut stage, &mut vm, &mut rt, &mut now, 1)?;
                }
            }
            Some(frames) => {
                let duration = (frames as u64 * 1000).div_ceil(60);
                tick(&mut stage, &mut vm, &mut rt, &mut now, duration - 1)?;
                assert!(stage.waiting());
                tick(&mut stage, &mut vm, &mut rt, &mut now, 1)?;
            }
            None => {
                // Pin the first pass. In the voiced pass video shares scene time.
                let until = Instant::now() + Duration::from_secs(25);
                while stage.waiting() {
                    ensure!(Instant::now() < until, "movie timeout at {pc}");
                    rt.host.media.tick(if voiced { now } else { 0 })?;
                    stage.poll(&mut vm, &mut rt.host, now)?;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        assert!(!stage.waiting(), "at {pc}");
        if voiced {
            rt.host.media.tick(now)?;
            match pc {
                180 => wait_video(&mut rt, now, &[129, 132], |s| s.frame_pts_ms == Some(3000))?,
                412 => wait_video(&mut rt, now, &[129, 132], |s| {
                    s.loops_completed >= 1 && s.published_frames > 1
                })?,
                2814 => wait_video(&mut rt, now, &[130], |s| {
                    s.frame_pts_ms == Some(2000) && s.loops_completed == 0
                })?,
                _ => {}
            }
        }
        match pc {
            162 => assert!(layer(&rt, 0).is_none()),
            172 => {
                assert_eq!(layer(&rt, 1).unwrap().rect, [0., 0., 1920., 1080.]);
                assert_eq!(layer(&rt, 4).unwrap().opacity, 0);
                assert_eq!(
                    rt.host.engine.layers.transition().unwrap().spec.duration_ms,
                    3000
                );
            }
            400 => assert!(layer(&rt, 30).is_some() && layer(&rt, 31).is_some()),
            406 => assert!(layer(&rt, 30).is_none() && layer(&rt, 31).is_none()),
            2448 => assert!(matches!(
                layer(&rt, 1).unwrap().paint,
                Paint::Solid {
                    color: [255, 255, 255, 255]
                }
            )),
            2814 => assert!(layer(&rt, 2).is_some()),
            3114 => assert!(layer(&rt, 2).is_none()),
            4256 => break,
            _ => {}
        }
    }
    assert_eq!(panels, 15);
    if voiced {
        assert_eq!(completed, 15);
    }
    channel.close(&mut rt.host)?;
    let frame = rt.host.engine.layers.frame([1920, 1080])?;
    assert_eq!(frame.len(), 1);
    assert_eq!(frame[0].id, BASE);
    for id in [129, 130, 132] {
        assert!(rt.host.media_info(CLIENT, id).is_err());
    }
    stage.close(&mut rt.host)?;
    assert!(rt.host.engine.layers.frame([1920, 1080])?.is_empty());
    Ok(())
}

#[test]
fn log_voice_can_be_cancelled_or_skipped_without_advancing_another_session() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("assets"))?;
    let mut rt = common::runtime(temp.path())?;
    let cx = DecodeContext::new(CLIENT);
    let game = common::game(
        &[
            4, 0, 0x1a, 0, 14, 0, 0x2b, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 17, 12, 0, 0x2d, 0, 1, 0, 0,
            0, 0, 0, 0xe8, 3, 4, 0, 0x19, 0,
        ],
        &cx,
    )?;
    // A short mono PCM fixture for the shared decoder.
    let mut wav=b"RIFF\x24\x10\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\0\x10\0\0".to_vec();
    wav.resize(44 + 4096, 0);
    let bank = LucaPak.open(common::pak(9, &["voice".to_owned()], &wav), &cx)?;
    let mut other = Scenario::start(&game, &cx)?;
    for cancel in [true, false] {
        let mut vm = Scenario::start(&game, &cx)?;
        let startup = vm.run(&cx, |_| unreachable!())?.unwrap();
        vm.complete(startup)?;
        let voice = LogVoice::prepare(vm.run(&cx, |_| unreachable!())?.unwrap(), &*bank, &cx)?;
        let mut channel = VoiceChannel::new(&vm, 5);
        channel.begin(&vm, &mut rt.host, voice)?;
        assert!(channel.poll(&mut other, &mut rt.host, false).is_err());
        if cancel {
            channel.close(&mut rt.host)?;
            rt.host.channel_audio.poll_preparations()?;
            assert!(!rt.host.audio_playing(CLIENT, 5)?);
            continue;
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while channel.waiting() {
            ensure!(Instant::now() < deadline, "voice not published");
            channel.poll(&mut vm, &mut rt.host, false)?;
            std::thread::sleep(Duration::from_millis(1));
        }
        let end = vm.run(&cx, |_| unreachable!())?.unwrap();
        channel.end(&vm, end)?;
        channel.poll(&mut vm, &mut rt.host, false)?;
        assert!(channel.waiting());
        channel.poll(&mut vm, &mut rt.host, true)?;
        assert!(!channel.waiting());
        assert!(vm.run(&cx, |_| unreachable!())?.is_none());
        assert!(!rt.host.audio_playing(CLIENT, 5)?);
        channel.close(&mut rt.host)?;
    }
    Ok(())
}

#[test]
fn blinds_follow_the_remaining_old_columns_and_release_the_rule() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("assets"))?;
    let mut rt = common::runtime(temp.path())?;
    let cx = DecodeContext::new(CLIENT);
    let game = common::game(
        &[
            4, 0, 0x1a, 0, 8, 0, 0x37, 0, 0, 1, 0xe8, 0xfd, 6, 0, 0x4a, 0, 0, 0, 8, 0, 0x37, 0, 0,
            1, 0xe9, 0xfd, 10, 0, 0x4a, 0, 60, 0, 3, 0, 0, 0, 4, 0, 0x48, 0, 10, 0, 0x4a, 0, 30, 0,
            3, 0, 0, 0, 4, 0, 0x19, 0,
        ],
        &cx,
    )?;
    let mut vm = Scenario::start(&game, &cx)?;
    let begin = vm.run(&cx, |_| unreachable!())?.unwrap();
    vm.complete(begin)?;
    let other = LucaPak.open(common::pak(50, &["item".into()], b"x"), &cx)?;
    let movies = LucaPak.open(common::pak(51, &["movie".into()], b"x"), &cx)?;
    let pictures = Pictures::new(&*other, &*movies, &[])?;
    let mut stage = Stage::new(&vm);
    let submit = |vm: &mut Scenario, rt: &mut Runtime, stage: &mut Stage, now| -> Result<()> {
        let event = vm.run(&cx, |_| unreachable!())?.context("event")?;
        let job = pictures.prepare(event, Language::Japanese, &cx)?;
        stage.submit(vm, &mut rt.host, job, now)
    };
    for _ in 0..5 {
        submit(&mut vm, &mut rt, &mut stage, 0)?;
    }
    let transition = rt.host.engine.layers.transition_frame().context("blinds")?;
    let path = transition.mask.context("mask")?;
    assert_eq!(transition.owner, CLIENT.0);
    assert!(!transition.generated_mask);
    let image = rt
        .host
        .published_image_resource(CLIENT, &path)?
        .context("published mask")?;
    assert_eq!(image.size(), [1920, 1]);
    let pixels = image.rgba();
    // 0x111BE0 starts on the (clipped) 33rd band, then moves left.
    // An 8-bit threshold may differ by one column per band.
    for frames in [30, 45, 60, 120, 180] {
        for elapsed in 0..frames {
            let remaining = (frames - elapsed) as f32 / frames as f32;
            let mut width = 92.0 * remaining + 2.0;
            for strip in (0..32).rev() {
                width -= 0.8;
                let old = (width as i32).clamp(0, 60);
                let row = &pixels[strip * 240..(strip + 1) * 240];
                let covered = row
                    .chunks_exact(4)
                    .filter(|p| (p[0] as f32 / 255.) < remaining)
                    .count();
                assert!(
                    (covered as i32 - old).abs() <= 1,
                    "frame {elapsed}/{frames}, band {strip}"
                );
            }
        }
    }
    let mut now = 0;
    tick(&mut stage, &mut vm, &mut rt, &mut now, 999)?;
    assert!(stage.waiting());
    tick(&mut stage, &mut vm, &mut rt, &mut now, 1)?;
    assert!(!stage.waiting());
    submit(&mut vm, &mut rt, &mut stage, now)?;
    assert_eq!(
        rt.host
            .engine
            .layers
            .transition_frame()
            .unwrap()
            .mask
            .as_deref(),
        Some(path.as_str())
    );
    stage.close(&mut rt.host)?;
    assert!(rt.host.engine.layers.transition_frame().is_none());
    assert!(rt.host.published_image_resource(CLIENT, &path)?.is_none());
    Ok(())
}

#[test]
fn plane_combines_zoom_and_shake_above_an_eased_track() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("assets"))?;
    let mut rt = common::runtime(temp.path())?;
    let cx = DecodeContext::new(CLIENT);
    let mut script = vec![4, 0, 0x1a, 0];
    let mut push = |op: u8, body: &[u8]| {
        script.extend([(body.len() + 4) as u8, 0, op, 0]);
        script.extend_from_slice(body);
        if script.len() % 2 != 0 {
            script.push(0);
        }
    };
    push(0x37, &[0, 1, 0xe8, 0xfd]);
    let mut scale = vec![0, 1, 120, 0];
    scale.extend(2f32.to_le_bytes());
    scale.extend(2f32.to_le_bytes());
    scale.extend([0, 1, 0, 0, 0, 0, 0, 0, 2]);
    push(0x3f, &scale);
    push(0x6a, &[255, 0, 1, 48, 0, 0, 0x50, 0, 0, 2]);
    push(0x4a, &[]);
    push(0x88, &[150, 0, 24, 0, 0, 1, 192, 3, 28, 2, 0, 0, 0, 0]);
    push(0x48, &[]);
    push(0x19, &[]);
    let game = common::game(&script, &cx)?;
    let mut vm = Scenario::start(&game, &cx)?;
    let start = vm.run(&cx, |_| unreachable!())?.unwrap();
    vm.complete(start)?;
    let bank = |id| LucaPak.open(common::pak(id, &["item".to_string()], b"x"), &cx);
    let (other, movies) = (bank(50)?, bank(51)?);
    let pictures = Pictures::new(&*other, &*movies, &[])?;
    let mut stage = Stage::new(&vm);
    for _ in 0..6 {
        let job = pictures.prepare(
            vm.run(&cx, |_| unreachable!())?.unwrap(),
            Language::English,
            &cx,
        )?;
        stage.submit(&mut vm, &mut rt.host, job, 0)?;
    }
    let mut now = 0;
    tick(&mut stage, &mut vm, &mut rt, &mut now, 200)?;
    let plane = layer(&rt, 0x500).unwrap();
    assert_eq!(plane.rect[1], -14.);
    assert_eq!(plane.transform.scale_x, 1.5);
    assert_eq!(layer(&rt, 1).unwrap().parent, Some(BASE + 0x500));
    tick(&mut stage, &mut vm, &mut rt, &mut now, 800)?;
    let plane = layer(&rt, 0x500).unwrap();
    assert_eq!(plane.transform.scale_x, 1.);
    assert_eq!(plane.rect[1], -6.);
    assert_eq!(layer(&rt, 1).unwrap().transform.scale_x, 1.75);
    tick(&mut stage, &mut vm, &mut rt, &mut now, 600)?;
    assert!(layer(&rt, 0x500).is_none());
    assert!(layer(&rt, 1).unwrap().parent.is_none());
    assert!(stage.waiting());
    tick(&mut stage, &mut vm, &mut rt, &mut now, 400)?;
    assert!(!stage.waiting());
    assert_eq!(layer(&rt, 1).unwrap().transform.scale_x, 2.);
    stage.close(&mut rt.host)
}

#[test]
fn flash_and_arc_finish_on_their_native_ticks() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("assets"))?;
    let mut rt = common::runtime(temp.path())?;
    let cx = DecodeContext::new(CLIENT);
    let mut script = vec![4, 0, 0x1a, 0];
    let mut push = |op: u8, body: &[u8]| {
        script.extend([(body.len() + 4) as u8, 0, op, 0]);
        script.extend_from_slice(body);
        if script.len() % 2 != 0 {
            script.push(0);
        }
    };
    push(0x37, &[6, 0, 0xe8, 0xfd]);
    push(0x54, &[6, 0, 1]);
    push(1, &[0x41, 0x1f, 0xe8, 3]);
    push(1, &[0x42, 0x1f, 0, 0]);
    push(0x5c, &[6, 0, 1, 0, 3, 0, 0, 0, 1]);
    push(0x5b, &[245, 205, 160, 5, 0, 0, 0, 0, 95]);
    push(0x5a, &[255, 0, 255]);
    push(0x4a, &[]);
    push(0x48, &[]);
    push(0x5a, &[255, 0, 0]);
    push(
        0x39,
        &[6, 0, 60, 0, 0, 0, 180, 0, 0, 0, 0, 0, 0, 0, 64, 193, 1, 0],
    );
    push(0x4a, &[]);
    push(0x48, &[]);
    push(0x19, &[]);
    let game = common::game(&script, &cx)?;
    let mut vm = Scenario::start(&game, &cx)?;
    let start = vm.run(&cx, |_| unreachable!())?.unwrap();
    vm.complete(start)?;
    let bank = |id| LucaPak.open(common::pak(id, &["item".to_string()], b"x"), &cx);
    let (other, movies) = (bank(50)?, bank(51)?);
    let pictures = Pictures::new(&*other, &*movies, &[])?;
    let mut stage = Stage::new(&vm);
    let submit = |stage: &mut Stage, vm: &mut Scenario, rt: &mut Runtime, now| -> Result<()> {
        let event = vm.run(&cx, |_| unreachable!())?.context("event")?;
        let job = pictures.prepare(event, Language::English, &cx)?;
        stage.submit(vm, &mut rt.host, job, now)
    };
    let mut now = 0;
    for _ in 0..7 {
        submit(&mut stage, &mut vm, &mut rt, now)?;
    }
    assert_eq!(
        layer(&rt, 60).unwrap().blend,
        crysirror_scene::layer::Blend::Add
    );
    assert!(layer(&rt, 0x600).unwrap().filter.is_some());
    for (step, alpha) in [(0, 0), (50, 200), (500, 100), (500, 0)] {
        tick(&mut stage, &mut vm, &mut rt, &mut now, step)?;
        assert_eq!(layer(&rt, 60).unwrap().opacity, alpha);
        assert_eq!(stage.waiting(), now < 1050);
    }
    for _ in 0..4 {
        submit(&mut stage, &mut vm, &mut rt, now)?;
    }
    assert!(layer(&rt, 0x600).is_none());
    tick(&mut stage, &mut vm, &mut rt, &mut now, 500)?;
    assert!((layer(&rt, 60).unwrap().rect[1] - 12.).abs() < 0.002);
    assert!(stage.waiting());
    tick(&mut stage, &mut vm, &mut rt, &mut now, 500)?;
    assert_eq!(layer(&rt, 60).unwrap().rect[1], 0.);
    assert!(!stage.waiting());
    stage.close(&mut rt.host)
}

#[test]
fn color_level_precedes_load_and_clears_only_at_draw() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("assets"))?;
    let mut rt = common::runtime(temp.path())?;
    let cx = DecodeContext::new(CLIENT);
    let game = common::game(
        &[
            4, 0, 0x1a, 0, 10, 0, 0x65, 0, 0, 1, 128, 255, 0, 64, 8, 0, 0x37, 0, 0, 1, 0xe8, 0xfd,
            4, 0, 0x4a, 0, 6, 0, 0x65, 0, 0, 1, 4, 0, 0x4a, 0, 4, 0, 0x19, 0,
        ],
        &cx,
    )?;
    let mut vm = Scenario::start(&game, &cx)?;
    let begin = vm.run(&cx, |_| unreachable!())?.unwrap();
    vm.complete(begin)?;
    let bank = |id| LucaPak.open(common::pak(id, &["item".to_string()], b"x"), &cx);
    let (other, movies) = (bank(50)?, bank(51)?);
    let pictures = Pictures::new(&*other, &*movies, &[])?;
    let mut stage = Stage::new(&vm);
    for index in 0..5 {
        let event = vm.run(&cx, |_| unreachable!())?.unwrap();
        let job = pictures.prepare(event, Language::English, &cx)?;
        stage.submit(&mut vm, &mut rt.host, job, 0)?;
        match index {
            0 | 1 => assert!(layer(&rt, 1).is_none()),
            2 | 3 => {
                let filter = layer(&rt, 1).unwrap().filter.as_ref().unwrap();
                assert_eq!(filter.color_rate, 128. / 255.);
                assert_eq!(filter.color, [1., 0., 64. / 255.]);
            }
            _ => assert!(layer(&rt, 1).unwrap().filter.is_none()),
        }
    }
    stage.close(&mut rt.host)
}

#[test]
fn full_turn_reaches_half_turn_before_returning_to_the_start() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("assets"))?;
    let mut rt = common::runtime(temp.path())?;
    let cx = DecodeContext::new(CLIENT);
    let game = common::game(
        &[
            4, 0, 0x1a, 0, 8, 0, 0x37, 0, 0, 0, 0xe8, 0xfd, 14, 0, 0x3c, 0, 0, 0, 30, 0, 0, 0, 0,
            0, 0x68, 1, 4, 0, 0x4a, 0, 4, 0, 0x48, 0, 4, 0, 0x19, 0,
        ],
        &cx,
    )?;
    let mut vm = Scenario::start(&game, &cx)?;
    let begin = vm.run(&cx, |_| unreachable!())?.unwrap();
    vm.complete(begin)?;
    let bank = |id| LucaPak.open(common::pak(id, &["item".to_string()], b"x"), &cx);
    let (other, movies) = (bank(50)?, bank(51)?);
    let pictures = Pictures::new(&*other, &*movies, &[])?;
    let mut stage = Stage::new(&vm);
    let mut now = 0;
    for _ in 0..4 {
        let event = vm.run(&cx, |_| unreachable!())?.context("event")?;
        let job = pictures.prepare(event, Language::Japanese, &cx)?;
        stage.submit(&mut vm, &mut rt.host, job, now)?;
    }
    for angle in [std::f32::consts::PI, std::f32::consts::TAU] {
        tick(&mut stage, &mut vm, &mut rt, &mut now, 250)?;
        assert!((layer(&rt, 0).unwrap().transform.rotate - angle).abs() < 0.001);
        assert_eq!(stage.waiting(), now < 500);
    }
    stage.close(&mut rt.host)
}

#[test]
fn live_plane_tint_overrides_local_tone_until_cleared() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("assets"))?;
    let mut rt = common::runtime(temp.path())?;
    let cx = DecodeContext::new(CLIENT);
    let mut script = vec![4, 0, 0x1a, 0];
    let mut op = |opcode: u8, data: &[u8]| {
        script.extend([(4 + data.len()) as u8, 0, opcode, 0]);
        script.extend(data);
        if script.len() % 2 == 1 {
            script.push(0);
        }
    };
    op(0x4f, &[255, 1, 0, 0, 0, 0, 48, 0, 48, 0]);
    op(0x37, &[0, 1, 50, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    op(0x67, &[0, 1, 10, 0]);
    op(0x65, &[0, 1, 128, 255, 0, 32]);
    op(0x5a, &[0, 1, 48]);
    op(0x4a, &[]);
    op(0x5a, &[255, 1, 96]);
    op(0x4a, &[]);
    op(0x5a, &[255, 1, 0]);
    op(0x4a, &[]);
    op(0x5a, &[0, 1, 0]);
    op(0x4a, &[]);
    op(0x65, &[0, 1]);
    op(0x4a, &[]);
    op(0x52, &[0, 1, 0, 56, 0, 60, 0, 64]);
    op(0x4a, &[]);
    op(0x52, &[0, 1, 0, 60, 0, 60, 0, 60]);
    op(0x4a, &[]);
    op(0x19, &[]);
    let game = common::game(&script, &cx)?;
    let mut vm = Scenario::start(&game, &cx)?;
    let begin = vm.run(&cx, |_| unreachable!())?.unwrap();
    vm.complete(begin)?;
    let cz = [
        b'C', b'Z', b'0', 0, 28, 0, 0, 0, 1, 0, 1, 0, 32, 0, 4, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1,
        0, 255, 0, 0, 255,
    ];
    let bank =
        |id, name: &str, bytes: &[u8]| LucaPak.open(common::pak(id, &[name.into()], bytes), &cx);
    let other = bank(50, "still", &cz)?;
    let movies = bank(51, "movie", b"x")?;
    let parts = bank(64000, "トーンカーブ_dark_bg", &[255; 1280])?;
    let pictures = Pictures::new(&*other, &*movies, &[&*parts])?;
    let mut stage = Stage::new(&vm);
    let mut previous = None;
    for (draw, strength) in [48f32, 96., 48., 0., 0., 0., 0.].into_iter().enumerate() {
        for index in 0..if draw == 0 { 6 } else { 2 } {
            let event = vm.run(&cx, |_| unreachable!())?.context("missing effect")?;
            let job = pictures.prepare(event, Language::English, &cx)?;
            stage.submit(&mut vm, &mut rt.host, job, 0)?;
            if draw != 0 && index == 0 {
                assert_eq!(layer(&rt, 1).unwrap().filter, previous);
            }
        }
        let child = layer(&rt, 1).context("child layer")?;
        assert_eq!(child.parent, Some(BASE + 81));
        previous = child.filter.clone();
        let filter = child.filter.as_ref().context("missing effect")?;
        if draw == 3 {
            assert!(filter.program.is_none());
            assert_eq!(filter.color_rate, 128. / 255.);
            continue;
        }
        let program = filter.program.as_ref().context("missing shader")?;
        assert_eq!(program.params[3], (strength / 255.).to_bits());
        assert_eq!(program.images.len(), usize::from(draw != 5));
        if draw <= 2 {
            assert_eq!(
                &program.params[16..20],
                &[1f32, 0., 32. / 255., 128. / 255.].map(f32::to_bits)
            );
        }
        if draw == 5 {
            assert_eq!(
                &program.params[20..24],
                &[0.5f32, 1., 2., 1.].map(f32::to_bits)
            );
        }
    }
    stage.close(&mut rt.host)
}
