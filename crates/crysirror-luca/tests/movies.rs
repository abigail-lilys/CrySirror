// SPDX-License-Identifier: MPL-2.0
mod common;
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{HostServices, MediaRequest},
    state::ClientId,
};
use crysirror_luca::{
    Harmonia,
    media::{ImageLoad, Media},
    movie::{MovieLayer, MovieSource},
    vm::{Operation, Scenario},
};
use crysirror_resource::{ArchiveFormat, DecodeContext, luca_pak::LucaPak};
use crysirror_runtime::Runtime;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const CLIENT: ClientId = ClientId(1);

use common::runtime;

fn wait(rt: &mut Runtime, layer: &MovieLayer, id: u32, now: u64, pts: i64) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(25);
    loop {
        let updates = rt.host.media.tick(now)?;
        ensure!(updates.audio.is_empty(), "unexpected embedded audio");
        if layer.surface(&rt.host)?.is_some()
            && let Some(frame) = rt.host.media_frame(CLIENT, id)?
            && frame.pts_ms == pts
        {
            assert_eq!(frame.size(), [1280, 720]);
            return Ok(());
        }
        ensure!(
            Instant::now() < until,
            "movie {id} timeout at {pts} ms: {:?}",
            rt.host.media.status(CLIENT, id)
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
fn opening_loads_two_pak_movies_then_seeks_and_retires_them() -> Result<()> {
    let source =
        PathBuf::from(std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?);
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    std::fs::create_dir_all(root.join("assets/files/image"))?;
    for file in [
        "files/SCRIPT.PAK",
        "files/PARAM.PAK",
        "files/image/BGMOVIE.PAK",
    ] {
        std::fs::copy(source.join(file), root.join("assets").join(file))?;
    }
    let mut rt = runtime(root)?;
    let storage = rt.host.storage(CLIENT)?;
    let read = |name: &str| storage.open_read(&VfsPath::new(Mount::Asset, name)?);
    let cx = DecodeContext::new(CLIENT);
    let game = Harmonia::open(read("files/SCRIPT.PAK")?, read("files/PARAM.PAK")?, &cx)?;
    let bank = LucaPak.open(read("files/image/BGMOVIE.PAK")?, &cx)?;
    let mut vm = Scenario::start(&game, &cx)?;
    let mut movies = vec![];
    // Isolate the two IMAGELOADs. The other opening events are acknowledged
    // only to advance to the pair, without running the whole game.
    while let Some(event) = vm.run(&cx, |_| anyhow::bail!("unexpected query"))? {
        if let Operation::Media(Media::Image(load)) = &event.operation
            && matches!(load.id, 702 | 703)
        {
            let id = u32::from(load.id);
            let layer = MovieSource::prepare(load, &*bank, &cx)?.play(&mut rt.host, id)?;
            assert!(layer.surface(&rt.host)?.is_none());
            assert!(rt.host.media_info(ClientId(2), id).is_err());
            assert!(vm.run(&cx, |_| unreachable!()).is_err());
            assert_eq!(layer.display(), [1920, 1080]);
            wait(&mut rt, &layer, id, 0, 0)?;
            movies.push((id, layer));
        }
        vm.complete(event)?;
        if movies.len() == 2 {
            break;
        }
    }
    let [(702, first), (703, second)] = movies.as_slice() else {
        anyhow::bail!("missing opening movie pair")
    };
    assert_ne!(first.surface(&rt.host)?, second.surface(&rt.host)?);
    rt.host.media_request(
        CLIENT,
        MediaRequest::Seek {
            id: 702,
            position_ms: 500,
        },
    )?;
    wait(&mut rt, first, 702, 0, 500)?;
    assert_eq!(rt.host.media_frame(CLIENT, 703)?.unwrap().pts_ms, 0);
    for (id, layer) in movies {
        layer.remove(&mut rt.host)?;
        assert!(rt.host.media_info(CLIENT, id).is_err());
    }
    assert!(!rt.host.media.has_resources());
    Ok(())
}

#[test]
fn movie_flags_control_replay_and_rejected_loads_preserve_the_current_layer() -> Result<()> {
    let temp = tempfile::tempdir()?;
    std::fs::create_dir(temp.path().join("assets"))?;
    let mut rt = runtime(temp.path())?;
    let cx = DecodeContext::new(CLIENT);
    let clip = include_bytes!("../../crysirror-video/tests/fixtures/matte_vp9.webm");
    for looping in [false, true] {
        let mut mvt = b"MVT\0".to_vec();
        for word in [
            32u16,
            32,
            1920,
            1080,
            0,
            0,
            0,
            0,
            15,
            256 + u16::from(looping),
            0,
            0,
            0,
        ] {
            mvt.extend(word.to_le_bytes());
        }
        mvt.extend((clip.len() as u32).to_le_bytes());
        mvt.extend(clip);
        let bank = LucaPak.open(common::pak(701, &["smoke".into()], &mvt), &cx)?;
        let mut load = ImageLoad {
            slot: 0,
            mode: 7,
            id: 701,
            options: vec![0; 10],
        };
        assert!(MovieSource::prepare(&load, &*bank, &DecodeContext::new(ClientId(2))).is_err());
        let layer = MovieSource::prepare(&load, &*bank, &cx)?.play(&mut rt.host, 4)?;
        assert!(
            MovieSource::prepare(&load, &*bank, &cx)?
                .play(&mut rt.host, 4)
                .is_err()
        );
        load.options[0] = 1;
        assert!(MovieSource::prepare(&load, &*bank, &cx).is_err());
        let until = Instant::now() + Duration::from_secs(5);
        let mut now = 0;
        loop {
            rt.host.media.tick(now)?;
            let status = rt.host.media.status(CLIENT, 4).unwrap();
            if layer.surface(&rt.host)?.is_some() {
                let frame = rt.host.media_frame(CLIENT, 4)?.unwrap();
                assert_eq!(frame.size(), [32, 32]);
                assert!(frame.rgba()[3] <= 1);
                assert_eq!(frame.rgba()[4 * 31 + 3], 255);
                if looping && status.loops_completed == 1 {
                    assert_eq!(frame.pts_ms, 0);
                    break;
                }
                if status.state == crysirror_runtime::media::MediaState::Ended {
                    assert!(!looping);
                    assert_eq!(frame.pts_ms, 400);
                    break;
                }
                now = 500;
            }
            ensure!(Instant::now() < until, "MVT loop timeout: {status:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
        layer.remove(&mut rt.host)?;
        assert!(!rt.host.media.has_resources());
    }
    Ok(())
}
