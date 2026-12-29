// SPDX-License-Identifier: MPL-2.0
//! Native script, message and voice waits observed through the desktop host.
use anyhow::{Context, Result, ensure};
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

fn words(dst: &mut Vec<u8>, values: &[u32]) {
    dst.extend(values.iter().flat_map(|word| word.to_le_bytes()));
}

fn command(dst: &mut Vec<u8>, path: &[u32], arguments: &[u32]) {
    dst.push(0x08); // ELM_POINT
    for &value in path.iter().chain(arguments) {
        dst.push(0x02); // PUSH int
        words(dst, &[10, value]);
    }
    dst.push(0x30); // COMMAND
    words(dst, &[0, arguments.len() as u32]);
    for _ in arguments {
        words(dst, &[10]);
    }
    words(dst, &[0, 0]);
}

fn session(root: &Path, code: Vec<u8>) -> Result<Runtime> {
    localized_session(root, code, "", None)
}

fn localized_session(
    root: &Path,
    code: Vec<u8>,
    message: &str,
    font: Option<&Path>,
) -> Result<Runtime> {
    fixture_session(root, code, message, font, false, &[])
}

fn fixture_session(
    root: &Path,
    code: Vec<u8>,
    message: &str,
    font: Option<&Path>,
    load: bool,
    labels: &[u32],
) -> Result<Runtime> {
    let chunk = scene_chunk(code, message, labels);
    start_fixture(root, &[("entry", chunk)], font, load, "", [800, 600])
}

fn scene_chunk(mut code: Vec<u8>, message: &str, labels: &[u32]) -> Vec<u8> {
    command(&mut code, &[63, 242], &[]); // SYSCOM.END_GAME
    code.push(0x16);
    let load_pc = code.len() as u32;
    command(&mut code, &[63, 269], &[]); // SYSCOM.END_LOAD
    code.push(0x16);
    let mut scene = [0u32; 33];
    scene[0] = 132;
    for i in (1..33).step_by(2) {
        scene[i] = 132;
    }
    scene[2] = code.len() as u32;
    scene[9] = 132 + scene[2];
    scene[10] = 2;
    scene[7] = scene[9] + 8;
    scene[8] = labels.len() as u32;
    let end = scene[7] + 4 * scene[8];
    let mut strings = Vec::new();
    if !message.is_empty() {
        scene[3] = end;
        scene[4] = 1;
        scene[5] = scene[3] + 8;
        scene[6] = 1;
        words(&mut strings, &[0, message.encode_utf16().count() as u32]);
        strings.extend(message.encode_utf16().flat_map(u16::to_le_bytes));
    }
    let mut chunk = Vec::new();
    words(&mut chunk, &scene);
    chunk.extend(code);
    words(&mut chunk, &[0, load_pc]);
    words(&mut chunk, labels);
    chunk.extend(strings);
    chunk
}

fn start_fixture(
    root: &Path,
    scenes: &[(&str, Vec<u8>)],
    font: Option<&Path>,
    load: bool,
    options: &str,
    canvas: [u32; 2],
) -> Result<Runtime> {
    let mut pack = Vec::new();
    words(&mut pack, &[92]);
    words(&mut pack, &[0; 12]);
    let count = scenes.len() as u32;
    let name = scenes[0].0;
    let mut names = Vec::new();
    let mut name_index = Vec::new();
    let mut chunks = Vec::new();
    let mut chunk_index = Vec::new();
    for (scene, chunk) in scenes {
        words(
            &mut name_index,
            &[names.len() as u32 / 2, scene.encode_utf16().count() as u32],
        );
        names.extend(scene.encode_utf16().flat_map(u16::to_le_bytes));
        words(&mut chunk_index, &[chunks.len() as u32, chunk.len() as u32]);
        chunks.extend_from_slice(chunk);
    }
    let names_at = 92 + count * 8;
    let index = names_at + names.len() as u32;
    words(
        &mut pack,
        &[
            92,
            count,
            names_at,
            count,
            index,
            count,
            index + count * 8,
            count,
            0,
            0,
        ],
    );
    pack.extend(name_index);
    pack.extend(names);
    pack.extend(chunk_index);
    pack.extend(chunks);
    let game = root.join("game");
    fs::create_dir_all(&game)?;
    let state = root.join("state");
    let saves = state.join("siglus/fixture/save");
    fs::create_dir_all(&saves)?;
    fs::write(game.join("SceneZH.pck"), pack)?;
    fs::write(
        game.join("GameexeZH.dat"),
        format!(
            "\u{feff}#START_SCENE=\"{name}\",{}\n#SCREEN_SIZE={},{}\n#MENU_SCENE=_menu\n{options}",
            u32::from(load),
            canvas[0],
            canvas[1]
        )
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>(),
    )?;
    let project = serde_json::from_value(json!({
        "schema":2,"name":"voice","content_revision":"1","assets":"game","canvas":canvas,
        "clients":[{"name":"voice","adapter":"siglus","game":"fixture","config":{
            "scene":"SceneZH.pck","gameexe":"GameexeZH.dat","font_file":font,
            "resource_root":game.canonicalize()?,"user_root":saves.canonicalize()?
        }}]
    }))?;
    let mut registry = AdapterRegistry::default();
    crysirror_siglus_integrated::register(&mut registry)?;
    let mut rt = Runtime::with_asset_root(project, &game, &state, registry)?;
    let start = Instant::now();
    while rt.poll_vm_preparations()? {
        ensure!(start.elapsed() < Duration::from_secs(20), "startup timeout");
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(rt)
}

fn fixture_wav(samples: u32) -> Vec<u8> {
    let mut wav = b"RIFF".to_vec();
    words(&mut wav, &[36 + 2 * samples]);
    wav.extend(b"WAVEfmt ");
    words(&mut wav, &[16, 0x10001, 48000, 96000, 0x100002]);
    wav.extend(b"data");
    words(&mut wav, &[2 * samples]);
    // Deterministic nonzero test signal. Nothing is sent to an output device.
    for i in 0..samples {
        wav.extend((if i % 2 == 0 { 4096i16 } else { -4096i16 }).to_le_bytes());
    }
    wav
}

fn wait_for_voice(rt: &mut Runtime, pause: bool) -> Result<(usize, usize)> {
    let start = Instant::now();
    let mut active = 0;
    let mut elapsed = 0;
    while !rt.vm_sessions_halted() {
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "voice wait timeout"
        );
        rt.tick_control(
            if elapsed == 0 || pause { 4 } else { 16 },
            Default::default(),
        )?;
        let audio = rt.host.take_pcm_output();
        let n = audio
            .iter()
            .filter(|p| p[0].abs() > 0.00001 || p[1].abs() > 0.00001)
            .count();
        if active == 0 && n > 0 && pause {
            std::thread::sleep(Duration::from_millis(500));
        }
        active += n;
        if active > 0 {
            elapsed += audio.len();
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    eprintln!("nonzero frames {active}, frames to script completion {elapsed}");
    Ok((active, elapsed))
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn voice_wait_tracks_host_frames_through_a_stall() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("game/koe/0001");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("z000100007.wav"), fixture_wav(19200))?;
    let mut code = Vec::new();
    command(&mut code, &[88], &[100007]); // EXKOE_PLAY_WAIT
    let mut rt = session(root.path(), code)?;
    let (active, elapsed) = wait_for_voice(&mut rt, true)?;
    ensure!(
        active >= 19190 && elapsed < 24000,
        "voice end advanced while host PCM was stalled"
    );
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Summer Pockets Steam voice pack"]
fn steam_voice_wait_finishes_when_the_mixer_finishes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("game/koe");
    fs::create_dir_all(&dir)?;
    let pack = std::env::var_os("CRYSIRROR_TEST_SUMMER_VOICE").context("z2062.ovk fixture")?;
    fs::copy(pack, dir.join("z2062.ovk"))?;
    let mut code = Vec::new();
    command(&mut code, &[88], &[206200036]);
    let mut rt = session(root.path(), code)?;
    let (active, elapsed) = wait_for_voice(&mut rt, false)?;
    ensure!(
        active > 1000 && (30000..=48000).contains(&elapsed),
        "voice wait out of sync"
    );
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn decide_releases_only_the_key_wait_and_cancel_keeps_it_blocked() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let root = tempfile::tempdir()?;
    let dir = root.path().join("game/koe/0001");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("z000100007.wav"), fixture_wav(48000))?;
    let mut code = Vec::new();
    code.push(1);
    words(&mut code, &[81]);
    command(&mut code, &[89], &[100007]); // EXKOE_PLAY_WAIT_KEY
    code.push(1);
    words(&mut code, &[82]);
    command(&mut code, &[85], &[]); // KOE_WAIT must still see the active sound.
    let mut rt = session(root.path(), code)?;
    let mut active = 0;
    let mut after_decide = 0;
    let start = Instant::now();
    let mut saw_confirm = false;
    let mut cancel_checked = false;
    while !rt.vm_sessions_halted() {
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "skip wait timeout"
        );
        let status = rt.inspect()["sessions"][0]["native"]["native"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let key = match active {
            2000..4000 => buttons::ESCAPE,
            8000..10000 => buttons::ENTER,
            _ => 0,
        };
        if (5000..8000).contains(&active) {
            ensure!(
                status.contains("line=81 "),
                "cancel released the voice wait: {status}"
            );
            cancel_checked = true;
        }
        if status.contains("line=82 ") {
            saw_confirm = true;
        }
        rt.tick_control(
            4,
            InputFrame {
                buttons_down: key,
                ..Default::default()
            },
        )?;
        let n = rt
            .host
            .take_pcm_output()
            .iter()
            .filter(|p| p[0].abs() > 0.00001)
            .count();
        active += n;
        if saw_confirm {
            after_decide += n;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    ensure!(
        cancel_checked && saw_confirm && active >= 47990 && after_decide > 24000,
        "voice lost across waits: {active} frames, {after_decide} after confirm"
    );
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn superseded_decode_cannot_replace_the_last_requested_voice() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("game/koe/0001");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("z000100007.wav"), fixture_wav(48000))?;
    fs::write(dir.join("z000100008.wav"), fixture_wav(9600))?;
    let mut code = Vec::new();
    for _ in 0..12 {
        command(&mut code, &[87], &[100007]);
    } // EXKOE
    command(&mut code, &[88], &[100008]);
    let mut rt = session(root.path(), code)?;
    let (active, _) = wait_for_voice(&mut rt, false)?;
    ensure!(
        active.abs_diff(9600) < 10,
        "replacement voice length {active}"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn voice_worker_rejects_sources_outside_the_game() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("game/koe/0001");
    fs::create_dir_all(&dir)?;
    let outside = root.path().join("outside.wav");
    fs::write(&outside, fixture_wav(9600))?;
    std::os::unix::fs::symlink(outside, dir.join("z000100007.wav"))?;
    let mut code = Vec::new();
    command(&mut code, &[88], &[100007]);
    let mut rt = session(root.path(), code)?;
    let (active, _) = wait_for_voice(&mut rt, false)?;
    ensure!(
        active == 0,
        "worker played a voice outside its resource root"
    );
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn chinese_message_renders_and_waits_for_a_click() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = tempfile::tempdir()?;
    let mut rt = localized_session(
        root.path(),
        text_page(),
        "测试文字，点击继续。",
        Some(Path::new(&font)),
    )?;
    advance_text_page(&mut rt)
}

#[test]
#[ignore = "offscreen GPU and the three local Summer Pockets Steam fonts"]
fn steam_font_query_selects_a_bundled_face_and_reopens_a_chinese_page() -> Result<()> {
    let source = std::env::var_os("CRYSIRROR_TEST_SIGLUS_SAVES").context("Steam fonts")?;
    let root = tempfile::tempdir()?;
    let dir = root.path().join("game/dat");
    fs::create_dir_all(&dir)?;
    for file in ["font01.ttf", "font02.ttf", "NotoSansMonoCJKsc-Regular.otf"] {
        fs::copy(Path::new(&source).join("dat").join(file), dir.join(file))?;
    }
    // The false branch exits before the page wait. No external font is
    // supplied, and the configured face must survive a second session.
    let mut code = Vec::new();
    let font_call = |code: &mut Vec<u8>, op, ret| {
        code.extend([8, 2]);
        words(code, &[10, 63]);
        code.push(2);
        words(code, &[10, op]);
        code.push(2);
        words(code, &[20, 0]);
        code.push(0x30);
        words(code, &[0, 1, 20, 0, ret]);
    };
    font_call(&mut code, 285, 10); // SYSCOM.IS_FONT_EXIST
    code.push(0x12);
    words(&mut code, &[0]);
    font_call(&mut code, 283, 0); // SYSCOM.SET_FONT_NAME
    code.extend(text_page());
    let exit = code.len() as u32;
    let name = "Noto Sans Mono CJK SC";
    let mut rt = fixture_session(root.path(), code, name, None, false, &[exit])?;
    let selected = text_page_digest(&mut rt)?;
    drop(rt);
    let config_path = root.path().join("state/siglus/fixture/save/config.sav");
    let config = fs::read(&config_path)?;
    crysirror_siglus_integrated::validate_native_save("config.sav", &config)?;
    let mut rt = localized_session(root.path(), text_page(), name, None)?;
    ensure!(text_page_digest(&mut rt)? == selected, "font changed on restart");
    drop(rt);
    let mut rt = localized_session(root.path(), text_page(), "测试文字，点击继续。", None)?;
    advance_text_page(&mut rt)?;
    drop(rt);
    // The baseline uses the first project face. Its different ink proves
    // that the identical frames above did not both use the same fallback.
    fs::remove_file(config_path)?;
    let mut rt = localized_session(root.path(), text_page(), name, None)?;
    ensure!(text_page_digest(&mut rt)? != selected, "font selection had no effect");
    Ok(())
}

fn text_page() -> Vec<u8> {
    let mut code = Vec::new();
    command(&mut code, &[59], &[]); // OPEN_NOWAIT
    code.push(1);
    words(&mut code, &[42]);
    code.push(2);
    words(&mut code, &[20, 0]); // PUSH str 0
    code.push(0x31);
    words(&mut code, &[0]); // TEXT, read flag 0
    code.push(1);
    words(&mut code, &[43]);
    command(&mut code, &[13], &[]); // PP
    command(&mut code, &[11], &[]); // CLEAR commits read flags for this page
    code
}

fn advance_text_page(rt: &mut Runtime) -> Result<()> {
    text_page_digest(rt).map(drop)
}

fn text_page_digest(rt: &mut Runtime) -> Result<blake3::Hash> {
    use crysirror_core::service::{InputFrame, buttons};
    let mut digest = None;
    let mut frames = 0;
    let mut bright = 0;
    let start = Instant::now();
    while !rt.vm_sessions_halted() {
        let status = rt.inspect()["sessions"][0]["native"]["native"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        ensure!(
            start.elapsed() < Duration::from_secs(6),
            "click timeout at {status}, bright={bright}"
        );
        if status.contains("line=43 ") {
            frames += 1;
            if frames == 40 {
                if let Some(id) = rt.host.scene.visuals().keys().next() {
                    let image = rt
                        .assets
                        .surface(id.client, &format!("__surface/{}", id.local))
                        .context("missing native image")?;
                    digest = Some(blake3::hash(&image.rgba));
                    bright = image.rgba.chunks_exact(4).filter(|p| p[0] > 100).count();
                    eprintln!(
                        "message screen {}x{} bright={bright}, {status}",
                        image.width, image.height
                    );
                }
            }
        }
        rt.tick_control(
            16,
            InputFrame {
                pointer_x: 220,
                pointer_y: 160,
                buttons_down: if (60..66).contains(&frames) {
                    buttons::MOUSE_LEFT
                } else {
                    0
                },
                ..Default::default()
            },
        )?;
        rt.host.take_pcm_output();
        std::thread::sleep(Duration::from_millis(3));
    }
    ensure!(
        frames >= 60 && bright > 100,
        "message advanced early or text missing, frames={frames} bright={bright}"
    );
    digest.context("page capture missing")
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn native_message_choice_returns_the_selected_index() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    for (op, key, expected) in [
        (100, buttons::ENTER, 1),
        (19, buttons::SPACE, 0),
        (19, buttons::MOUSE_LEFT, 1),
        (102, buttons::ESCAPE, -1),
        (101, buttons::MOUSE_RIGHT, -1),
    ] {
        let root = voice_one_fixture()?;
        let mut code = vec![1];
        words(&mut code, &[51]);
        if op == 101 {
            backlog_row(&mut code);
        }
        // Play voice 1 only if the selection returned the expected integer.
        code.extend([8, 2]);
        words(&mut code, &[10, 88]);
        message_choice(&mut code, op);
        code.push(2);
        words(&mut code, &[10, expected as u32]);
        code.push(0x22);
        words(&mut code, &[10, 10]);
        code.extend([0x10, 0x30]); // EQUAL and EXKOE_PLAY_WAIT
        words(&mut code, &[0, 1, 10, 0, 0]);
        let mut rt = localized_session(root.path(), code, "选择项目", Some(Path::new(&font)))?;
        let start = Instant::now();
        let mut frames = 0;
        let mut active = 0;
        let mut rows = Vec::new();
        while !rt.vm_sessions_halted() {
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "op {op} timed out, rows={rows:?}"
            );
            let info = rt.inspect();
            let status = info["sessions"][0]["native"]["native"]
                .as_str()
                .unwrap_or_default();
            if status.contains("line=51 ") {
                frames += 1;
            }
            if frames == 30 || (op == 101 && frames == 15) {
                let id = rt
                    .host
                    .scene
                    .visuals()
                    .keys()
                    .next()
                    .context("missing frame")?;
                let image = rt
                    .assets
                    .surface(id.client, &format!("__surface/{}", id.local))
                    .context("missing image")?;
                let mut in_row = false;
                for (y, row) in image
                    .rgba
                    .chunks_exact(4 * image.width as usize)
                    .enumerate()
                {
                    let lit = row.chunks_exact(4).any(|p| p[0] > 100);
                    if lit && !in_row {
                        rows.push(y as i32);
                    }
                    in_row = lit;
                }
                if frames == 15 {
                    ensure!(
                        rows.iter().any(|&y| (250..350).contains(&y)),
                        "history did not open over the choice: {rows:?}"
                    );
                    rows.clear();
                } else {
                    eprintln!("op {op}, rows={rows:?}");
                    ensure!(rows.len() >= 2, "choices not drawn");
                }
            }
            let down = match frames {
                // Closing history on right-down must leave the cancellable
                // choice waiting until the *next* right click at frame 70.
                6 if op == 101 => buttons::WHEEL_UP,
                18..22 if op == 101 => buttons::MOUSE_RIGHT,
                34..38 => buttons::MOUSE_LEFT, // outside both rows
                41..46 => buttons::MOUSE_LEFT, // press row one, release on row two
                51..55 if expected >= 0 => buttons::ESCAPE, // not cancellable
                60..64 if key == buttons::ENTER => buttons::DOWN,
                70..75 => key,
                _ => 0,
            };
            let item = match frames {
                40..45 => rows.first(),
                65.. if key == buttons::MOUSE_LEFT => rows.last(),
                45..50 => rows.last(),
                55..60 => rows.first(),
                _ => None,
            };
            rt.tick_control(
                8,
                InputFrame {
                    pointer_x: if item.is_some() { 76 } else { 0 },
                    pointer_y: item.map_or(0, |y| *y + 5),
                    buttons_down: down,
                    ..Default::default()
                },
            )?;
            active += rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|p| p[0].abs() > 0.00001)
                .count();
            std::thread::sleep(Duration::from_millis(3));
        }
        ensure!(
            frames >= 75 && active == 9600,
            "op {op}, expected {expected}, frames {frames} audio {active}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn controller_choice_uses_physical_sources_once() -> Result<()> {
    use crysirror_core::service::{
        ControllerButton, ControllerInputSample, InputFrame, InputSourcesFrame, buttons,
    };
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = voice_one_fixture()?;
    let mut code = vec![1];
    words(&mut code, &[51]);
    code.extend([8, 2]);
    words(&mut code, &[10, 88]);
    message_choice(&mut code, 100);
    // EXKOE_PLAY_WAIT only has audio for index 1.
    code.push(0x30);
    words(&mut code, &[0, 1, 10, 0, 0]);
    let mut rt = localized_session(root.path(), code, "选择项目", Some(Path::new(&font)))?;
    let start = Instant::now();
    let mut frames = 0;
    let mut active = 0;
    while !rt.vm_sessions_halted() {
        ensure!(start.elapsed() < Duration::from_secs(8), "controller choice timed out");
        if rt.inspect()["sessions"][0]["native"]["native"]
            .as_str().unwrap_or_default().contains("line=51 ")
        {
            frames += 1;
        }
        let mut pad = ControllerInputSample::default();
        let mut merged = InputFrame::default();
        match frames {
            20..=24 => {
                pad.buttons[ControllerButton::DpadDown as usize] = 1.;
                // The generic UI binding must not also select the first choice.
                merged.buttons_down = buttons::ENTER;
            }
            40..=44 => pad.buttons[ControllerButton::South as usize] = 1.,
            _ => {}
        }
        rt.host.publish_input_sources(InputSourcesFrame {
            controller_backend: true,
            controllers: vec![pad],
            ..Default::default()
        })?;
        rt.tick_control(8, merged)?;
        active += rt.host.take_pcm_output().iter().filter(|p| p[0] != 0.).count();
        std::thread::sleep(Duration::from_millis(2));
    }
    ensure!(frames >= 45 && active == 9600, "controller frames {frames}, active {active}");
    Ok(())
}

fn voice_one_fixture() -> Result<tempfile::TempDir> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("game/koe/0000");
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("z000000001.wav"), fixture_wav(9600))?;
    Ok(root)
}

fn message_choice(code: &mut Vec<u8>, op: u32) {
    code.extend([8, 2]);
    words(code, &[10, op]);
    for _ in 0..2 {
        code.push(2);
        words(code, &[20, 0]);
    }
    code.push(0x30);
    words(code, &[0, 2, 20, 20, 0, 10, 0]); // two strings, FM_INT, read flag
}

fn int_command(code: &mut Vec<u8>, op: u32) {
    command(code, &[op], &[]);
    let pos = code.len() - 4;
    code[pos..].copy_from_slice(&10u32.to_le_bytes());
}

fn enter_choice(rt: &mut Runtime, second: bool) -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let start = Instant::now();
    let mut frames = 0;
    while frames < 32 {
        ensure!(start.elapsed() < Duration::from_secs(5), "choice timeout");
        if rt.inspect()["sessions"][0]["native"]["native"]
            .as_str()
            .unwrap_or_default()
            .contains("line=51 ")
        {
            frames += 1;
        }
        rt.tick_control(
            8,
            InputFrame {
                buttons_down: match frames {
                    20..24 if second => buttons::DOWN,
                    30.. => buttons::ENTER,
                    _ => 0,
                },
                ..Default::default()
            },
        )?;
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn selection_point_visible_to_the_next_instruction() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = voice_one_fixture()?;
    let mut code = vec![1];
    words(&mut code, &[51]);
    message_choice(&mut code, 100);
    code.push(3);
    words(&mut code, &[10]); // discard result
    code.extend([8, 2]);
    words(&mut code, &[10, 88]);
    int_command(&mut code, 110); // CHECK_SELPOINT
    code.push(0x30);
    words(&mut code, &[0, 1, 10, 0, 0]);
    let mut rt = localized_session(root.path(), code, "选择项目", Some(Path::new(&font)))?;
    enter_choice(&mut rt, false)?;
    ensure!(
        wait_for_voice(&mut rt, false)?.0 == 9600,
        "selection point missing"
    );
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn cold_return_reopens_the_choice_and_allows_a_different_branch() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = voice_one_fixture()?;
    let mut code = vec![1];
    words(&mut code, &[51]);
    message_choice(&mut code, 100);
    code.push(0x11);
    words(&mut code, &[0]); // second choice plays an extra clip
    code.push(0x10);
    words(&mut code, &[1]);
    let second = code.len() as u32;
    command(&mut code, &[88], &[1]);
    let common = code.len() as u32;
    command(&mut code, &[88], &[1]);
    code.push(1);
    words(&mut code, &[52]);
    int_command(&mut code, 36);
    code.push(0x11);
    words(&mut code, &[2]); // after restart, return to the previous selection
    command(&mut code, &[63, 242], &[]);
    code.push(0x16);
    let labels = [second, common, code.len() as u32];
    command(&mut code, &[63, 228], &[]);
    let open = |load| {
        fixture_session(
            root.path(),
            code.clone(),
            "选择项目",
            Some(Path::new(&font)),
            load,
            &labels,
        )
    };
    for round in 0..3 {
        let mut rt = open(round > 0)?;
        let choose_second = round == 1;
        enter_choice(&mut rt, choose_second)?;
        let active = wait_for_voice(&mut rt, false)?.0;
        ensure!(
            active == if choose_second { 19200 } else { 9600 },
            "branch on round {round}: {active}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn copied_inner_save_survives_restart_and_resumes_the_first_savepoint() -> Result<()> {
    let root = voice_one_fixture()?;
    let mut code = Vec::new();
    int_command(&mut code, 36); // First SAVEPOINT. Its load branch plays the sentinel.
    code.push(0x11);
    words(&mut code, &[0]);
    command(&mut code, &[63, 272], &[0]); // INNER_SAVE
    command(&mut code, &[63, 274], &[0, 3]); // COPY_INNER_SAVE
    command(&mut code, &[63, 276], &[0]); // CLEAR_INNER_SAVE
    int_command(&mut code, 36); // The normal slot now contains only inner slot 3.
    code.push(0x11);
    words(&mut code, &[1]);
    command(&mut code, &[63, 242], &[]);
    code.push(0x16);
    let restored_inner = code.len() as u32;
    command(&mut code, &[88], &[1]);
    command(&mut code, &[63, 242], &[]);
    code.push(0x16);
    let restored_outer = code.len() as u32;
    command(&mut code, &[63, 273], &[3]); // INNER_LOAD
    for load in [false, true] {
        let mut rt = fixture_session(
            root.path(),
            code.clone(),
            "",
            None,
            load,
            &[restored_inner, restored_outer],
        )?;
        ensure!(
            wait_for_voice(&mut rt, false)?.0 == if load { 9600 } else { 0 },
            "wrong inner resume address after restart"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn drop_promotes_the_stacked_savepoint_after_an_intervening_page() -> Result<()> {
    let root = voice_one_fixture()?;
    let mut code = Vec::new();
    int_command(&mut code, 36);
    code.push(0x11);
    words(&mut code, &[0]); // returning to the first SAVEPOINT plays voice 1
    command(&mut code, &[149], &[]); // STACK_SELPOINT
    int_command(&mut code, 36);
    code.push(0x11);
    words(&mut code, &[1]); // intervening SAVEPOINT must not win
    command(&mut code, &[150], &[]); // DROP_SELPOINT
    int_command(&mut code, 36);
    code.push(0x11);
    words(&mut code, &[2]);
    command(&mut code, &[111], &[]); // CLEAR leaves the frozen slot intact
    command(&mut code, &[63, 242], &[]);
    code.push(0x16);
    let success = code.len() as u32;
    command(&mut code, &[88], &[1]);
    let end = code.len() as u32;
    command(&mut code, &[63, 242], &[]);
    code.push(0x16);
    let labels = [success, end, code.len() as u32];
    command(&mut code, &[63, 228], &[]);
    for load in [false, true] {
        let mut rt = fixture_session(root.path(), code.clone(), "", None, load, &labels)?;
        ensure!(
            wait_for_voice(&mut rt, false)?.0 == if load { 9600 } else { 0 },
            "wrong stacked save"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn copied_inner_save_keeps_a_pending_selection_until_drop() -> Result<()> {
    let root = voice_one_fixture()?;
    let mut code = Vec::new();
    int_command(&mut code, 36);
    code.push(0x11);
    words(&mut code, &[0]);
    command(&mut code, &[149], &[]); // STACK_SELPOINT at the first savepoint
    int_command(&mut code, 36);
    code.push(0x11);
    words(&mut code, &[1]);
    command(&mut code, &[149], &[]); // replace the live candidate
    command(&mut code, &[63, 272], &[0]);
    command(&mut code, &[63, 274], &[0, 3]);
    command(&mut code, &[63, 276], &[0]);
    command(&mut code, &[63, 273], &[3]);
    code.push(0x16);
    let inner = code.len() as u32;
    command(&mut code, &[150], &[]); // DROP_SELPOINT
    command(&mut code, &[63, 228], &[]); // RETURN_TO_SEL
    code.push(0x16);
    let success = code.len() as u32;
    command(&mut code, &[88], &[1]);
    command(&mut code, &[63, 242], &[]);
    code.push(0x16);
    let mut rt = fixture_session(root.path(), code, "", None, false, &[success, inner])?;
    ensure!(
        wait_for_voice(&mut rt, false)?.0 == 9600,
        "wrong stacked inner choice"
    );
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn nested_inner_load_reaches_the_choice_frozen_before_the_copy() -> Result<()> {
    let root = voice_one_fixture()?;
    let mut code = Vec::new();
    for label in 0..3 {
        int_command(&mut code, 36); // SAVEPOINT
        code.push(0x11);
        words(&mut code, &[label]);
        match label {
            0 => command(&mut code, &[149], &[]), // STACK_SELPOINT
            1 => {
                command(&mut code, &[63, 272], &[0]); // keep the pending choice
                command(&mut code, &[150], &[]); // DROP_SELPOINT outside slot 0
                command(&mut code, &[111], &[]); // CLEAR_SELPOINT
            }
            _ => {
                // The savepoint already contains slot 0. Clear the live slot
                // before creating and copying the outer one.
                command(&mut code, &[63, 276], &[0]);
                command(&mut code, &[63, 272], &[4]);
                command(&mut code, &[63, 274], &[4, 5]);
                command(&mut code, &[63, 276], &[4]);
                command(&mut code, &[63, 273], &[5]);
            }
        }
    }
    code.push(0x16);
    let outer = code.len() as u32;
    command(&mut code, &[63, 273], &[0]);
    code.push(0x16);
    let inner = code.len() as u32;
    command(&mut code, &[150], &[]);
    command(&mut code, &[63, 228], &[]); // RETURN_TO_SEL
    code.push(0x16);
    let choice = code.len() as u32;
    command(&mut code, &[88], &[1]);
    command(&mut code, &[63, 242], &[]);
    code.push(0x16);
    let mut rt = fixture_session(root.path(), code, "", None, false, &[choice, inner, outer])?;
    ensure!(
        wait_for_voice(&mut rt, false)?.0 == 9600,
        "wrong nested selection"
    );
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn live_return_reopens_the_choice_with_its_original_arguments() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = voice_one_fixture()?;
    let mut code = vec![1];
    words(&mut code, &[51]);
    message_choice(&mut code, 100);
    code.push(0x11);
    words(&mut code, &[0]);
    code.push(1);
    words(&mut code, &[52]);
    command(&mut code, &[63, 228], &[]);
    command(&mut code, &[63, 242], &[]); // no point is a failure
    code.push(0x16);
    let labels = [code.len() as u32];
    command(&mut code, &[88], &[1]);
    let mut rt = fixture_session(
        root.path(),
        code,
        "选择项目",
        Some(Path::new(&font)),
        false,
        &labels,
    )?;
    enter_choice(&mut rt, false)?;
    enter_choice(&mut rt, true)?;
    ensure!(
        wait_for_voice(&mut rt, false)?.0 == 9600,
        "second choice was not taken"
    );
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn return_warning_accepts_yes_then_continues_after_no() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let root = voice_one_fixture()?;
    let mut code = vec![];
    int_command(&mut code, 36); // explicit SAVEPOINT for a scripted choice
    code.push(3);
    words(&mut code, &[10]);
    command(&mut code, &[1], &[]);
    command(&mut code, &[88], &[1]);
    command(&mut code, &[63, 228], &[1]); // ask before returning
    let mut rt = session(root.path(), code)?;
    let mut replies = 0;
    let mut active = 0;
    let mut visible_ticks = 0;
    let start = Instant::now();
    while !rt.vm_sessions_halted() {
        ensure!(
            start.elapsed() < Duration::from_secs(6),
            "return warning timeout after {replies} replies, {active} frames"
        );
        let ui = &rt.host.engine.ui;
        let visible = ui
            .client_ids()
            .any(|owner| ui.get(owner, 0x5100_0001).is_some());
        if visible {
            visible_ticks += 1;
        } else if visible_ticks != 0 {
            replies += 1;
            visible_ticks = 0;
        }
        rt.tick_control(
            8,
            InputFrame {
                pointer_x: if replies == 0 { 96 } else { 216 },
                pointer_y: 310,
                buttons_pressed: if visible_ticks == 6 {
                    buttons::MOUSE_LEFT
                } else {
                    0
                },
                buttons_down: if (6..10).contains(&visible_ticks) {
                    buttons::MOUSE_LEFT
                } else {
                    0
                },
            },
        )?;
        active += rt
            .host
            .take_pcm_output()
            .iter()
            .filter(|p| p[0].abs() > 0.00001)
            .count();
        std::thread::sleep(Duration::from_millis(2));
    }
    ensure!(
        replies == 2 && active == 19200,
        "replies {replies}, audio {active}"
    );
    Ok(())
}

#[test]
#[ignore = "isolated Summer Pockets Steam Chinese slot and offscreen GPU"]
fn steam_slot_loads_into_a_diagnostic_scene() -> Result<()> {
    steam_slot_probe(None, false)
}

#[test]
#[ignore = "isolated Summer Pockets Steam Chinese slot and offscreen GPU"]
fn steam_slot_dispatches_both_saved_background_channels() -> Result<()> {
    for name in ["$bg_action_start01", "$bg_action_start03"] {
        steam_slot_probe(Some(name), false)?;
    }
    Ok(())
}

#[test]
#[ignore = "isolated Summer Pockets Steam Chinese slot and offscreen GPU"]
fn steam_slot_preserves_farcall_caller_through_load_after_call() -> Result<()> {
    steam_slot_probe(None, true)
}

fn steam_slot_probe(action: Option<&str>, after: bool) -> Result<()> {
    let source = std::env::var_os("CRYSIRROR_TEST_SIGLUS_SAVES").context("save fixture")?;
    let original = fs::read(Path::new(&source).join("0000.sav"))?;
    let root = voice_one_fixture()?;
    let saves = root.path().join("state/siglus/fixture/save");
    fs::create_dir_all(&saves)?;
    fs::write(saves.join("0000.sav"), &original)?;
    let read = fs::read(Path::new(&source).join("read.sav"))?;
    fs::write(saves.join("read.sav"), &read)?;
    for file in ["config.sav", "0000.png"] {
        fs::copy(Path::new(&source).join(file), saves.join(file))?;
    }

    let g00 = Path::new(&source).join("g00").canonicalize()?;
    let target = root.path().join("game/g00");
    fs::create_dir(&target)?;
    for name in [
        "___sp_staffcredit.g00",
        "__sys_mw01_mcur00.g00",
        "__sys_mw01a.g00",
        "__sys_mw01b.g00",
        "__sys_mw_info00.g00",
        "bg904a.g00",
        "sfight_battle_mw.g00",
    ] {
        fs::copy(g00.join(name), target.join(name))?;
    }
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    // The slot contains a prologue continuation and a FARCALL caller.
    // Put diagnostic instructions only at these two addresses. An incorrect
    // return falls through to EOF instead of playing the second sentinel.
    fn chunk(code: Vec<u8>) -> Vec<u8> {
        let mut header = [0u32; 33];
        header[0] = 132;
        for i in (1..33).step_by(2) {
            header[i] = 132;
        }
        header[2] = code.len() as u32;
        header[9] = 132 + header[2];
        header[10] = 1;
        let mut chunk = Vec::new();
        words(&mut chunk, &header);
        chunk.extend(code);
        words(&mut chunk, &[0]);
        chunk
    }
    let thumb = image::open(Path::new(&source).join("0000.png"))?.to_rgb8();
    // Diagnostic SET_POS only. The native slot contains two running channels
    // on background 1. Resolve each saved command by its own name and verify
    // that it can change the scene during the suspended caller's audio wait.
    fn position_probe(name: &str) -> Vec<u8> {
        // Use the saved action reference and its object argument. Both
        // channels carry seven integers, but their second arguments differ.
        let mut code = vec![0x16];
        for (slot, form) in [1210, 1310, 10, 10, 10, 10, 10, 10, 10]
            .into_iter()
            .enumerate()
        {
            code.push(7); // DEC_PROP
            words(&mut code, &[form, slot as u32]);
        }
        code.push(9); // ARG
        let property = |code: &mut Vec<u8>, index: u32| {
            code.extend([8, 2]); // ELM_POINT, PUSH
            words(code, &[10, (125 << 24) | index]);
            code.push(5); // PROPERTY
        };
        // Only recentre when the counter resumed from the slot, and the
        // correct channel reached this callback. No motion curve is assumed.
        property(&mut code, 0);
        for member in [0, 1] {
            // frame_action.counter.get
            code.push(2);
            words(&mut code, &[10, member]);
        }
        code.push(0x30);
        words(&mut code, &[0, 0, 0, 10]);
        code.push(2);
        words(&mut code, &[10, 4846]);
        code.push(0x22);
        words(&mut code, &[10, 10]);
        code.push(0x13); // GREATER_EQUAL
        property(&mut code, 3);
        code.push(2);
        words(
            &mut code,
            &[10, if name.ends_with("01") { 500 } else { 1000 }],
        );
        code.push(0x22);
        words(&mut code, &[10, 10]);
        code.extend([0x10, 0x22]); // EQUAL, OPERATE_2
        words(&mut code, &[10, 10]);
        code.extend([0x20, 0x12]); // LOGICAL_AND, GOTO_FALSE
        words(&mut code, &[0]);
        property(&mut code, 1);
        for value in [48, 0, 0] {
            // object.set_pos(0, 0)
            code.push(2);
            words(&mut code, &[10, value]);
        }
        code.push(0x30);
        words(&mut code, &[0, 2, 10, 10, 0, 0]);
        let ret = code.len() as u32;
        code.push(0x15);
        words(&mut code, &[0]);
        let mut chunk = scene_chunk(code, "", &[ret]);
        let end = chunk.len() as u32;
        for (i, value) in [end, 1, end + 4, 1, end + 12, 1].into_iter().enumerate() {
            let pos = 4 * (19 + i);
            chunk[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
        }
        words(&mut chunk, &[1, 0, name.encode_utf16().count() as u32]);
        chunk.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        chunk
    }
    let mut digest = None;
    for reload in [false, true] {
        let mut code = Vec::new();
        if reload {
            command(&mut code, &[63, 269], &[0, 0, u32::from(after)]);
        } else {
            command(&mut code, &[63, 256], &[0, 0, 0, u32::from(after)]);
        }
        code.resize(4496, 0x16);
        int_command(&mut code, 36); // A new snapshot, not a copy of the imported bytes
        code.push(3);
        words(&mut code, &[10]);
        command(&mut code, &[88], &[1]);
        code.push(0x15); // RETURN
        words(&mut code, &[0]);
        let mut caller = vec![0x16; 0x1825];
        command(&mut caller, &[88], &[1]);
        command(&mut caller, &[63, 242], &[]);
        caller.push(0x16);
        let mut scenes = vec![
            ("10_プロローグ0725", chunk(code)),
            ("00_シナリオフロー", chunk(caller)),
        ];
        if let Some(name) = action {
            scenes.push(("_stage_action", position_probe(name)));
        }
        let mut options = String::from(concat!(
            "#WAKU.BTN.CNT=60\n#FLAG.CNT=3000\n#OBJECT.CNT=400\n",
            "#SAVE_THUMB.USE=1\n#SAVE_THUMB.TYPE=1\n#SAVE_THUMB.SIZE=354,199\n"
        ));
        if after {
            // Exercise a separate post-load scene above the saved FARCALL.
            // The imported slot supplies the original frame and stack.
            options.push_str("#LOAD.WIPE=0,320\n#LOAD_AFTER_CALL=\"after\"\n");
            let mut callback = vec![1];
            words(&mut callback, &[721]);
            command(&mut callback, &[88], &[1]);
            callback.push(0x15);
            words(&mut callback, &[0]);
            scenes.push(("after", chunk(callback)));
        }
        let open = |scenes: &[(&str, Vec<u8>)]| {
            start_fixture(
                root.path(),
                scenes,
                Some(Path::new(&font)),
                false,
                &options,
                [1920, 1080],
            )
        };
        if !reload {
            let mut broken = open(&scenes[..1])?;
            let error = wait_for_voice(&mut broken, false).unwrap_err();
            ensure!(
                format!("{error:#}").contains("saved caller scene not found"),
                "{error:#}"
            );
            drop(broken);
            ensure!(
                fs::read(saves.join("0000.sav"))? == original && !saves.join("0013.sav").exists(),
                "failed load published a slot"
            );
        }
        ensure!(
            fs::read(saves.join("read.sav"))? == read,
            "failed load replaced read flags"
        );
        let mut rt = open(&scenes)?;
        let start = Instant::now();
        let mut active = 0;
        let mut captured = false;
        let mut levels = Vec::new();
        let extra = if after { 9600 } else { 0 };
        while !rt.vm_sessions_halted() {
            ensure!(
                start.elapsed() < Duration::from_secs(12),
                "slot wait timeout"
            );
            rt.tick_control(8, Default::default())?;
            active += rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|p| p[0].abs() > 0.00001)
                .count();
            if after
                && active == 0
                && let Some(id) = rt.host.scene.visuals().keys().next()
            {
                let image = rt
                    .assets
                    .surface(id.client, &format!("__surface/{}", id.local))
                    .context("missing wipe image")?;
                let level = image
                    .rgba
                    .chunks_exact(4)
                    .step_by(127)
                    .map(|p| u64::from(p[0]))
                    .sum::<u64>();
                if levels.last() != Some(&level) {
                    levels.push(level);
                }
            }
            if after && (2400..4800).contains(&active) {
                let status = rt.inspect();
                ensure!(
                    status["sessions"][0]["native"]["native"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("line=721 "),
                    "saved continuation ran before post-load callback"
                );
            }
            if active >= extra + 4800 && !captured {
                let id = rt
                    .host
                    .scene
                    .visuals()
                    .keys()
                    .next()
                    .context("missing stage")?;
                let image = rt
                    .assets
                    .surface(id.client, &format!("__surface/{}", id.local))
                    .context("missing image")?;
                let pixels = image
                    .rgba
                    .chunks_exact(4)
                    .filter(|p| p[0].abs_diff(p[2]) > 15)
                    .count();
                ensure!(pixels > 10000, "missing restored color image");
                captured = true;
                let frame =
                    image::RgbaImage::from_raw(image.width, image.height, image.rgba.to_vec())
                        .context("frame size")?;
                let small = image::imageops::resize(
                    &frame,
                    thumb.width(),
                    thumb.height(),
                    image::imageops::FilterType::Triangle,
                );
                let delta = small
                    .pixels()
                    .zip(thumb.pixels())
                    .map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c]) as u64).sum::<u64>())
                    .sum::<u64>();
                let mae = delta as f64 / thumb.as_raw().len() as f64;
                eprintln!(
                    "thumbnail dimensions {:?} mean RGB delta {mae:.2}",
                    thumb.dimensions()
                );
                if action.is_some() {
                    ensure!(
                        mae < 15.0,
                        "background callback {action:?} failed to recenter: {mae:.2}"
                    );
                }
                let hash = blake3::hash(&image.rgba);
                ensure!(
                    *digest.get_or_insert(hash) == hash,
                    "frame changed after save and reload"
                );
                eprintln!(
                    "resume {reload} {}x{} color pixels {pixels}",
                    image.width, image.height
                );
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        ensure!(
            active == extra + 19200,
            "saved position and caller: {active} frames"
        );
        ensure!(captured, "no frame captured");
        if after {
            // Sample red intensity across the native 1080p surface before
            // the post-load voice starts. Require black, a blend and FRONT.
            let peak = levels.iter().copied().max().unwrap_or(0);
            ensure!(
                peak > 100_000
                    && levels.first().is_some_and(|&x| x < peak / 20)
                    && levels.iter().any(|&x| x > peak / 10 && x < peak * 9 / 10),
                "missing load wipe levels: {levels:?}"
            );
        }
        drop(rt);
        ensure!(
            fs::read(saves.join("0000.sav"))? == original,
            "slot changed"
        );
        ensure!(
            fs::read(saves.join("0000.png"))? == fs::read(Path::new(&source).join("0000.png"))?,
            "slot thumbnail changed"
        );
        let saved_thumb = image::open(saves.join("0013.png"))?.to_rgba8();
        ensure!(
            saved_thumb.dimensions() == thumb.dimensions(),
            "wrong end-save thumbnail dimensions"
        );
        ensure!(
            saved_thumb.pixels().all(|p| p[3] == 255),
            "transparent end-save thumbnail"
        );
        ensure!(
            saved_thumb.pixels().any(|p| p[0].abs_diff(p[2]) > 15),
            "empty end-save thumbnail"
        );
        let progress = fs::read(saves.join("read.sav"))?;
        ensure!(
            progress == read,
            "read flags replaced ({} to {} bytes)",
            read.len(),
            progress.len()
        );
        crysirror_siglus_integrated::validate_native_save(
            "config.sav",
            &fs::read(saves.join("config.sav"))?,
        )?;
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn backlog_retains_wrapped_entries_and_open_message_on_reload() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut code = Vec::new();
    for n in 1..=5 {
        backlog_row(&mut code);
        command(&mut code, &[145, 4], &[n, 7]); // ADD_KOE
    }
    command(&mut code, &[36], &[]);
    command(&mut code, &[145, 4], &[6, 7]); // same entry after load
    command(&mut code, &[63, 310], &[]); // MSG_BACK_LOAD also writes the adapter diagnostic dump
    let scenes = [("entry", scene_chunk(code, "row", &[]))];
    let export = root.path().join("state/siglus/fixture/save/msg_back.txt");
    for load in [false, true] {
        let mut rt = start_fixture(
            root.path(),
            &scenes,
            None,
            load,
            "#MSGBK.HISTORY_CNT=3\n",
            [800, 600],
        )?;
        wait_for_voice(&mut rt, false)?;
        drop(rt);
        let log = fs::read_to_string(&export)?;
        let rows: Vec<_> = log
            .lines()
            .filter(|line| line.starts_with("KOE:"))
            .collect();
        ensure!(
            rows == ["KOE: 3 7", "KOE: 4 7", "KOE: 5 7", "KOE: 6 7"],
            "wrapped history after load={load}: {log:?}"
        );
        ensure!(
            log.matches("-- entry").count() == 3,
            "open history entry dropped: {log:?}"
        );
        fs::remove_file(&export)?;
    }
    Ok(())
}

fn backlog_row(code: &mut Vec<u8>) {
    code.extend([8, 2]);
    words(code, &[10, 145]); // MSGBK
    code.push(2);
    words(code, &[10, 1]); // INSERT_MSG
    code.push(2);
    words(code, &[20, 0]);
    code.push(0x30);
    words(code, &[0, 1, 20, 0, 0]);
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn backlog_last_cell_and_hanging_marks_reach_the_frame() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let capture = |text: &str, cols: u32, margin: u32| -> Result<Vec<(usize, usize)>> {
        let root = tempfile::tempdir()?;
        let mut code = Vec::new();
        backlog_row(&mut code);
        command(&mut code, &[63, 192], &[]);
        command(&mut code, &[13], &[]);
        let scenes = [("entry", scene_chunk(code, text, &[]))];
        let options = format!(
            "#MSGBK.WINDOW_POS=0,0\n#MSGBK.WINDOW_SIZE=800,600\n#MSGBK.MESSAGE_POS=100\n\
             #MSGBK.DISP_MARGIN=0,0,{margin},0\n#MSGBK.MOJI_SIZE=25\n\
             #MSGBK.MOJI_CNT={cols},3\n#MSGBK.MOJI_SPACE=0,6\n"
        );
        let mut rt = start_fixture(
            root.path(),
            &scenes,
            Some(Path::new(&font)),
            false,
            &options,
            [800, 600],
        )?;
        let start = Instant::now();
        loop {
            ensure!(
                !rt.vm_sessions_halted() && start.elapsed() < Duration::from_secs(5),
                "no history text for {text:?}"
            );
            rt.tick_control(12, Default::default())?;
            if let Some(id) = rt.host.scene.visuals().keys().next()
                && let Some(frame) = rt
                    .assets
                    .surface(id.client, &format!("__surface/{}", id.local))
            {
                let mut ink = vec![];
                for (y, row) in frame
                    .rgba
                    .chunks_exact(4 * frame.width as usize)
                    .enumerate()
                    .skip(240)
                    .take(120)
                {
                    for (x, pixel) in row.chunks_exact(4).enumerate().skip(96).take(116) {
                        if pixel[..3].iter().any(|&v| v > 100) {
                            ink.push((x, y));
                        }
                    }
                }
                if !ink.is_empty() {
                    return Ok(ink);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    // Widening a row with an allowed hanging mark cannot change its baseline
    // or reveal missing pixels. Only the display margin may clip the image.
    for (text, last) in [("ABCD", 136), ("一二。", 150)] {
        let wide = capture(text, 6, 0)?;
        let narrow = capture(text, 2, 0)?;
        ensure!(
            wide.iter().any(|&(x, _)| x >= last),
            "missing final glyph in {text:?}"
        );
        ensure!(
            narrow == wide,
            "last cell changed for {text:?}: {} vs {} pixels",
            narrow.len(),
            wide.len()
        );
        if text == "一二。" {
            let clipped = capture(text, 2, 650)?;
            let expected: Vec<_> = wide.into_iter().filter(|&(x, _)| x < 150).collect();
            ensure!(
                clipped == expected,
                "display margin did not crop the hanging mark"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU, Chinese font and a local Summer Pockets Steam voice pack"]
fn steam_history_replay_resumes_with_the_next_clip_after_restart() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let root = voice_one_fixture()?;
    let game = root.path().join("game");
    let pack = std::env::var_os("CRYSIRROR_TEST_SUMMER_VOICE").context("z2062.ovk fixture")?;
    fs::copy(pack, game.join("koe/z2062.ovk"))?;
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    image::RgbaImage::from_pixel(32, 20, image::Rgba([0, 255, 0, 255]))
        .save(game.join("replay.png"))?;
    let mut code = Vec::new();
    // Wrap the history ring. Only the newest message has a replay icon,
    // and no slider is configured. Opening at the oldest row hides the icon.
    for _ in 0..19 {
        backlog_row(&mut code);
    }
    backlog_row(&mut code);
    command(&mut code, &[145, 4], &[206200036, 7]);
    command(&mut code, &[145, 4], &[1, 8]);
    command(&mut code, &[63, 192], &[]); // OPEN_MSG_BACK
    command(&mut code, &[36], &[]); // SAVEPOINT after the first replay
    command(&mut code, &[63, 192], &[]);
    let scenes = [("entry", scene_chunk(code, "历史记录", &[]))];
    for load in [false, true] {
        let mut rt = start_fixture(
            root.path(),
            &scenes,
            Some(Path::new(&font)),
            load,
            "#MSGBK.HISTORY_CNT=12\n#MSGBK_ITEM.KOE_BTN.FILE=\"replay.png\"\n#MSGBK_ITEM.KOE_BTN.POS=200,0\n",
            [800, 600],
        )?;
        let start = Instant::now();
        let mut tick = |x, y, buttons_down| -> Result<(usize, Option<(i32, i32)>)> {
            ensure!(
                start.elapsed() < Duration::from_secs(10) && !rt.vm_sessions_halted(),
                "backlog ended or timed out"
            );
            rt.tick_control(
                10,
                InputFrame {
                    pointer_x: x,
                    pointer_y: y,
                    buttons_down,
                    ..Default::default()
                },
            )?;
            let active = rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|p| p[0].abs() > 0.00001)
                .count();
            let icon = if x == 0 {
                rt.host
                    .scene
                    .visuals()
                    .keys()
                    .next()
                    .and_then(|id| {
                        rt.assets
                            .surface(id.client, &format!("__surface/{}", id.local))
                    })
                    .and_then(|frame| {
                        frame
                            .rgba
                            .chunks_exact(4)
                            .position(|p| p[1] > 200 && p[0] < 20 && p[2] < 20)
                            .map(|n| {
                                (
                                    (n as u32 % frame.width) as i32 + 2,
                                    (n as u32 / frame.width) as i32 + 2,
                                )
                            })
                    })
            } else {
                None
            };
            std::thread::sleep(Duration::from_millis(2));
            Ok((active, icon))
        };
        // The original recording has 39,578 non-silent frames. The generated
        // WAV has 9,600. Restart resumes at the WAV, then wraps to the OVK.
        let clips: &[usize] = if load { &[9600, 39578] } else { &[39578, 9600] };
        for (index, &expected) in clips.iter().enumerate() {
            let (x, y) = loop {
                let (n, icon) = tick(0, 0, 0)?;
                ensure!(n == 0, "unsolicited playback");
                if let Some(pos) = icon {
                    break pos;
                }
            };
            let mut active = 0;
            for i in 0..120 {
                let down = if (5..9).contains(&i) {
                    buttons::MOUSE_LEFT
                } else {
                    0
                };
                active += tick(x, y, down)?.0;
            }
            ensure!(
                active == expected,
                "load={load}, clip={index}, at {x},{y}: {active} expected {expected}"
            );
            if index == 0 && load {
                continue;
            }
            tick(x, y, buttons::ESCAPE)?;
        }
        wait_for_voice(&mut rt, false)?;
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU, Chinese font and the Steam read.sav fixture"]
fn steam_read_progress_survives_different_scene_tables() -> Result<()> {
    let source = std::env::var_os("CRYSIRROR_TEST_SIGLUS_SAVES").context("save fixture")?;
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = tempfile::tempdir()?;
    let saves = root.path().join("state/siglus/fixture/save");
    fs::create_dir_all(&saves)?;
    let path = saves.join("read.sav");
    fs::copy(Path::new(&source).join("read.sav"), &path)?;
    let count = |data: &[u8]| u32::from_le_bytes(data[12..16].try_into().unwrap());
    let original = count(&fs::read(&path)?);
    // Each diagnostic pack uses the same name with a different read-flag
    // table. A revisit must find the old bit without creating another row.
    for flags in [1u32, 2, 1, 2] {
        let mut chunk = scene_chunk(text_page(), "已读测试", &[]);
        let end = chunk.len() as u32;
        chunk[31 * 4..32 * 4].copy_from_slice(&end.to_le_bytes());
        chunk[32 * 4..33 * 4].copy_from_slice(&flags.to_le_bytes());
        words(&mut chunk, &vec![42; flags as usize]);
        let before = fs::read(&path)?;
        let mut rt = start_fixture(
            root.path(),
            &[("diagnostic", chunk)],
            Some(Path::new(&font)),
            false,
            "",
            [800, 600],
        )?;
        advance_text_page(&mut rt)?;
        drop(rt);
        let bytes = fs::read(&path)?;
        crysirror_siglus_integrated::validate_native_save("read.sav", &bytes)?;
        ensure!(
            count(&bytes) == (original + flags).max(count(&before)),
            "unexpected row count {} after {flags} flags (original {original})",
            count(&bytes)
        );
        if count(&before) == original + 2 {
            ensure!(before == bytes, "already-read page rewrote progress");
        }
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn mwnd_controls_preserve_script_indices_and_skip_inactive_rows() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    for (action, expected) in [
        (buttons::MOUSE_LEFT, 5),
        (buttons::ENTER, 5),
        (buttons::SPACE, 1),
    ] {
        let root = voice_one_fixture()?;
        let mut code = vec![1];
        words(&mut code, &[51]);
        code.extend([8, 2]);
        words(&mut code, &[10, 88]); // EXKOE_PLAY_WAIT(result == expected)
        code.extend([8, 2]);
        words(&mut code, &[10, 19]);
        // Hidden, enabled, hidden, disabled (red), reserved blank, enabled.
        let mut args = vec![];
        for (state, color) in [(0, 0), (1, 0), (0, 0), (2, 9), (3, 4), (1, 0)] {
            for (form, value) in [(20, 0), (10, state), (10, color)] {
                code.push(2);
                words(&mut code, &[form, value]);
                args.push(form);
            }
        }
        code.push(0x30);
        words(&mut code, &[0, args.len() as u32]);
        args.reverse();
        words(&mut code, &args);
        words(&mut code, &[0, 10, 0]);
        code.push(2);
        words(&mut code, &[10, expected]);
        code.push(0x22);
        words(&mut code, &[10, 10]);
        code.extend([0x10, 0x30]);
        words(&mut code, &[0, 1, 10, 0, 0]);
        let scenes = [("entry", scene_chunk(code, "选择项目", &[]))];
        let mut rt = start_fixture(
            root.path(),
            &scenes,
            Some(Path::new(&font)),
            false,
            "#MWND.CNT=3\n#MWND.DEFAULT_SEL_MWND_NO=2\n#MWND.002.WINDOW_POS=0,70\n#MWND.002.MESSAGE_POS=70,40\n#COLOR_TABLE.009=255,0,0\n",
            [800, 600],
        )?;
        let mut rows = Vec::new();
        let start = Instant::now();
        for frame in 0..80 {
            ensure!(
                !rt.vm_sessions_halted() && start.elapsed() < Duration::from_secs(6),
                "inactive row accepted at frame {frame}"
            );
            if frame == 30 {
                let id = rt
                    .host
                    .scene
                    .visuals()
                    .keys()
                    .next()
                    .context("missing choice frame")?;
                let image = rt
                    .assets
                    .surface(id.client, &format!("__surface/{}", id.local))
                    .context("choice image")?;
                let mut lit = false;
                for (y, line) in image
                    .rgba
                    .chunks_exact(4 * image.width as usize)
                    .enumerate()
                {
                    let visible = line.chunks_exact(4).any(|p| p[0] > 150);
                    if visible && !lit {
                        rows.push(y as i32);
                    }
                    lit = visible;
                }
                ensure!(
                    rows.len() == 3
                        && rows[0] < 250
                        && (rows[2] - rows[1]) == 2 * (rows[1] - rows[0]),
                    "unexpected selection rows {rows:?}"
                );
                let red = image
                    .rgba
                    .chunks_exact(4 * image.width as usize)
                    .skip(rows[1] as usize)
                    .take(24)
                    .any(|line| {
                        line.chunks_exact(4)
                            .any(|p| p[0] > 150 && p[1] < 30 && p[2] < 30)
                    });
                ensure!(red, "disabled item did not use its script color");
            }
            let y = match frame {
                31..42 => rows[1] + 5,                 // disabled
                42..54 => (rows[1] + rows[2]) / 2 + 5, // hidden gap
                60.. if action == buttons::MOUSE_LEFT => rows[2] + 5,
                _ => 0,
            };
            let down = match frame {
                33..38 | 44..49 => buttons::MOUSE_LEFT,
                56..60 if action == buttons::ENTER => buttons::DOWN,
                68..74 => action,
                _ => 0,
            };
            rt.tick_control(
                8,
                InputFrame {
                    pointer_x: 76,
                    pointer_y: y,
                    buttons_down: down,
                    ..Default::default()
                },
            )?;
            if frame < 68 {
                ensure!(
                    rt.host.take_pcm_output().iter().all(|p| p[0] == 0.0),
                    "disabled row triggered playback"
                );
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        let remaining = wait_for_voice(&mut rt, false)?.0;
        ensure!(
            remaining > 0,
            "wrong branch for action {action}, expected {expected}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn backlog_button_states_and_sound_follow_pointer_capture() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = tempfile::tempdir()?;
    let sounds = install_syscom_sounds(root.path())?;
    image::RgbaImage::from_pixel(26, 16, image::Rgba([0, 255, 0, 255]))
        .save(root.path().join("game/close.png"))?;
    let mut code = Vec::new();
    backlog_row(&mut code);
    command(&mut code, &[63, 192], &[]);
    command(&mut code, &[13], &[]);
    let scenes = [("entry", scene_chunk(code, "记录测试", &[]))];
    let options = format!(
        r#"{sounds}
#MSGBK.WINDOW_POS=10,10
#MSGBK_ITEM.CLOSE_BTN.FILE="close.png"
#MSGBK_ITEM.CLOSE_BTN.POS=600,100
#MSGBK_ITEM.CLOSE_BTN.ACTION=1
#BUTTON.ACTION.001.HIT=0,4,0,255,0,0
#BUTTON.ACTION.001.PUSH=0,8,0,255,0,0
#MSGBK_ITEM.CLOSE_BTN.SE=1
#BUTTON.SE.001.HIT=4
#BUTTON.SE.001.PUSH=5
#BUTTON.SE.001.DECIDE=7
"#
    );
    let mut rt = start_fixture(
        root.path(),
        &scenes,
        Some(Path::new(&font)),
        false,
        &options,
        [800, 600],
    )?;
    // The worker can still be compiling GPU pipelines at the first tick.
    // Start the timed pointer sequence once the first redraws have arrived.
    let start = Instant::now();
    loop {
        rt.tick_control(12, InputFrame::default())?;
        ensure!(rt.host.take_pcm_output().iter().all(|p| p[0] == 0.), "unexpected startup sound");
        let info = rt.inspect();
        let frames = info["sessions"][0]["native"]["native"]
            .as_str()
            .and_then(|s| s.split_once("redraws="))
            .and_then(|(_, n)| n.parse::<u32>().ok())
            .unwrap_or(0);
        if frames >= 3 {
            break;
        }
        ensure!(start.elapsed() < Duration::from_secs(5), "history did not redraw: {info}");
        std::thread::sleep(Duration::from_millis(2));
    }
    // Pointer stays inside the original bounds even as the visual moves past it.
    // The first release outside must cancel. The second closes the window.
    for (x, down, left, samples) in [
        (0, false, Some(610), 0),
        (612, false, Some(614), 960),
        (613, false, Some(614), 0),
        (613, true, Some(618), 1920),
        (500, true, Some(610), 0),
        (500, false, Some(610), 0),
        (612, false, Some(614), 960),
        (612, true, Some(618), 1920),
        (612, false, None, 2880),
    ] {
        let mut audible = 0;
        for _ in 0..32 {
            rt.tick_control(
                12,
                InputFrame {
                    pointer_x: x,
                    pointer_y: 114,
                    buttons_down: if down { buttons::MOUSE_LEFT } else { 0 },
                    ..Default::default()
                },
            )?;
            audible += rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|p| p[0] != 0.)
                .count();
            std::thread::sleep(Duration::from_millis(2));
        }
        let id = rt
            .host
            .scene
            .visuals()
            .keys()
            .next()
            .context("missing history output")?;
        let frame = rt
            .assets
            .surface(id.client, &format!("__surface/{}", id.local))
            .context("missing frame")?;
        let actual = frame
            .rgba
            .chunks_exact(4 * frame.width as usize)
            .nth(114)
            .context("button row")?
            .chunks_exact(4)
            .position(|p| p[1] > 200 && p[0] < 20 && p[2] < 20);
        ensure!(
            actual == left && audible == samples,
            "at x={x}, down={down}: left {actual:?}, PCM {audible}, expected {left:?}, {samples}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn backlog_click_restores_the_selected_message_wait() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    for (interval, via_text, expected_line, callback) in [
        (1, false, 45, None),
        (2, true, 43, None),
        (1, true, 45, Some("entry")),
        (2, false, 43, Some("history")),
    ] {
        let root = tempfile::tempdir()?;
        let game = root.path().join("game");
        fs::create_dir_all(&game)?;
        image::RgbaImage::from_pixel(26, 16, image::Rgba([0, 255, 0, 255]))
            .save(game.join("jump.png"))?;
        let mut code = Vec::new();
        command(&mut code, &[59], &[]);
        for flag in 0..3 {
            code.push(1);
            words(&mut code, &[42 + 2 * flag]);
            code.push(2);
            words(&mut code, &[20, 0]);
            code.push(0x31);
            words(&mut code, &[flag]);
            code.push(1);
            words(&mut code, &[43 + 2 * flag]);
            command(&mut code, &[13], &[]); // PP
            command(&mut code, &[11], &[]); // CLEAR
        }
        code.push(1);
        words(&mut code, &[51]);
        command(&mut code, &[63, 192], &[]);
        // A configured LOAD_CALL enters a user command and may ask
        // MSG_BACK_LOAD to show the same native confirmation dialog.
        command(&mut code, &[63, 242], &[]);
        code.push(0x16);
        let offset = code.len() as u32;
        code.push(1);
        words(&mut code, &[88]);
        command(&mut code, &[63, 310], &[1, 0, 0]);
        code.push(0x15);
        words(&mut code, &[0]);
        let mut chunk = scene_chunk(code, "记录测试", &[]);
        let end = chunk.len() as u32;
        for (i, value) in [end, 1, end + 4, 1, end + 12, 1].into_iter().enumerate() {
            let pos = 4 * (19 + i);
            chunk[pos..pos + 4].copy_from_slice(&value.to_le_bytes());
        }
        words(&mut chunk, &[offset, 0, 5]);
        chunk.extend("$jump".encode_utf16().flat_map(u16::to_le_bytes));
        let scenes = [("entry", chunk.clone()), ("history", chunk)];
        let mut options = format!(
            "#MESSAGE_BACK_SAVE.CNT=2\n#MESSAGE_BACK_SAVE.INTERVAL={interval}\n#MSGBK.MSG_CLICK_ACTION=2\n#MSGBK_ITEM.LOAD_BTN.FILE=\"jump.png\"\n#MSGBK_ITEM.LOAD_BTN.POS=200,0\n"
        );
        options.push_str(install_syscom_sounds(root.path())?);
        options.push_str("#LOAD.WIPE=0,96\n");
        if let Some(name) = callback {
            options.push_str(&format!("#MSGBK.LOAD_CALL=\"{name}\",\"$jump\"\n"));
        }
        let mut rt = start_fixture(
            root.path(),
            &scenes,
            Some(Path::new(&font)),
            false,
            &options,
            [800, 600],
        )?;
        let mut active = 0;
        let mut phase = 0;
        let mut frames = 0;
        let mut target = (0, 0);
        let start = Instant::now();
        loop {
            let info = rt.inspect();
            let status = info["sessions"][0]["native"]["native"]
                .as_str()
                .unwrap_or_default();
            ensure!(
                start.elapsed() < Duration::from_secs(12) && !rt.vm_sessions_halted(),
                "phase {phase} frames {frames} at {status}"
            );
            let ui = &rt.host.engine.ui;
            let modal = ui
                .client_ids()
                .any(|owner| ui.get(owner, 0x5100_0001).is_some());
            let mut input = InputFrame::default();
            if phase < 3 {
                if frames >= 30 || status.contains(&format!("line={} ", 43 + phase * 2)) {
                    frames += 1;
                    if (30..35).contains(&frames) {
                        input.buttons_down = buttons::ENTER;
                    }
                    if frames == 36 {
                        phase += 1;
                        frames = 0;
                    }
                }
            } else if phase == 3 || phase == 5 {
                if status.contains("line=51 ") && !modal {
                    frames += 1;
                    if frames == 22 {
                        let id = rt
                            .host
                            .scene
                            .visuals()
                            .keys()
                            .next()
                            .context("no history window")?;
                        let frame = rt
                            .assets
                            .surface(id.client, &format!("__surface/{}", id.local))
                            .context("history image")?;
                        let mut rows = vec![];
                        let mut prev = false;
                        for (y, line) in frame
                            .rgba
                            .chunks_exact(4 * frame.width as usize)
                            .enumerate()
                        {
                            let green = line
                                .chunks_exact(4)
                                .any(|p| p[0] < 30 && p[1] > 200 && p[2] < 30);
                            if green && !prev {
                                rows.push(y as i32);
                            }
                            prev = green;
                        }
                        ensure!(
                            rows.len() == 2,
                            "expected two available jumps, got {rows:?}"
                        );
                        target = (if via_text { 48 } else { 244 }, rows[0] + 5);
                    }
                    (input.pointer_x, input.pointer_y) = target;
                    if (26..30).contains(&frames) {
                        input.buttons_down = buttons::MOUSE_LEFT;
                    }
                    if frames == 31 {
                        phase += 1;
                        frames = 0;
                    }
                } else if modal {
                    phase += 1;
                    frames = 0;
                }
            } else if phase == 4 || phase == 6 {
                if modal {
                    ensure!(
                        callback.is_none_or(|name| status.contains("line=88 ")
                            && status.contains(&format!("Some(\"{name}\")"))),
                        "confirmation did not enter LOAD_CALL: {status}"
                    );
                    frames += 1;
                    input.pointer_x = if phase == 4 { 216 } else { 96 };
                    input.pointer_y = 310;
                    if (6..10).contains(&frames) {
                        input.buttons_down = buttons::MOUSE_LEFT;
                    }
                    if frames == 6 {
                        input.buttons_pressed = buttons::MOUSE_LEFT;
                    }
                } else if frames >= 6 {
                    phase += 1;
                    frames = 0;
                }
            } else if status.contains(&format!("line={expected_line} ")) {
                frames += 1;
                if frames >= 30 {
                    let id = rt
                        .host
                        .scene
                        .visuals()
                        .keys()
                        .next()
                        .context("missing restored message")?;
                    let image = rt
                        .assets
                        .surface(id.client, &format!("__surface/{}", id.local))
                        .context("restored message frame")?;
                    let text_pixels = image
                        .rgba
                        .chunks_exact(4)
                        .filter(|p| p[0] > 150 && p[1] > 150 && p[2] > 150)
                        .count();
                    ensure!(
                        text_pixels > 100,
                        "restored the wait without its message: {text_pixels}"
                    );
                    break;
                }
            }
            rt.tick_control(12, input)?;
            let audible = rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|p| p[0] != 0.)
                .count();
            ensure!(audible == 0 || phase >= 6, "history played sound on cancel");
            active += audible;
            std::thread::sleep(Duration::from_millis(2));
        }
        ensure!(
            active == if callback.is_none() { 1920 } else { 0 },
            "history sound {active}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn automatic_choice_save_restores_both_operand_stacks() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    for (op, automatic) in [(19, true), (100, true), (76, true), (19, false)] {
        let root = voice_one_fixture()?;
        let mut code = vec![1];
        words(&mut code, &[51]);
        if !automatic {
            command(&mut code, &[64, 38], &[]); // SCRIPT.SET_AUTO_SAVEPOINT_OFF
        }
        // While SEL is awaiting input, the outer EXKOE command and the
        // choices occupy two different element points on the integer stack.
        code.extend([8, 2]);
        words(&mut code, &[10, 88]);
        message_choice(&mut code, op);
        code.push(2);
        words(&mut code, &[10, 1]);
        code.push(0x22);
        words(&mut code, &[10, 10]);
        code.extend([0x10, 0x30]);
        words(&mut code, &[0, 1, 10, 0, 0]);
        let slot = root.path().join("state/siglus/fixture/save/0013.sav");
        for load in [false, true] {
            let mut rt = fixture_session(
                root.path(),
                code.clone(),
                "再选一次",
                Some(Path::new(&font)),
                load,
                &[],
            )?;
            if op == 76 {
                // Default SELBTN ignores input during its 500 ms opening animation.
                // Send an early decision, then wait for the generated buttons.
                use crysirror_core::service::{InputFrame, buttons};
                let start = Instant::now();
                let mut frames = 0;
                while start.elapsed() < Duration::from_millis(800) || frames < 100 {
                    rt.tick_control(
                        10,
                        InputFrame {
                            buttons_down: if (4..9).contains(&frames) {
                                buttons::ENTER
                            } else {
                                0
                            },
                            ..Default::default()
                        },
                    )?;
                    ensure!(!rt.vm_sessions_halted(), "early SELBTN decision");
                    rt.host.take_pcm_output();
                    std::thread::sleep(Duration::from_millis(4));
                    frames += 1;
                }
            }
            enter_choice(&mut rt, load)?;
            ensure!(
                wait_for_voice(&mut rt, false)?.0 == if load { 9600 } else { 0 },
                "op {op} did not evaluate the new result"
            );
            drop(rt);
            ensure!(
                slot.exists() == automatic,
                "unexpected automatic checkpoint"
            );
            if !automatic {
                break;
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn script_capture_is_scoped_and_rejects_invalid_paths() -> Result<()> {
    let root = voice_one_fixture()?;
    let mut code = Vec::new();
    command(&mut code, &[63, 286], &[32, 18]); // CREATE_CAPTURE_BUFFER
    code.extend([8, 2]);
    words(&mut code, &[10, 63]);
    code.push(2);
    words(&mut code, &[10, 314]); // SAVE_CAPTURE_BUFFER_TO_FILE
    code.push(2);
    words(&mut code, &[20, 0]);
    code.push(0x30);
    words(&mut code, &[0, 1, 20, 0, 10]);
    code.push(3);
    words(&mut code, &[10]);
    let game = root.path().join("game");
    fs::create_dir(game.join("album"))?;
    let source = game.join("album/shot.png");
    fs::write(&source, b"installation image")?;
    let mut rt = localized_session(root.path(), code.clone(), "album\\shot.png", None)?;
    wait_for_voice(&mut rt, false)?;
    drop(rt);
    let path = root
        .path()
        .join("state/siglus/fixture/save/captures/album/shot.png");
    ensure!(
        image::image_dimensions(&path)? == (32, 18),
        "wrong capture size"
    );
    ensure!(
        fs::read(source)? == b"installation image",
        "installation image changed"
    );
    let mut rt = localized_session(root.path(), code, "../outside.png", None)?;
    let err = wait_for_voice(&mut rt, false).unwrap_err();
    ensure!(format!("{err:#}").contains("parent traversal"), "{err:#}");
    ensure!(!root.path().join("outside.png").exists(), "capture escaped");
    Ok(())
}

#[test]
#[ignore = "isolated Summer Pockets Steam button images, local Chinese font and offscreen GPU"]
fn steam_button_selection_preserves_text_and_input_after_restart() -> Result<()> {
    for (button, width, cancel) in [(1, 940, false), (2, 1120, false), (3, 1280, true)] {
        steam_button_pair(button, width, cancel)?;
    }
    Ok(())
}

fn steam_button_pair(button: usize, width: usize, cancel: bool) -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let source = std::env::var_os("CRYSIRROR_TEST_SIGLUS_SAVES").context("button fixture")?;
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = voice_one_fixture()?;
    let dir = root.path().join("game/g00");
    fs::create_dir_all(&dir)?;
    let name = format!("__sys_sel_btn0{button}.g00");
    fs::copy(Path::new(&source).join("g00").join(&name), dir.join(&name))?;
    // Use a diagnostic template with the original four-cut button artwork.
    // The script prepares a selection, then automatically saves at START.
    let mut code = vec![1];
    words(&mut code, &[51]);
    code.extend([8, 2]);
    words(&mut code, &[10, 128]); // SELBTN_CANCEL_READY
    let mut args = vec![];
    for state in [0, 1, 2, 3, 1] {
        for (form, value) in [(20, 0), (10, state)] {
            code.push(2);
            words(&mut code, &[form, value]);
            args.push(form);
        }
    }
    code.push(0x30);
    words(&mut code, &[0, args.len() as u32]);
    args.reverse();
    words(&mut code, &args);
    words(&mut code, &[0, 0]);
    code.extend([8, 2]);
    words(&mut code, &[10, 88]); // EXKOE_PLAY_WAIT(SELBTN_START() == expected)
    code.extend([8, 2]);
    words(&mut code, &[10, 127]);
    code.push(0x30);
    words(&mut code, &[0, 0, 0, 10, 0]);
    code.push(2);
    words(&mut code, &[10, if cancel { u32::MAX } else { 4 }]);
    code.push(0x22);
    words(&mut code, &[10, 10]);
    code.extend([0x10, 0x30]);
    words(&mut code, &[0, 1, 10, 0, 0]);
    let scenes = [("entry", scene_chunk(code, "选择项目测试文本", &[]))];
    let config = format!(
        concat!(
            "#SELBTN.CNT=1\n#SELBTN.000.BASE_FILE=\"__sys_sel_btn0{}\"\n",
            "#SELBTN.000.BASE_POS=100,70\n#SELBTN.000.REP_POS=0,165\n#SELBTN.000.ALIGN=0,0\n",
            "#SELBTN.000.MOJI_SIZE=36,0,12,4\n#SELBTN.000.MOJI_POS={},75\n#SELBTN.000.MOJI_ALIGN=1,1\n",
            "#SELBTN.000.MOJI_COLOR=8\n#SELBTN.000.MOJI_HIT_COLOR=9\n",
            "#COLOR_TABLE.008=255,0,0\n#COLOR_TABLE.009=0,255,0\n",
            "#SELBTN.000.OPEN_ANIME=0,0\n#SELBTN.000.DECIDE_ANIME=0,0\n#SELBTN.000.CLOSE_ANIME=0,0\n",
            "#SELBTN.000.BTN_ACTION=0\n#BUTTON.ACTION.000.NORMAL=0,0,0,255,0,0\n",
            "#BUTTON.ACTION.000.HIT=1,0,0,255,0,0\n#BUTTON.ACTION.000.PUSH=2,0,0,255,0,0\n",
            "#BUTTON.ACTION.000.DISABLE=3,0,0,255,0,0\n",
        ),
        button,
        width / 2
    );
    let center = 100 + width / 2;
    let mut first = None;
    // Change the current Gameexe between processes. A saved READY owns
    // its original action, material, hit color and transition timings.
    let changed = config
        .replace("ANIME=0,0", "ANIME=1,8000")
        .replace("MOJI_HIT_COLOR=9", "MOJI_HIT_COLOR=8")
        .replace("BTN_ACTION=0", "BTN_ACTION=7")
        .replace(&format!("__sys_sel_btn0{button}"), "missing");
    for load in [false, true] {
        let mut rt = start_fixture(
            root.path(),
            &scenes,
            Some(Path::new(&font)),
            load,
            if load { &changed } else { &config },
            [1920, 1080],
        )?;
        let update = |rt: &mut Runtime, n, x, y, down| -> Result<()> {
            for _ in 0..n {
                ensure!(!rt.vm_sessions_halted(), "unexpected decision");
                rt.tick_control(
                    8,
                    InputFrame {
                        pointer_x: x,
                        pointer_y: y,
                        buttons_down: down,
                        ..Default::default()
                    },
                )?;
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        };
        update(&mut rt, 36, 0, 0, 0)?;
        let sample = |rt: &Runtime| -> Result<_> {
            let id = rt
                .host
                .scene
                .visuals()
                .keys()
                .next()
                .context("missing button frame")?;
            let im = rt
                .assets
                .surface(id.client, &format!("__surface/{}", id.local))
                .context("button image")?;
            ensure!((im.width, im.height) == (1920, 1080));
            let mut rows = [[0usize; 6]; 4];
            for (i, p) in im.rgba.chunks_exact(4).enumerate() {
                let (x, y) = (i % 1920, i / 1920);
                if !(100..100 + width).contains(&x) || !(70..715).contains(&y) {
                    continue;
                }
                let row = (y - 70) / 165;
                let dy = (y - 70) % 165;
                if dy >= 150 {
                    continue;
                }
                if p[0].max(p[1]).max(p[2]) > 80 {
                    rows[row][4] += 1;
                }
                if !(center - 80..center + 80).contains(&x) {
                    continue;
                }
                for c in 0..=1 {
                    if p[c] > 180 && p[1 - c] < 50 && p[2] < 50 {
                        rows[row][c * 2 + usize::from(dy >= 75)] += 1;
                        if (70..80).contains(&dy) {
                            rows[row][5] += 1;
                        }
                    }
                }
            }
            Ok((rows, blake3::hash(&im.rgba)))
        };
        let (rows, hash) = sample(&rt)?;
        eprintln!("loaded={load} button coverage {rows:?}");
        ensure!(
            rows[0][4] > 10000 && rows[1][4] > 1000 && rows[2][4] == 0 && rows[3][4] > 10000,
            "button layout {rows:?}"
        );
        ensure!(
            *first.get_or_insert(hash) == hash,
            "selection changed on load"
        );
        ensure!(
            rows[0][2] > 250
                && rows[0][3] > 250
                && rows[0][5] < 30
                && rows[1][0] > 250
                && rows[3][1] > 250,
            "wrong label colours or wrapping {rows:?}"
        );
        let x = center as i32;
        // Losing focus while pressed cancels capture. A zeroed host
        // sample at the same coordinates must not select the first row.
        update(&mut rt, 5, x, 145, buttons::MOUSE_LEFT)?;
        rt.host.window_focused = Some(false);
        update(&mut rt, 4, x, 145, 0)?;
        rt.host.window_focused = Some(true);
        update(&mut rt, 8, x, 145, 0)?;
        ensure!(
            sample(&rt)?.1 == hash,
            "focus loss changed the pending selection"
        );
        for (n, x, y, down) in [
            (4, x, 310, buttons::MOUSE_LEFT),
            (4, x, 310, 0),
            (4, x, 145, buttons::MOUSE_LEFT),
            (4, x, 475, buttons::MOUSE_LEFT),
            (4, x, 475, 0),
            (5, 0, 0, buttons::DOWN),
            (9, 0, 0, 0),
        ] {
            update(&mut rt, n, x, y, down)?;
        }
        let (after, _) = sample(&rt)?;
        ensure!(
            after[0][0] > 250 && after[3][2] > 250 && after[3][3] > 250 && after[1] == rows[1],
            "focus did not skip the disabled and reserved buttons {after:?}"
        );
        let down = match (load, cancel) {
            (true, true) => buttons::ESCAPE,
            (false, true) => buttons::MOUSE_RIGHT,
            (true, false) => buttons::ENTER,
            (false, false) => buttons::MOUSE_LEFT,
        };
        // ENTER can resume the script on key down. Mouse decisions need the
        // matching release, so count PCM on both sides of the release.
        let mut active = 0;
        for i in 0..6 {
            rt.tick_control(
                8,
                InputFrame {
                    pointer_x: if load { 0 } else { x },
                    pointer_y: if load { 0 } else { 640 },
                    buttons_down: if i < 4 { down } else { 0 },
                    ..Default::default()
                },
            )?;
            active += rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|frame| frame[0] != 0.)
                .count();
            std::thread::sleep(Duration::from_millis(5));
        }
        active += wait_for_voice(&mut rt, false)?.0;
        ensure!(
            active == 9600,
            "wrong selection result for button {button}, load={load}: {active}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn vertical_mwnd_choices_accept_clicks_in_wrapped_columns_after_restart() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = voice_one_fixture()?;
    let mut code = vec![1];
    words(&mut code, &[51]);
    code.extend([8, 2]);
    words(&mut code, &[10, 88]); // EXKOE_PLAY_WAIT(SEL(...) == 1)
    message_choice(&mut code, 19);
    code.push(2);
    words(&mut code, &[10, 1]);
    code.push(0x22);
    words(&mut code, &[10, 10]);
    code.extend([0x10, 0x30]);
    words(&mut code, &[0, 1, 10, 0, 0]);
    let scenes = [("entry", scene_chunk(code, "选择项目", &[]))];
    for load in [false, true] {
        let mut rt = start_fixture(
            root.path(),
            &scenes,
            Some(Path::new(&font)),
            load,
            "#TATEYOKO_MODE=1\n#MWND.CNT=3\n#MWND.DEFAULT_SEL_MWND_NO=2\n#MWND.002.WINDOW_POS=0,70\n#MWND.002.MESSAGE_POS=600,40\n#MWND.002.MOJI_CNT=2,1\n#MWND.002.MOJI_SIZE=30\n#MWND.002.MOJI_SPACE=0,20\n",
            [800, 600],
        )?;
        for _ in 0..36 {
            rt.tick_control(8, Default::default())?;
            rt.host.take_pcm_output();
            std::thread::sleep(Duration::from_millis(4));
        }
        let id = rt
            .host
            .scene
            .visuals()
            .keys()
            .next()
            .context("choice layer")?;
        let image = rt
            .assets
            .surface(id.client, &format!("__surface/{}", id.local))
            .context("choice image")?;
        let mut columns: Vec<(i32, i32)> = vec![];
        let mut prev_x = -100;
        for x in 0..image.width as i32 {
            let Some(y) = image
                .rgba
                .chunks_exact(4 * image.width as usize)
                .position(|line| line[4 * x as usize] > 150)
            else {
                continue;
            };
            if x - prev_x > 12 {
                columns.push((x, y as i32));
            }
            prev_x = x;
        }
        ensure!(
            columns.len() == 4,
            "expected two columns per choice, load={load}: {columns:?}"
        );
        let (x, y) = columns[0];
        for down in [0, buttons::MOUSE_LEFT, 0] {
            rt.tick_control(
                8,
                InputFrame {
                    pointer_x: x + 2,
                    pointer_y: y + 2,
                    buttons_down: down,
                    ..Default::default()
                },
            )?;
        }
        ensure!(
            wait_for_voice(&mut rt, false)?.0 > 0,
            "wrong choice, load={load}"
        );
    }
    Ok(())
}

fn confirmation_input(tick: usize, accept: bool) -> crysirror_core::service::InputFrame {
    use crysirror_core::service::{InputFrame, buttons};
    InputFrame {
        pointer_x: if accept { 96 } else { 216 },
        pointer_y: 310,
        buttons_pressed: if tick == 6 { buttons::MOUSE_LEFT } else { 0 },
        buttons_down: if (6..10).contains(&tick) {
            buttons::MOUSE_LEFT
        } else {
            0
        },
    }
}

fn confirmation_visible(rt: &Runtime) -> bool {
    let ui = &rt.host.engine.ui;
    ui.client_ids().any(|id| ui.get(id, 0x5100_0001).is_some())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn three_way_dialog_keeps_cancel_on_canvas_and_returns_the_native_value() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let root = voice_one_fixture()?;
    // EXKOE_PLAY_WAIT(SYSTEM.MESSAGEBOX_YESNOCANCEL(7) == 2)
    let mut code = vec![8, 2];
    words(&mut code, &[10, 88]);
    command(&mut code, &[92, 20], &[7]);
    let ret = code.len() - 4;
    code[ret..].copy_from_slice(&10u32.to_le_bytes());
    code.push(2);
    words(&mut code, &[10, 2]);
    code.push(0x22);
    words(&mut code, &[10, 10]);
    code.extend([0x10, 0x30]);
    words(&mut code, &[0, 1, 10, 0, 0]);
    let scenes = [("entry", scene_chunk(code, "", &[]))];
    let mut rt = start_fixture(root.path(), &scenes, None, false, "", [320, 240])?;
    let mut ticks = 0;
    let mut active = 0;
    let start = Instant::now();
    while !rt.vm_sessions_halted() {
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "dialog stalled after {ticks} ticks"
        );
        let ui = &rt.host.engine.ui;
        let mut input = InputFrame::default();
        if let Some(owner) = ui
            .client_ids()
            .find(|id| ui.get(*id, 0x5100_0001).is_some())
        {
            ticks += 1;
            let panel = ui.get(owner, 0x5100_0002).context("panel")?.rect;
            let mut previous_end = 0.;
            for i in 0..3 {
                let button = ui.get(owner, 0x5100_000b + i).context("button")?;
                let [x, y, w, h] = button.rect;
                ensure!(
                    w > 0.
                        && h > 0.
                        && x >= previous_end
                        && y >= 0.
                        && x + w <= panel[2]
                        && y + h <= panel[3]
                        && panel[0] + x + w <= 320.
                        && panel[1] + y + h <= 240.,
                    "clipped or overlapping button {i}: {:?} on {panel:?}",
                    button.rect
                );
                previous_end = x + w;
                if i == 2 {
                    ensure!(button.text == "CANCEL");
                    input.pointer_x = (panel[0] + x + w / 2.) as i32;
                    input.pointer_y = (panel[1] + y + h / 2.) as i32;
                }
            }
            // First press is interrupted by window deactivation. Even
            // though the pointer stayed over CANCEL, wait for a fresh click.
            rt.host.window_focused = Some(!(8..11).contains(&ticks));
            if (4..8).contains(&ticks) || (14..18).contains(&ticks) {
                input.buttons_down = buttons::MOUSE_LEFT;
            }
            if ticks == 4 || ticks == 14 {
                input.buttons_pressed = buttons::MOUSE_LEFT;
            }
        }
        rt.tick_control(8, input)?;
        active += rt
            .host
            .take_pcm_output()
            .iter()
            .filter(|p| p[0] != 0.)
            .count();
        std::thread::sleep(Duration::from_millis(2));
    }
    ensure!(
        ticks >= 18 && active == 9600,
        "dialog ticks={ticks}, audio={active}"
    );
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn load_after_call_waits_then_resumes_the_saved_expression_once() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};

    // SAVEPOINT's return (zero live, one on load) must survive the EXCALL.
    // The old continuation must not run until the callback's own wait ends.
    for (save, load, confirm) in [
        (249, 256, false),
        (18, 20, false),
        (271, 269, false),
        (249, 256, true),
        (18, 20, true),
        (271, 269, true),
    ] {
        let root = voice_one_fixture()?;
        let mut entry = Vec::new();
        int_command(&mut entry, 36);
        entry.push(0x11);
        words(&mut entry, &[0]);
        let args: &[u32] = if save == 271 { &[] } else { &[0] };
        command(&mut entry, &[63, save], args);
        command(
            &mut entry,
            &[63, load],
            if !confirm {
                args
            } else if load == 269 {
                &[1, 0, 0]
            } else {
                &[0, 1, 0, 0]
            },
        );
        // Nothing after LOAD can flush a deferred request for us.
        entry.push(0x16);
        let restored = entry.len() as u32;
        command(&mut entry, &[88], &[1]);
        let mut callback = vec![1];
        words(&mut callback, &[721]);
        command(&mut callback, &[55], &[60_000]); // TIMEWAIT_KEY
        let ret = callback.len() - 4;
        callback[ret..].copy_from_slice(&10u32.to_le_bytes());
        callback.push(3);
        words(&mut callback, &[10]);
        callback.push(0x15);
        words(&mut callback, &[0]);
        let scenes = [
            ("entry", scene_chunk(entry, "", &[restored])),
            ("after", scene_chunk(callback, "", &[])),
        ];
        let mut rt = start_fixture(
            root.path(),
            &scenes,
            None,
            false,
            "#LOAD_AFTER_CALL=\"after\"\n",
            [800, 600],
        )?;
        let mut waiting = 0;
        let mut visible_ticks = 0;
        let start = Instant::now();
        while waiting < 20 {
            ensure!(
                !rt.vm_sessions_halted() && start.elapsed() < Duration::from_secs(6),
                "load {load} missed callback"
            );
            let tick = if confirmation_visible(&rt) {
                visible_ticks += 1;
                visible_ticks
            } else {
                0
            };
            rt.tick_control(8, confirmation_input(tick, true))?;
            let status = rt.inspect();
            if status["sessions"][0]["native"]["native"]
                .as_str()
                .unwrap_or_default()
                .contains("line=721 ")
            {
                waiting += 1;
            }
            ensure!(
                rt.host.take_pcm_output().iter().all(|p| p[0] == 0.),
                "load {load} resumed before callback returned"
            );
            std::thread::sleep(Duration::from_millis(3));
        }
        ensure!(
            confirm == (visible_ticks > 0),
            "unexpected confirmation for {load}"
        );
        let mut active = 0;
        for down in [buttons::ENTER, buttons::ENTER, 0, 0] {
            rt.tick_control(
                8,
                InputFrame {
                    buttons_down: down,
                    ..Default::default()
                },
            )?;
            active += rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|p| p[0] != 0.)
                .count();
            std::thread::sleep(Duration::from_millis(3));
        }
        active += wait_for_voice(&mut rt, false)?.0;
        ensure!(
            active == 9600,
            "load {load} lost saved result: {active} frames"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn overwriting_a_slot_reports_the_decision_and_preserves_declined_bytes() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    for (op, number) in [(249, 0), (18, 10), (271, 13)] {
        for (accept, key) in [
            (false, 0),
            (true, 0),
            (false, buttons::SPACE),
            (true, buttons::ENTER),
        ] {
            let root = voice_one_fixture()?;
            let slot = root
                .path()
                .join(format!("state/siglus/fixture/save/{number:04}.sav"));
            let mut code = Vec::new();
            let args = |prompt| {
                if op == 271 {
                    vec![prompt, 0]
                } else {
                    vec![0, prompt, 0]
                }
            };
            int_command(&mut code, 36);
            code.push(3);
            words(&mut code, &[10]);
            command(&mut code, &[63, op], &args(0));
            int_command(&mut code, 36);
            code.push(3);
            words(&mut code, &[10]);
            // The result stays on the stack through a separate key wait.
            // Only a new press may advance this wait after confirmation.
            code.extend([8, 2]);
            words(&mut code, &[10, 88]);
            command(&mut code, &[63, op], &args(1));
            let ret = code.len() - 4;
            code[ret..].copy_from_slice(&10u32.to_le_bytes());
            if key != 0 {
                command(&mut code, &[55], &[60_000]); // TIMEWAIT_KEY
            }
            code.push(2);
            words(&mut code, &[10, u32::from(accept)]);
            code.push(0x22);
            words(&mut code, &[10, 10]);
            code.extend([0x10, 0x30]);
            words(&mut code, &[0, 1, 10, 0, 0]);
            // Avoid a subsequent automatic END_SAVE changing the observed slot.
            command(&mut code, &[55], &[60000]);
            let mut rt = session(root.path(), code)?;
            let mut before = None;
            let mut visible_ticks = 0;
            let mut active = 0;
            let mut resumed = 0;
            let start = Instant::now();
            while active < 9600 {
                ensure!(
                    !rt.vm_sessions_halted() && start.elapsed() < Duration::from_secs(4),
                    "op {op} accept {accept}, visible {visible_ticks}, frames {active}"
                );
                let tick = if confirmation_visible(&rt) {
                    visible_ticks += 1;
                    if before.is_none() {
                        before = Some(fs::read(&slot)?);
                    }
                    visible_ticks
                } else {
                    0
                };
                let input = if key == 0 {
                    confirmation_input(tick, accept)
                } else {
                    if tick == 0 && visible_ticks > 0 {
                        resumed += 1;
                    }
                    let down = if tick == 3 && !accept {
                        buttons::RIGHT
                    } else if tick == 6 || (1..=28).contains(&resumed) {
                        key
                    } else if resumed == 40 {
                        buttons::ENTER
                    } else {
                        0
                    };
                    InputFrame {
                        buttons_down: down,
                        buttons_pressed: if resumed == 0 || resumed == 40 {
                            down
                        } else {
                            0
                        },
                        ..Default::default()
                    }
                };
                rt.tick_control(8, input)?;
                active += rt
                    .host
                    .take_pcm_output()
                    .iter()
                    .filter(|p| p[0] != 0.)
                    .count();
                ensure!(
                    key == 0 || resumed >= 40 || active == 0,
                    "held confirmation key advanced the next wait: op {op} key {key} at {resumed}"
                );
                std::thread::sleep(Duration::from_millis(3));
            }
            ensure!(
                active == 9600 && visible_ticks >= 6,
                "missing confirmation or wrong return for {op}"
            );
            let bytes = fs::read(&slot)?;
            ensure!(
                (bytes != before.unwrap()) == accept,
                "wrong write for {op} {accept}"
            );
            crysirror_siglus_integrated::validate_native_save(&format!("{number:04}.sav"), &bytes)?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn declined_load_continues_without_invoking_the_post_load_scene() -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    for (save, load, cancel) in [
        (249, 256, 0),
        (18, 20, 0),
        (271, 269, 0),
        (249, 256, buttons::ESCAPE),
        (18, 20, buttons::MOUSE_RIGHT),
    ] {
        let root = voice_one_fixture()?;
        let mut entry = Vec::new();
        int_command(&mut entry, 36);
        entry.push(3);
        words(&mut entry, &[10]);
        let end = load == 269;
        command(
            &mut entry,
            &[63, save],
            if end { &[0, 0] } else { &[0, 0, 0] },
        );
        command(
            &mut entry,
            &[63, load],
            if end { &[1, 1, 1] } else { &[0, 1, 1, 1] },
        );
        command(&mut entry, &[88], &[1]);
        let mut rt = start_fixture(
            root.path(),
            &[("entry", scene_chunk(entry, "", &[]))],
            None,
            false,
            &format!(
                "{}#LOAD_AFTER_CALL=\"missing\"\n#LOAD.WIPE=0,60000\n",
                install_syscom_sounds(root.path())?
            ),
            [800, 600],
        )?;
        let mut ticks = 0;
        let mut active = 0;
        let start = Instant::now();
        while !rt.vm_sessions_halted() {
            ensure!(
                start.elapsed() < Duration::from_secs(6),
                "load {load} did not resume"
            );
            let tick = if confirmation_visible(&rt) {
                ticks += 1;
                ticks
            } else {
                0
            };
            let input = if cancel == 0 {
                confirmation_input(tick, false)
            } else {
                ensure!(ticks < 40, "load {load}: cancel {cancel} left dialog open");
                InputFrame {
                    buttons_pressed: if tick == 6 { cancel } else { 0 },
                    buttons_down: if tick == 6 { cancel } else { 0 },
                    ..Default::default()
                }
            };
            rt.tick_control(8, input)?;
            active += rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|p| p[0] != 0.)
                .count();
            std::thread::sleep(Duration::from_millis(3));
        }
        ensure!(
            active == 9600 && ticks >= 6,
            "load {load} skipped the NO branch"
        );
    }
    Ok(())
}

fn install_syscom_sounds(root: &Path) -> Result<&'static str> {
    let dir = root.join("game/wav");
    fs::create_dir_all(&dir)?;
    for (name, frames) in [("save", 960), ("load", 1920), ("selection", 2880)] {
        fs::write(dir.join(format!("{name}.wav")), fixture_wav(frames))?;
    }
    Ok("#SE.CNT=8\n#SE.004=\"save\"\n#SE.005=\"load\"\n#SE.007=\"selection\"\n")
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn slot_and_selection_sounds_follow_success_and_wipe_timing() -> Result<()> {
    for (save, load, prompt, fade) in [
        (249, 256, false, false),
        (249, 256, true, true),
        (18, 20, false, true),
        (271, 269, true, true),
        (0, 228, false, true),
    ] {
        let root = voice_one_fixture()?;
        let sounds = install_syscom_sounds(root.path())?;
        let mut code = Vec::new();
        int_command(&mut code, 36);
        code.push(0x11);
        words(&mut code, &[0]);
        if save == 0 {
            command(&mut code, &[1], &[]); // SELPOINT
        } else {
            command(
                &mut code,
                &[63, save],
                if save == 271 { &[0, 1] } else { &[0, 0, 1] },
            );
            for _ in 0..12 {
                command(&mut code, &[6], &[]);
            }
        }
        let args = [0, u32::from(prompt), 1, u32::from(fade)];
        command(
            &mut code,
            &[63, load],
            &args[usize::from(save == 271 || save == 0)..],
        );
        code.push(0x16);
        let restored = code.len() as u32;
        for _ in 0..12 {
            command(&mut code, &[6], &[]);
        }
        command(&mut code, &[88], &[1]);
        let mut rt = start_fixture(
            root.path(),
            &[("entry", scene_chunk(code, "", &[restored]))],
            None,
            false,
            &format!("{sounds}#LOAD.WIPE=0,160\n"),
            [800, 600],
        )?;
        let mut visible = 0;
        let mut active = 0;
        let mut elapsed = 0;
        let mut first_load = None;
        let start = Instant::now();
        let save_frames = if save == 0 { 0 } else { 960 };
        let expected = if save == 0 { 2880 } else { 1920 };
        while !rt.vm_sessions_halted() {
            ensure!(
                start.elapsed() < Duration::from_secs(6),
                "load {load} stalled after {active} frames"
            );
            let tick = if confirmation_visible(&rt) {
                visible += 1;
                ensure!(active == save_frames, "sound before confirmation: {active}");
                visible
            } else {
                0
            };
            rt.tick_control(8, confirmation_input(tick, true))?;
            let pcm = rt.host.take_pcm_output();
            elapsed += pcm.len();
            active += pcm.iter().filter(|p| p[0] != 0.).count();
            if active > save_frames {
                first_load.get_or_insert(elapsed);
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        ensure!(prompt == (visible > 0), "wrong prompt for {load}");
        ensure!(
            active == save_frames + expected + 9600,
            "load {load}, {active} nonzero frames"
        );
        if fade {
            ensure!(
                first_load.unwrap() >= 160 * 48 && elapsed >= (320 + 200) * 48,
                "load {load} skipped transition: {first_load:?}, {elapsed}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn return_to_title_and_exit_complete_their_wipes_without_input() -> Result<()> {
    for disabled in [false, true] {
        let root = voice_one_fixture()?;
        let dir = root.path().join("game/wav");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("title.wav"), fixture_wav(1440))?;
        let mut entry = Vec::new();
        let mut menu = Vec::new();
        for scene in [&mut entry, &mut menu] {
            command(scene, &[63, 113], &[u32::from(disabled)]); // SET_NO_WIPE_ANIME_ONOFF
        }
        command(&mut entry, &[63, 235], &[0, 1, 1]); // RETURN_TO_MENU
        entry.push(0x16);
        command(&mut menu, &[88], &[1]);
        command(&mut menu, &[63, 242], &[0, 0, 1]);
        menu.push(0x16);
        let mut rt = start_fixture(
            root.path(),
            &[
                ("entry", scene_chunk(entry, "", &[])),
                ("_menu", scene_chunk(menu, "", &[])),
            ],
            None,
            false,
            &format!(
                "#SE.CNT=8\n#SE.006=\"title\"\n#LOAD.WIPE=0,{}\n",
                if disabled { 60000 } else { 160 }
            ),
            [800, 600],
        )?;
        let mut active = 0;
        let mut elapsed = 0;
        let start = Instant::now();
        while !rt.vm_sessions_halted() {
            ensure!(
                start.elapsed() < Duration::from_secs(4),
                "title/exit stalled: {:?}",
                rt.inspect()["sessions"][0]["native"]
            );
            rt.tick_control(8, Default::default())?;
            let pcm = rt.host.take_pcm_output();
            elapsed += pcm.len();
            active += pcm.iter().filter(|p| p[0] != 0.).count();
            std::thread::sleep(Duration::from_millis(3));
        }
        if disabled {
            ensure!(active >= 9600, "title skipped: {active}");
        } else {
            ensure!(
                elapsed >= 520 * 48 && active == 9600 + 1440,
                "title/exit frames {elapsed}, active {active}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn rejected_confirmed_load_reports_failure_and_resumes_the_previous_script() -> Result<()> {
    for (damage, fade) in [(true, false), (true, true), (false, true)] {
        let root = voice_one_fixture()?;
        let sounds = install_syscom_sounds(root.path())?;
        let mut code = Vec::new();
        int_command(&mut code, 36); // SAVEPOINT
        code.push(3);
        words(&mut code, &[10]);
        command(&mut code, &[63, 249], &[0]);
        command(&mut code, &[63, 256], &[0, 1, 1, u32::from(fade)]);
        // The next save must still use the checkpoint from before the dialog.
        command(&mut code, &[63, 249], &[1]);
        command(&mut code, &[88], &[1]);
        let callback = if damage { "" } else { "missing" };
        let mut rt = start_fixture(
            root.path(),
            &[("entry", scene_chunk(code, "", &[]))],
            None,
            false,
            &format!("{sounds}#LOAD.WIPE=0,100\n#LOAD_AFTER_CALL=\"{callback}\"\n"),
            [800, 600],
        )?;
        let saves = root.path().join("state/siglus/fixture/save");
        let slot = saves.join("0000.sav");
        let mut prior = Vec::new();
        let mut question = 0;
        let mut notice = 0;
        let mut active = 0;
        let start = Instant::now();
        while !rt.vm_sessions_halted() {
            ensure!(
                start.elapsed() < Duration::from_secs(6),
                "dialog stalled: damage {damage} fade {fade}, question {question} notice {notice} audio {active}"
            );
            let ui = &rt.host.engine.ui;
            let tick = if let Some(body) = ui.client_ids().find_map(|id| ui.get(id, 0x5100_0004)) {
                ensure!(
                    active == 0 && !saves.join("0001.sav").exists(),
                    "resumed before acknowledging error"
                );
                if body.text.contains("Siglus save could not be loaded") {
                    ensure!(
                        body.text.contains(if damage {
                            "too short"
                        } else {
                            "LOAD_AFTER_CALL missing"
                        }),
                        "{}",
                        body.text
                    );
                    notice += 1;
                    notice
                } else {
                    question += 1;
                    if question == 1 {
                        // Simulate a file disappearing mid-dialog on removable media.
                        prior = fs::read(&slot)?;
                        if damage {
                            fs::write(&slot, b"short")?;
                        }
                    }
                    question
                }
            } else {
                0
            };
            rt.tick_control(8, confirmation_input(tick, true))?;
            active += rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|p| p[0] != 0.)
                .count();
            std::thread::sleep(Duration::from_millis(3));
        }
        ensure!(
            question >= 6 && notice >= 6 && active == 9600,
            "question {question} notice {notice} audio {active}"
        );
        ensure!(
            fs::read(&slot)? == if damage { b"short".as_slice() } else { &prior },
            "rejected slot overwritten"
        );
        let copy = fs::read(saves.join("0001.sav"))?;
        crysirror_siglus_integrated::validate_native_save("0001.sav", &copy)?;
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn copied_inner_slot_reopens_only_its_saved_choice_live_and_after_restart() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    for restart in [false, true] {
        let root = voice_one_fixture()?;
        let mut code = vec![1];
        words(&mut code, &[51]);
        message_choice(&mut code, 100);
        code.push(0x11);
        words(&mut code, &[0]); // second answer plays voice 1
        code.push(1);
        words(&mut code, &[52]);
        int_command(&mut code, 36); // save after making the first decision
        code.push(0x11);
        words(&mut code, &[1]);
        command(&mut code, &[63, 272], &[0]);
        command(&mut code, &[63, 274], &[0, 3]);
        command(&mut code, &[63, 276], &[0]);
        command(&mut code, &[111], &[]); // CLEAR_SELPOINT on the outer branch
        int_command(&mut code, 36);
        code.push(0x11);
        words(&mut code, &[2]);
        if restart {
            command(&mut code, &[63, 242], &[]); // persist the outer savepoint
            code.push(0x16);
        }
        let outer = code.len() as u32;
        let check = |code: &mut Vec<u8>, target| {
            command(code, &[63, 234], &[]); // CHECK_RETURN_TO_SEL_ENABLE
            let ret = code.len() - 4;
            code[ret..].copy_from_slice(&10u32.to_le_bytes());
            code.push(0x11);
            words(code, &[target]);
        };
        check(&mut code, 3); // retaining child data must not activate it here
        command(&mut code, &[63, 273], &[3]); // INNER_LOAD
        code.push(0x16);
        let inner = code.len() as u32;
        check(&mut code, 4);
        let failure = code.len() as u32;
        command(&mut code, &[63, 242], &[]);
        code.push(0x16);
        let reopen = code.len() as u32;
        command(&mut code, &[63, 228], &[]);
        code.push(0x16);
        let success = code.len() as u32;
        command(&mut code, &[88], &[1]);
        let open = |load| {
            fixture_session(
                root.path(),
                code.clone(),
                "选择项目",
                Some(Path::new(&font)),
                load,
                &[success, inner, outer, failure, reopen],
            )
        };
        let mut rt = open(false)?;
        enter_choice(&mut rt, false)?;
        if restart {
            ensure!(
                wait_for_voice(&mut rt, false)?.0 == 0,
                "wrong initial branch"
            );
            drop(rt);
            rt = open(true)?;
        }
        enter_choice(&mut rt, true)?;
        ensure!(
            wait_for_voice(&mut rt, false)?.0 == 9600,
            "could not change inner choice, restart={restart}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn cold_double_return_through_a_custom_choice_reopens_the_first_input() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = voice_one_fixture()?;
    let mut code = vec![1];
    words(&mut code, &[51]);
    message_choice(&mut code, 100);
    code.push(0x11);
    words(&mut code, &[0]); // only the other answer plays a voice
    code.push(1);
    words(&mut code, &[52]);
    int_command(&mut code, 36); // custom choice entry
    code.push(0x11);
    words(&mut code, &[1]); // restored here, request the preceding choice
    command(&mut code, &[149], &[]); // STACK_SELPOINT
    int_command(&mut code, 36); // intervening savepoint in a custom menu
    code.push(3);
    words(&mut code, &[10]);
    command(&mut code, &[150], &[]); // DROP_SELPOINT
    int_command(&mut code, 36);
    code.push(0x11);
    words(&mut code, &[1]); // after restart, request the custom choice
    command(&mut code, &[63, 242], &[]);
    code.push(0x16);
    let back = code.len() as u32;
    command(&mut code, &[63, 228], &[]);
    code.push(0x16);
    let success = code.len() as u32;
    command(&mut code, &[88], &[1]);
    for restart in [false, true] {
        let mut rt = fixture_session(
            root.path(),
            code.clone(),
            "选择项目",
            Some(Path::new(&font)),
            restart,
            &[success, back],
        )?;
        enter_choice(&mut rt, restart)?;
        let active = wait_for_voice(&mut rt, false)?.0;
        ensure!(
            active == if restart { 9600 } else { 0 },
            "unexpected branch after return, restart={restart}, frames={active}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and local Summer Pockets Steam ef_spark.omv and OP00.wmv"]
fn steam_movie_wait_returns_at_omv_eof_and_on_wmv_skip() -> Result<()> {
    steam_movie_wait("omv", "CRYSIRROR_TEST_SUMMER_SPARK", false)?;
    steam_movie_wait("wmv", "CRYSIRROR_TEST_SUMMER_OP", true)
}

#[test]
#[ignore = "offscreen GPU and full local Summer Pockets Steam OP00.wmv"]
fn steam_opening_movie_plays_until_natural_eof() -> Result<()> {
    steam_movie_wait("wmv", "CRYSIRROR_TEST_SUMMER_OP", false)
}

fn steam_movie_wait(ext: &str, source: &str, skip: bool) -> Result<()> {
    use crysirror_core::service::{InputFrame, buttons};
    let full = ext == "wmv" && !skip;
    let root = tempfile::tempdir()?;
    let movies = root.path().join("game/mov");
    fs::create_dir_all(&movies)?;
    let source = std::env::var_os(source).with_context(|| format!("missing fixture {source}"))?;
    fs::copy(source, movies.join(format!("clip.{ext}")))?;
    let mut code = vec![1];
    words(&mut code, &[61]);
    code.extend([8, 2]);
    words(&mut code, &[10, 20]); // MOV
    code.push(2);
    words(&mut code, &[10, 3]); // PLAY_WAIT_KEY
    code.push(2);
    words(&mut code, &[20, 0]);
    code.push(0x30);
    words(&mut code, &[0, 1, 20, 0, 10]);
    code.push(0x11);
    words(&mut code, &[0]); // nonzero result means skipped
    if skip {
        code.push(0x16);
    }
    let success = code.len() as u32;
    code.push(1);
    words(&mut code, &[62]);
    command(&mut code, &[54], &[300]); // silent continuation after the correct branch
    let end = code.len() as u32;
    let mut rt = fixture_session(
        root.path(),
        code,
        "clip",
        None,
        false,
        &[if skip { success } else { end }],
    )?;
    let start = Instant::now();
    let mut changes = 0;
    let mut last = 0;
    let mut audio = 0;
    let mut press = 0;
    let mut resumed = false;
    let mut tail_frames = 0;
    let mut movie_frames = 0;
    let mut last_progress = 0;
    while !rt.vm_sessions_halted() {
        let status = rt.inspect()["sessions"][0]["native"]["native"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        ensure!(
            start.elapsed() < Duration::from_secs(if full { 240 } else { 18 }),
            "{ext} stuck at {status}, frame changes={changes}, audible frames={audio}"
        );
        if status.contains("line=62 ") {
            resumed = true;
        }
        if status.contains("line=61 ") && !resumed {
            if let Some(id) = rt.host.scene.visuals().keys().next() {
                let image = rt
                    .assets
                    .surface(id.client, &format!("__surface/{}", id.local))
                    .context("movie surface missing")?;
                let level: u64 = image
                    .rgba
                    .chunks_exact(4)
                    .step_by(67)
                    .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
                    .sum();
                if level != last && level != 0 {
                    changes += 1;
                }
                last = level;
            }
            if skip && changes >= 3 && audio >= 2048 {
                press += 1;
            }
        }
        if skip {
            // Focus can disappear and return within one worker frame.
            // Dropping ENTER on that tick must not complete PLAY_WAIT_KEY.
            rt.host.window_focused = Some(press != 7);
        }
        rt.tick_control(
            if full { 24 } else { 8 },
            InputFrame {
                buttons_down: if (1..=6).contains(&press) || (30..=35).contains(&press) {
                    buttons::ENTER
                } else {
                    0
                },
                ..Default::default()
            },
        )?;
        let pcm = rt.host.take_pcm_output();
        if resumed {
            tail_frames += pcm.len();
            if tail_frames > 4800 {
                ensure!(
                    pcm.iter().flatten().all(|sample| sample.abs() < 1e-5),
                    "{ext} sound survived the end of the movie"
                );
            }
        }
        if !resumed && press == 0 {
            movie_frames += pcm.len();
            if full && movie_frames / 1_440_000 > last_progress {
                last_progress = movie_frames / 1_440_000;
                eprintln!(
                    "OP00: {} ms of host PCM, {changes} picture changes",
                    movie_frames / 48
                );
            }
            audio += pcm
                .iter()
                .filter(|p| p[0].abs() > 1e-5 || p[1].abs() > 1e-5)
                .count();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    eprintln!("{ext}: {changes} frame changes, {audio} audible frames before decision");
    ensure!(changes >= 3, "{ext} never showed moving pictures");
    ensure!(
        resumed && tail_frames > 4800,
        "unexpected {ext} return value"
    );
    if skip {
        ensure!(
            press > 35 && audio >= 2048,
            "WMV wait ended before the fresh key release, tick {press}"
        );
    } else if full {
        // Steam OP00 has a 138.8 second ASF timeline. Include decoder
        // startup and frame boundaries in the allowance, not early EOF.
        let ms = movie_frames / 48;
        eprintln!("OP00: {ms} ms of host PCM to script continuation");
        ensure!((137_000..=142_000).contains(&ms), "WMV ended at {ms} ms");
        ensure!(
            changes > 1000 && audio > 4_800_000,
            "missing WMV pictures or sound"
        );
    } else {
        ensure!(audio == 0, "video-only OMV produced unexpected sound");
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and local Summer Pockets Steam ef_spark.omv"]
fn steam_paused_movie_object_restores_then_seeks_and_waits_for_eof() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("game/mov");
    fs::create_dir_all(&dir)?;
    fs::copy(
        std::env::var_os("CRYSIRROR_TEST_SUMMER_SPARK").context("ef_spark.omv")?,
        dir.join("spark.omv"),
    )?;
    let mut code = vec![8];
    for op in [38, 2, u32::MAX, 1, 120] {
        code.push(2);
        words(&mut code, &[10, op]);
    }
    code.push(2);
    words(&mut code, &[20, 0]);
    code.push(2);
    words(&mut code, &[10, 1]);
    code.push(0x30);
    words(&mut code, &[1, 2, 10, 20, 0, 0]); // CREATE_MOVIE("spark", disp=1)
    let object = |code: &mut Vec<u8>, op, args: &[u32]| {
        command(code, &[38, 2, u32::MAX, 1, op], args);
    };
    object(&mut code, 125, &[]); // PAUSE_MOVIE
    int_command(&mut code, 36);
    code.push(0x11);
    words(&mut code, &[0]);
    command(&mut code, &[63, 242], &[]);
    code.push(0x16);
    let loaded = code.len() as u32;
    object(&mut code, 137, &[135]); // SEEK_MOVIE while paused
    code.push(1);
    words(&mut code, &[71]);
    command(&mut code, &[54], &[300]);
    code.push(1);
    words(&mut code, &[72]);
    object(&mut code, 126, &[]); // RESUME_MOVIE
    object(&mut code, 128, &[]); // WAIT_MOVIE
    code.push(1);
    words(&mut code, &[73]);
    command(&mut code, &[54], &[150]);
    let open = |load| fixture_session(root.path(), code.clone(), "spark", None, load, &[loaded]);
    let mut first = open(false)?;
    wait_for_voice(&mut first, false)?;
    drop(first);
    let mut rt = open(true)?;
    let start = Instant::now();
    let mut paused = Vec::new();
    let mut moving = std::collections::BTreeSet::new();
    let mut finished = Vec::new();
    while !rt.vm_sessions_halted() {
        let status = rt.inspect()["sessions"][0]["native"]["native"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        ensure!(
            start.elapsed() < Duration::from_secs(8),
            "movie wait at {status}"
        );
        if let Some(id) = rt.host.scene.visuals().keys().next() {
            let image = rt
                .assets
                .surface(id.client, &format!("__surface/{}", id.local))
                .context("missing movie stage")?;
            let rgb: u64 = image
                .rgba
                .chunks_exact(4)
                .step_by(31)
                .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
                .sum();
            if status.contains("line=71 ") {
                paused.push(rgb);
            } else if status.contains("line=72 ") {
                moving.insert(rgb);
            } else if status.contains("line=73 ") {
                finished.push(rgb);
            }
        }
        rt.tick_control(8, Default::default())?;
        rt.host.take_pcm_output();
        std::thread::sleep(Duration::from_millis(5));
    }
    let level = paused.last().copied().unwrap_or_default();
    ensure!(
        paused.len() >= 6 && level > 1000,
        "missing paused spark at 135 ms: {level}"
    );
    ensure!(
        paused.iter().rev().take(5).all(|&v| v == level),
        "paused movie advanced"
    );
    ensure!(moving.len() >= 3, "movie did not advance after load");
    ensure!(
        finished.last() == Some(&0),
        "movie sprite survived auto-free"
    );
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn native_editbox_tracks_preedit_commit_and_focus_loss() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = tempfile::tempdir()?;
    let mut code = Vec::new();
    command(&mut code, &[97, u32::MAX, 0, 0], &[120, 96, 320, 42, 24]); // EDITBOX[0].CREATE
    command(&mut code, &[54], &[2000]); // TIMEWAIT
    command(&mut code, &[97, u32::MAX, 0, 1], &[]); // DESTROY
    command(&mut code, &[54], &[80]);
    let mut rt = localized_session(root.path(), code, "", Some(Path::new(&font)))?;
    rt.host.text_input.set_presenter_available(true);
    rt.host.text_input.focus(true);
    rt.host.window_focused = Some(true);
    let start = Instant::now();
    let mut original = 0;
    let mut committed = 0;
    let mut phase = 0;
    let mut first_handle = None;
    while !rt.vm_sessions_halted() {
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "editbox stalled at phase {phase}"
        );
        rt.tick_control(16, Default::default())?;
        rt.host.take_pcm_output();
        std::thread::sleep(Duration::from_millis(3));
        let Some(info) = rt.host.text_input.presentation() else {
            if phase == 4 {
                rt.host.window_focused = Some(true);
                rt.host.text_input.focus(true);
                phase = 5;
            }
            continue;
        };
        let [x, y, w, h] = info.spec.cursor_area.context("missing caret")?;
        ensure!(info.spec.capture && info.spec.ime_allowed && w == 1 && h > 0 && y > 0);
        match phase {
            0 => {
                first_handle = Some(info.handle);
                original = x;
                rt.host.text_input.preedit("拼音", Some((6, 6)))?;
                phase = 1;
            }
            1 if x > original => {
                ensure!(rt.host.text_input.commit("名")?);
                committed = x;
                phase = 2;
            }
            2 if x > original && x < committed => {
                committed = x;
                rt.host.text_input.preedit("字", Some((3, 3)))?;
                phase = 3;
            }
            3 if x > committed => {
                rt.host.window_focused = Some(false);
                rt.host.text_input.focus(false);
                phase = 4;
            }
            5 => {
                ensure!(first_handle != Some(info.handle));
                ensure!(info.preedit.is_empty() && info.committed.is_empty());
                ensure!(
                    x == committed,
                    "lost committed text or retained composition"
                );
                phase = 6;
            }
            _ => {}
        }
    }
    ensure!(phase == 6, "editbox stopped at phase {phase}");
    ensure!(rt.host.text_input.presentation().is_none());
    ensure!(!rt.host.text_input.commit("字")?);
    Ok(())
}

/// Count the worker's admitted host time through its 48 kHz PCM output.
/// Rendering can span several host polls. Sleeping here never credits a timer.
fn clocked_session(mut rt: Runtime, min_ms: usize, max_ms: usize) -> Result<()> {
    let mut frames = 0;
    let start = Instant::now();
    while !rt.vm_sessions_halted() {
        rt.tick_control(16, Default::default())?;
        frames += rt.host.take_pcm_output().len();
        ensure!(
            start.elapsed() < Duration::from_secs(10) && frames <= max_ms * 48,
            "wait still active after {} host ms: {}",
            frames / 48,
            rt.inspect()["sessions"][0]["native"]["native"]
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    ensure!(
        frames >= min_ms * 48,
        "early resume at {} host ms",
        frames / 48
    );
    eprintln!("script completed after {} host ms", frames / 48);
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn host_time_advances_native_counter_wait() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut code = Vec::new();
    command(&mut code, &[40, u32::MAX, 0, 3], &[]); // COUNTER[0].START
    command(&mut code, &[40, u32::MAX, 0, 6], &[2400]); // WAIT
    clocked_session(session(root.path(), code)?, 2400, 3200)
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn host_time_advances_open_and_close_waits() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut code = Vec::new();
    command(&mut code, &[58], &[]); // OPEN_WAIT
    command(&mut code, &[56], &[]); // CLOSE_WAIT
    let rt = start_fixture(
        root.path(),
        &[("entry", scene_chunk(code, "", &[]))],
        None,
        false,
        "#MWND.CNT=1\n#MWND.000.OPEN_ANIME_TIME=1100\n#MWND.000.CLOSE_ANIME_TIME=1300\n",
        [640, 360],
    )?;
    clocked_session(rt, 2400, 3400)
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn host_time_advances_reveal_and_auto_page_waits() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    let root = tempfile::tempdir()?;
    let mut code = Vec::new();
    command(&mut code, &[64, 25], &[200]); // SET_MESSAGE_SPEED
    command(&mut code, &[64, 60], &[300]); // SET_AUTO_MODE_MOJI_WAIT
    command(&mut code, &[64, 61], &[100]); // SET_AUTO_MODE_MIN_WAIT
    command(&mut code, &[64, 0], &[]); // START_AUTO_MODE
    code.extend(text_page());
    let rt = localized_session(root.path(), code, "测试文字", Some(Path::new(&font)))?;
    clocked_session(rt, 2100, 3000)
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn host_time_counts_graphical_text_once_and_resets_after_r() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut code = Vec::new();
    command(&mut code, &[64, 0], &[]); // START_AUTO_MODE
    command(&mut code, &[64, 60], &[300]);
    command(&mut code, &[64, 61], &[700]);
    command(&mut code, &[64, 76], &[5]); // SET_AUTO_MODE_MOJI_CNT
    command(&mut code, &[14], &[]); // R waits 5 * 300 + 700 ms
    command(&mut code, &[14], &[]); // empty R waits only 700 ms
    clocked_session(session(root.path(), code)?, 2900, 3500)
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn instant_message_display_still_requires_a_page_decision() -> Result<()> {
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    for path in [[64, 28], [63, 49]] {
        // SCRIPT and SYSCOM instant display
        let root = tempfile::tempdir()?;
        let mut code = Vec::new();
        command(&mut code, &path, &[1]);
        code.extend(text_page());
        let mut rt = localized_session(root.path(), code, "点击继续", Some(Path::new(&font)))?;
        advance_text_page(&mut rt)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn history_recording_flag_survives_restart_and_only_masks_automatic_entries() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut code = Vec::new();
    backlog_row(&mut code);
    command(&mut code, &[64, 34], &[]); // SCRIPT.SET_MSG_BACK_OFF
    command(&mut code, &[36], &[]); // SAVEPOINT
    command(&mut code, &[64, 28], &[1]);
    let automatic = |code: &mut Vec<u8>| {
        code.push(2);
        words(code, &[20, 0]);
        code.push(0x31);
        words(code, &[0]); // CD_TEXT
        command(code, &[11], &[]); // CLEAR
    };
    automatic(&mut code);
    backlog_row(&mut code); // explicit MSGBK.INSERT_MSG while automatic recording is off
    command(&mut code, &[145, 4], &[6, 7]);
    command(&mut code, &[64, 35], &[]); // SCRIPT.SET_MSG_BACK_ON
    automatic(&mut code);
    command(&mut code, &[63, 310], &[]);
    let scenes = [("entry", scene_chunk(code, "row", &[]))];
    let export = root.path().join("state/siglus/fixture/save/msg_back.txt");
    for load in [false, true] {
        let mut rt = start_fixture(
            root.path(),
            &scenes,
            None,
            load,
            "#MSGBK.HISTORY_CNT=6\n",
            [800, 600],
        )?;
        wait_for_voice(&mut rt, false)?;
        drop(rt);
        let log = fs::read_to_string(&export)?;
        ensure!(
            log.matches("-- entry").count() == 3 && log.matches("KOE: 6 7").count() == 1,
            "wrong history after load={load}: {log:?}"
        );
        fs::remove_file(&export)?;
    }
    Ok(())
}

#[test]
#[ignore = "offscreen GPU and a local Chinese font"]
fn keyboard_controls_handle_history_visibility_and_decision_on_distinct_edges() -> Result<()> {
    use crysirror_core::service::{InputFrame, InputSourcesFrame, buttons, extended_keys};
    let font = std::env::var_os("CRYSIRROR_TEST_ZH_FONT").context("Chinese font fixture")?;
    for end_key in [buttons::PAGE_DOWN, 0] {
        let root = tempfile::tempdir()?;
        let mut code = Vec::new();
        command(&mut code, &[64, 28], &[1]);
        code.extend(text_page());
        let mut rt = localized_session(root.path(), code, "继续阅读", Some(Path::new(&font)))?;
        let start = Instant::now();
        let mut frames = 0;
        while !rt.vm_sessions_halted() {
            let info = rt.inspect();
            let status = info["sessions"][0]["native"]["native"]
                .as_str()
                .unwrap_or_default();
            if status.contains("line=43 ") {
                frames += 1;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(8) && frames < 260,
                "keyboard wait timed out at {status}, key={end_key}"
            );
            if [35, 70, 105, 140, 175].contains(&frames) {
                let id = rt.host.scene.visuals().keys().next().context("no frame")?;
                let image = rt
                    .assets
                    .surface(id.client, &format!("__surface/{}", id.local))
                    .context("frame")?;
                let rows: Vec<_> = image
                    .rgba
                    .chunks_exact(image.width as usize * 4)
                    .enumerate()
                    .filter(|(_, row)| row.chunks_exact(4).any(|pixel| pixel[0] > 100))
                    .map(|(y, _)| y)
                    .collect();
                let top = rows.first().copied();
                ensure!(
                    match frames {
                        70 => rows.is_empty(),
                        140 => top.is_some_and(|y| (250..350).contains(&y)),
                        _ => top.is_some_and(|y| y > 350),
                    },
                    "unexpected display at {frames}, top={top:?}, {status}"
                );
            }
            let input = InputFrame {
                buttons_down: match frames {
                    40..45 | 75..80 => buttons::SPACE,
                    110..115 => buttons::PAGE_UP,
                    120..125 => buttons::PAGE_DOWN, // stays in history
                    145..150 => buttons::KEY_Z,
                    180..185 => end_key,
                    _ => 0,
                },
                ..Default::default()
            };
            rt.host.publish_input_sources(InputSourcesFrame {
                keyboard_pointer: input,
                extended_keys: if end_key == 0 && (180..185).contains(&frames) {
                    extended_keys::KEY_X
                } else {
                    0
                },
                ..Default::default()
            })?;
            rt.tick_control(16, input)?;
            rt.host.take_pcm_output();
            std::thread::sleep(Duration::from_millis(3));
        }
        ensure!(
            frames >= 180,
            "keyboard action consumed the pending decision at frame {frames}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn masked_shortcuts_remain_pollable_through_native_keylist() -> Result<()> {
    use crysirror_core::service::{InputFrame, InputSourcesFrame, buttons, extended_keys};
    for (vk, bit, extra) in [
        (79, 0, extended_keys::KEY_O),
        (0x70, buttons::F1, 0),
        (0x7a, buttons::F11, 0),
        (0x2d, buttons::INSERT, 0),
        (0x4e, buttons::KEY_N, 0),
    ] {
        let root = voice_one_fixture()?;
        let mut code = Vec::new();
        command(&mut code, &[64, 40], &[vk]); // SCRIPT.SET_KEY_DISABLE
        code.push(1);
        words(&mut code, &[71]);
        command(&mut code, &[54], &[450]);
        // EXKOE_PLAY_WAIT(KEY[vk].ON_DOWN), matching the manual's typing example.
        code.extend([8, 2]);
        words(&mut code, &[10, 88]);
        command(&mut code, &[24, u32::MAX, vk, 1], &[]);
        let result_form = code.len() - 4;
        code[result_form..].copy_from_slice(&10u32.to_le_bytes());
        code.push(0x30);
        words(&mut code, &[0, 1, 10, 0, 0]);
        let mut rt = session(root.path(), code)?;
        let mut active = 0;
        let start = Instant::now();
        while !rt.vm_sessions_halted() {
            ensure!(
                start.elapsed() < Duration::from_secs(8),
                "stalled on virtual key {vk}"
            );
            let info = rt.inspect();
            let down = info["sessions"][0]["native"]["native"]
                .as_str()
                .unwrap_or_default()
                .contains("line=71 ");
            let frame = InputFrame {
                buttons_down: if down { bit } else { 0 },
                ..Default::default()
            };
            rt.host.publish_input_sources(InputSourcesFrame {
                keyboard_pointer: frame,
                extended_keys: if down { extra } else { 0 },
                ..Default::default()
            })?;
            rt.tick_control(16, frame)?;
            active += rt
                .host
                .take_pcm_output()
                .iter()
                .filter(|p| p[0].abs() > 0.00001)
                .count();
            std::thread::sleep(Duration::from_millis(2));
        }
        ensure!(
            active >= 9500,
            "KEY[{vk}].ON_DOWN returned false, audible frames {active}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires an offscreen Siglus GPU device"]
fn message_copy_uses_client_provider_and_keeps_the_page_waiting() -> Result<()> {
    use crysirror_core::{
        service::{
            DesktopProvider, DesktopRequest, DesktopRequestJob, DesktopRequestState,
            DesktopResponse, InputFrame, InputSourcesFrame, buttons, extended_keys,
        },
        state::ClientId,
    };
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Log {
        writes: Vec<(ClientId, String)>,
        finished: usize,
    }
    #[derive(Default)]
    struct Provider(Arc<Mutex<Log>>);
    struct Write(Arc<Mutex<Log>>, usize);
    impl DesktopProvider for Provider {
        fn begin(
            &self,
            owner: ClientId,
            request: DesktopRequest,
        ) -> crysirror_core::Result<Box<dyn DesktopRequestJob>> {
            let DesktopRequest::ClipboardWrite { text } = request else {
                panic!("unexpected desktop capability");
            };
            let mut log = self.0.lock().unwrap();
            assert_eq!(log.finished, log.writes.len(), "overlapping copies");
            log.writes.push((owner, text));
            Ok(Box::new(Write(self.0.clone(), 30)))
        }
    }
    impl DesktopRequestJob for Write {
        fn poll(&mut self) -> crysirror_core::Result<DesktopRequestState> {
            if self.1 > 0 {
                self.1 -= 1;
                return Ok(DesktopRequestState::Pending);
            }
            self.0.lock().unwrap().finished += 1;
            Ok(DesktopRequestState::Ready(
                DesktopResponse::ClipboardWritten,
            ))
        }
    }

    let root = tempfile::tempdir()?;
    let mut code = Vec::new();
    command(&mut code, &[64, 28], &[1]);
    code.extend(text_page());
    let mut rt = localized_session(root.path(), code, "copy", None)?;
    let provider = Arc::new(Provider::default());
    rt.host.desktop_provider = Some(provider.clone());
    let start = Instant::now();
    let mut frames = 0;
    while !rt.vm_sessions_halted() {
        let info = rt.inspect();
        let status = info["sessions"][0]["native"]["native"]
            .as_str()
            .unwrap_or_default();
        if status.contains("line=43 ") {
            frames += 1;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(8) && frames < 220,
            "{status}"
        );
        let input = InputFrame {
            // The page commits a complete press/release pair.
            buttons_down: if (140..145).contains(&frames) {
                buttons::ENTER
            } else {
                0
            },
            ..Default::default()
        };
        rt.host.publish_input_sources(InputSourcesFrame {
            keyboard_pointer: input,
            extended_keys: if matches!(frames, 30..=40 | 48..=53) {
                extended_keys::KEY_P
            } else {
                0
            },
            ..Default::default()
        })?;
        rt.tick_control(16, input)?;
        rt.host.take_pcm_output();
        std::thread::sleep(Duration::from_millis(3));
    }
    assert!(frames >= 145);
    let log = provider.0.lock().unwrap();
    assert_eq!(log.finished, 2);
    assert_eq!(log.writes, vec![(ClientId(1), "copy".to_owned()); 2]);
    Ok(())
}

#[test]
#[ignore = "requires the local Summer Pockets Steam save fixture and an offscreen GPU"]
fn steam_slot_copy_refreshes_the_next_thumbnail_without_replacing_a_live_object() -> Result<()> {
    let source = std::env::var_os("CRYSIRROR_TEST_SIGLUS_SAVES").context("save fixture")?;
    let source = Path::new(&source);
    let root = tempfile::tempdir()?;
    let saves = root.path().join("state/siglus/fixture/save");
    fs::create_dir_all(&saves)?;
    let original = fs::read(source.join("0000.sav"))?;
    let png = fs::read(source.join("0000.png"))?;
    let expected = image::load_from_memory(&png)?.to_rgb8();
    ensure!(expected.dimensions() == (354, 199));
    fs::write(saves.join("0000.sav"), &original)?;
    fs::write(saves.join("0000.png"), &png)?;
    image::RgbImage::from_pixel(354, 199, image::Rgb([182, 33, 77]))
        .save(saves.join("0001.png"))?;

    // The left object retains its original album. A second instantiation of
    // the same path after COPY_SAVE must acquire the newly published bytes.
    let mut code = Vec::new();
    command(&mut code, &[38, 2, u32::MAX, 1, 116], &[1, 1, 0, 0]);
    command(&mut code, &[54], &[160]);
    command(&mut code, &[63, 67], &[0, 1]);
    command(&mut code, &[38, 2, u32::MAX, 2, 116], &[1, 1, 400, 0]);
    code.push(1);
    words(&mut code, &[84]);
    command(&mut code, &[54], &[480]);
    let mut rt = start_fixture(
        root.path(),
        &[("entry", scene_chunk(code, "", &[]))],
        None,
        false,
        "#SAVE_THUMB.USE=1\n#SAVE_THUMB.TYPE=1\n#SAVE_THUMB.SIZE=354,199\n",
        [800, 600],
    )?;
    let start = Instant::now();
    let mut observed = false;
    while !rt.vm_sessions_halted() {
        rt.tick_control(16, Default::default())?;
        rt.host.take_pcm_output();
        let info = rt.inspect();
        let status = info["sessions"][0]["native"]["native"]
            .as_str()
            .unwrap_or_default();
        ensure!(start.elapsed() < Duration::from_secs(10), "{status}");
        if status.contains("line=84 ") && !observed {
            let id = rt.host.scene.visuals().keys().next().context("stage")?;
            let image = rt
                .assets
                .surface(id.client, &format!("__surface/{}", id.local))
                .context("frame")?;
            let pixel = |x: u32, y: u32| {
                let offset = ((y * image.width + x) * 4) as usize;
                &image.rgba[offset..offset + 3]
            };
            ensure!(fs::read(saves.join("0001.png"))? == png, "copy failed");
            for y in (8..190).step_by(16) {
                for x in (8..340).step_by(16) {
                    ensure!(pixel(x, y) == [182, 33, 77], "left: {:?}", pixel(x, y));
                    let right = pixel(x + 400, y);
                    let expected = expected.get_pixel(x, y).0;
                    ensure!(
                        right.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1),
                        "stale thumbnail at ({x},{y}): {right:?} expected {expected:?}"
                    );
                }
            }
            observed = true;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    ensure!(observed);
    for slot in ["0000", "0001"] {
        assert_eq!(fs::read(saves.join(format!("{slot}.sav")))?, original);
        assert_eq!(fs::read(saves.join(format!("{slot}.png")))?, png);
    }
    Ok(())
}
