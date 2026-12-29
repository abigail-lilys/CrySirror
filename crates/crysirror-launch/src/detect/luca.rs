// SPDX-License-Identifier: MPL-2.0
//! Match the executable and validate the corresponding LUCA script profile.
use super::{FileEvidence, Plan, SourcePath, find, listing, project};
use crate::source_path::SourceFile;
use anyhow::{Context, Result, ensure};
use crysirror_core::state::ClientId;
use crysirror_luca::adapter;
use crysirror_resource::DecodeContext;
use serde_json::json;

pub(super) fn detect(
    root: &SourcePath,
    names: &[String],
    executable: Option<&str>,
    name: &str,
) -> Result<Option<Plan>> {
    let matches = |exe: &str| {
        executable.is_none_or(|entry| entry.eq_ignore_ascii_case(exe)) && find(names, exe).is_some()
    };
    let harmonia = matches("HarmoniaFHD.exe");
    if !harmonia && !matches("LITBUS_WIN32.exe") {
        return Ok(None);
    }
    let Some(dir) = find(names, "files") else {
        return Ok(None);
    };
    let root = root.canonicalize()?;
    let folder = root.join(dir).canonicalize()?;
    ensure!(
        folder.starts_with(&root),
        "LUCA resource folder outside installation"
    );
    let contents = listing(&folder)?;
    let Some(script) = find(&contents, "SCRIPT.PAK") else {
        return Ok(None);
    };
    let open = |name: &String| -> Result<_> {
        let path = folder.join(name).canonicalize()?;
        ensure!(
            path.starts_with(&folder) && path.is_file(),
            "LUCA archive outside resource folder"
        );
        Ok(SourceFile::open(path)?.into_reader())
    };
    let cx = DecodeContext::new(ClientId(1));
    let mut archives = vec![script];
    let config = if harmonia {
        let Some(param) = find(&contents, "PARAM.PAK") else {
            return Ok(None);
        };
        let game = crysirror_luca::Harmonia::open(open(script)?, open(param)?, &cx)
            .context("Harmonia FHD scenario profile")?;
        game.chapter(1, &cx)?;
        archives.push(param);
        json!({"root":"","language":"zh-CN","font":"default","title":true,"intro":true})
    } else {
        // LB_EN starts directly in the story. Its script has a different
        // record layout and does not use the FHD title or PARAM.PAK.
        let scenario = crysirror_luca::profile::ScriptConfig {
            dialect: "lb_en".into(),
            entry: "SEEN0513".into(),
            archive: script.clone(),
            opcodes: vec![],
        };
        crysirror_luca::vm::Scenario::from_pak(open(script)?, &scenario, &cx)
            .context("Little Busters! English Edition scenario profile")?;
        json!({"root":"","language":"en","font":"default","scenario":scenario})
    };
    Ok(Some(Plan {
        engine: "LUCA System",
        project: project(name, adapter::CANVAS, adapter::ENGINE_ID, config),
        evidence: archives
            .into_iter()
            .map(|file| FileEvidence {
                path: format!("{dir}/{file}"),
                identity: None,
            })
            .collect(),
        profiles: Default::default(),
        mounts: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish_intro(rt: &mut crysirror_runtime::Runtime) -> Result<()> {
        use crysirror_core::service::{HostServices, InputFrame, buttons};
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut seen = Vec::new();
        loop {
            let state = rt.inspect();
            let native = &state["sessions"][0]["native"];
            assert_eq!(native["pc"], 0);
            let menu = &native["title"];
            if menu["intro"].is_null() {
                break;
            }
            assert!(menu["selected"].is_null());
            assert!(!rt.host.audio_playing(ClientId(1), 1)?);
            let id = menu["intro"]["image"]
                .as_u64()
                .context("missing intro ID")?;
            if seen.last() != Some(&id) {
                seen.push(id);
            }
            ensure!(Instant::now() < deadline, "LUCA intro timeout");
            rt.tick(
                40,
                InputFrame {
                    buttons_down: buttons::CTRL,
                    ..Default::default()
                },
            )?;
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(seen, [60049, 60029, 60030, 60031, 60028]);
        let state = rt.inspect();
        let menu = &state["sessions"][0]["native"]["title"];
        assert_eq!(menu["revealing"], true);
        assert!(menu["selected"].is_null());
        Ok(())
    }

    #[test]
    fn filename_alone_does_not_claim_the_engine() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let dir = SourcePath::local(folder.path());
        std::fs::write(folder.path().join("HarmoniaFHD.exe"), [])?;
        assert!(detect(&dir, &listing(&dir)?, None, "game")?.is_none());
        let files = folder.path().join("FiLeS");
        std::fs::create_dir(&files)?;
        for p in ["script.pak", "param.pak"] {
            std::fs::write(files.join(p), [0; 96])?;
        }
        assert!(detect(&dir, &listing(&dir)?, None, "game").is_err());
        assert!(detect(&dir, &listing(&dir)?, Some("other.exe"), "game")?.is_none());
        Ok(())
    }

    #[test]
    fn lb_en_requires_its_opening_script_and_honors_the_selected_executable() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let dir = SourcePath::local(folder.path());
        std::fs::write(folder.path().join("litbus_win32.EXE"), [])?;
        let files = folder.path().join("FiLeS");
        std::fs::create_dir(&files)?;
        let names = listing(&dir)?;
        assert!(detect(&dir, &names, None, "game")?.is_none());
        let script = files.join("script.pak");
        std::fs::write(&script, [0; 96])?;
        assert!(detect(&dir, &names, None, "game").is_err());
        assert!(detect(&dir, &names, Some("other.exe"), "game")?.is_none());

        // One four-byte END record in an authored LUCA archive.
        let mut pak = vec![0; 72];
        for (at, value) in [
            (0, 72u32),
            (4, 1),
            (8, 1),
            (12, 4),
            (36, 61),
            (40, 52),
            (44, 18),
            (48, 4),
        ] {
            pak[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        pak[32..36].copy_from_slice(&[1, 6, 10, 8]);
        pak[52..60].copy_from_slice(b"SEEN0000");
        pak.extend([4, 0, 0x18, 0]);
        std::fs::write(&script, &pak)?;
        assert!(detect(&dir, &names, None, "game").is_err());
        pak[52..60].copy_from_slice(b"SEEN0513");
        std::fs::write(&script, pak)?;
        for entry in [None, Some("LITBUS_WIN32.exe")] {
            let plan = super::super::detect_source_with_entry(&dir, entry)?;
            let client = &plan.project["clients"][0];
            assert_eq!(client["adapter"], adapter::ENGINE_ID);
            let config: adapter::Config = serde_json::from_value(client["config"].clone())?;
            config.validate()?;
            assert_eq!(client["config"]["language"], "en");
            let scenario = config.scenario.context("missing LB_EN profile")?;
            assert_eq!(scenario.dialect, "lb_en");
            assert_eq!(scenario.entry, "SEEN0513");
            assert_eq!(scenario.archive, "script.pak");
            assert_eq!(plan.evidence[0].path, "FiLeS/script.pak");
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires CRYSIRROR_TEST_LB_EN"]
    fn installed_lb_en_reaches_the_first_interactive_message() -> Result<()> {
        use crysirror_core::service::InputFrame;
        use std::time::{Duration, Instant};
        let root = std::path::PathBuf::from(
            std::env::var_os("CRYSIRROR_TEST_LB_EN").context("installation")?,
        );
        let temp = tempfile::tempdir()?;
        let plan = super::super::detect(&root)?;
        let runtime = crysirror_runtime::Runtime::with_asset_root(
            serde_json::from_value(plan.project.clone())?,
            &root,
            temp.path(),
            crate::core::adapter_registry()?,
        )?;
        let mut core = crate::core::bootstrap(runtime, &plan)?;
        let rt = core.rt();
        crate::core::load_fonts(rt, None)?;
        crate::core::settle_vm_preparations(rt)?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            rt.tick(40, InputFrame::default())?;
            let state = rt.inspect();
            let native = &state["sessions"][0]["native"];
            ensure!(native["error"].is_null(), "LB_EN startup error: {native}");
            if native["input"] == true {
                assert_eq!(native["dialect"], "lb_en");
                assert_eq!(native["chapter"], 1);
                assert_eq!(native["pc"], 8730);
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "LB_EN startup timeout: {native}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    #[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
    fn directory_and_selected_executable_reach_the_luca_profile() -> Result<()> {
        let root = std::path::PathBuf::from(
            std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
        );
        let dir = SourcePath::local(&root);
        for entry in [None, Some("HarmoniaFHD.exe")] {
            let plan = super::super::detect_source_with_entry(&dir, entry)?;
            assert_eq!(plan.engine, "LUCA System");
            assert_eq!(plan.project["clients"][0]["adapter"], adapter::ENGINE_ID);
            assert_eq!(plan.project["canvas"], json!(adapter::CANVAS));
            assert!(
                plan.evidence
                    .iter()
                    .any(|e| e.path.eq_ignore_ascii_case("files/SCRIPT.PAK"))
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires CRYSIRROR_TEST_HARMONIA_FHD pointing at a local installation"]
    fn installed_game_reaches_interactive_narration() -> Result<()> {
        use crysirror_core::service::{HostServices, InputFrame, buttons};
        use crysirror_runtime::Runtime;
        use std::time::{Duration, Instant};
        let root = std::path::PathBuf::from(
            std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
        );
        let temp = tempfile::tempdir()?;
        let plan = super::super::detect(&root)?;
        let project = serde_json::from_value(plan.project.clone())?;
        let runtime = Runtime::with_asset_root(
            project,
            &root,
            temp.path(),
            crate::core::adapter_registry()?,
        )?;
        let mut core = crate::core::bootstrap(runtime, &plan)?;
        let rt = core.rt();
        crate::core::load_fonts(rt, None)?;
        crate::core::settle_vm_preparations(rt)?;
        assert_eq!(rt.host.now_ms(), 0);
        let client = ClientId(1);
        let deadline = Instant::now() + Duration::from_secs(90);
        fn caption(paint: &crysirror_scene::layer::Paint) -> Result<&str> {
            match paint {
                crysirror_scene::layer::Paint::Text { text, .. } => Ok(text),
                _ => anyhow::bail!("expected LUCA text layer"),
            }
        }
        finish_intro(rt)?;
        rt.tick(
            600,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        assert_eq!(
            rt.inspect()["sessions"][0]["native"]["title"]["selected"],
            "Start"
        );
        rt.tick(
            1,
            InputFrame {
                buttons_pressed: buttons::ENTER,
                ..Default::default()
            },
        )?;
        let mut first = None;
        loop {
            ensure!(Instant::now() < deadline, "LUCA player timeout");
            rt.tick(40, InputFrame::default())?;
            if rt.host.engine.layers.get(client, 0x4c55_0101).is_some() {
                let session = &rt.inspect()["sessions"][0];
                if session["native"]["input"] == true {
                    assert_eq!(session["engine"], adapter::ENGINE_ID);
                    assert_eq!(session["native"]["language"], "zh-CN");
                    if let Some(first_page) = first.as_ref() {
                        assert_eq!(session["native"]["pc"], 4446);
                        for (key, open) in [
                            (buttons::WHEEL_UP, true),
                            (buttons::ENTER, false),
                            (0, false),
                        ] {
                            rt.tick(
                                16,
                                InputFrame {
                                    buttons_pressed: key,
                                    buttons_down: if key == buttons::WHEEL_UP {
                                        0
                                    } else {
                                        buttons::CTRL
                                    },
                                    ..Default::default()
                                },
                            )?;
                            let view = rt.inspect();
                            let native = &view["sessions"][0]["native"];
                            assert_eq!(native["input"], true);
                            assert_eq!(native["pc"], 4446);
                            assert_eq!(native["reviewing"], open);
                            let page = rt.host.engine.layers.get(client, 0x4c55_0103);
                            if open {
                                let page = page.context("missing LUCA history")?;
                                ensure!(
                                    matches!(&page.paint,crysirror_scene::layer::Paint::Text{font,size:35,..} if font.starts_with("__font/1/")),
                                    "LUCA history lost the bitmap font"
                                );
                                ensure!(
                                    caption(&page.paint)? == first_page,
                                    "LUCA history caption differs"
                                );
                            } else {
                                assert!(page.is_none());
                            }
                        }
                        // Release Ctrl, then activate auto on the retained
                        // caption. The default slider values apply to this
                        // localized, unvoiced line.
                        let current = &rt
                            .host
                            .engine
                            .layers
                            .get(client, 0x4c55_0101)
                            .context("current message")?
                            .paint;
                        let units = caption(current)?.encode_utf16().count() as u64;
                        ensure!(
                            !rt.host.audio_playing(client, 0)?,
                            "unexpected narration voice"
                        );
                        rt.tick(
                            16,
                            InputFrame {
                                buttons_pressed: buttons::KEY_A,
                                ..Default::default()
                            },
                        )?;
                        rt.tick(999 + 50 * units, InputFrame::default())?;
                        let state = rt.inspect();
                        let native = &state["sessions"][0]["native"];
                        assert_eq!(native["auto"], true);
                        assert_eq!(native["input"], true);
                        assert_eq!(native["pc"], 4446);
                        assert!(rt.host.engine.layers.get(client, 0x4c55_0105).is_some());
                        rt.tick(1, InputFrame::default())?;
                        assert_ne!(rt.inspect()["sessions"][0]["native"]["pc"], 4446);
                        assert!(rt.host.engine.layers.get(client, 0x4c55_0105).is_none());
                        break;
                    }
                    assert_eq!(session["native"]["pc"], 4364);
                    first = Some(
                        caption(
                            &rt.host
                                .engine
                                .layers
                                .get(client, 0x4c55_0101)
                                .context("first message")?
                                .paint,
                        )?
                        .to_owned(),
                    );
                    rt.tick(
                        16,
                        InputFrame {
                            buttons_pressed: buttons::ENTER,
                            ..Default::default()
                        },
                    )?;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires installed Harmonia FHD and a wgpu adapter"]
    fn installed_luca_saves_the_scene_without_the_browser() -> Result<()> {
        save_and_restore(SaveRoute::Browser)
    }

    #[test]
    #[ignore = "requires installed Harmonia FHD and a wgpu adapter"]
    fn installed_luca_system_menu_captures_only_the_story_and_retires_on_load() -> Result<()> {
        save_and_restore(SaveRoute::System)
    }

    #[test]
    #[ignore = "requires installed Harmonia FHD and a wgpu adapter"]
    fn installed_luca_quick_slot_round_trips_through_system_menu() -> Result<()> {
        save_and_restore(SaveRoute::Quick)
    }

    enum SaveRoute {
        Browser,
        System,
        Quick,
    }

    fn save_and_restore(route: SaveRoute) -> Result<()> {
        let via_menu = !matches!(route, SaveRoute::Browser);
        let quick = matches!(route, SaveRoute::Quick);
        use crysirror_core::{
            path::{Mount, VfsPath},
            service::{HostServices, InputFrame, buttons},
        };
        use crysirror_runtime::Runtime;
        use crysirror_wgpu::{Gpu, Renderer};
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };
        let root = std::path::PathBuf::from(
            std::env::var_os("CRYSIRROR_TEST_HARMONIA_FHD").context("installation")?,
        );
        let temp = tempfile::tempdir()?;
        let plan = super::super::detect(&root)?;
        let project = serde_json::from_value(plan.project.clone())?;
        let runtime = Runtime::with_asset_root(
            project,
            &root,
            temp.path(),
            crate::core::adapter_registry()?,
        )?;
        let mut core = crate::core::bootstrap(runtime, &plan)?;
        let rt = core.rt();
        let font = super::super::system_font_for_locale(Some("zh-CN"))
            .context("LUCA test requires a local static font")?;
        crate::core::load_fonts(rt, Some(&font))?;
        crate::core::settle_vm_preparations(rt)?;
        assert_eq!(rt.host.now_ms(), 0);
        let client = ClientId(1);

        let gpu = Arc::new(pollster::block_on(Gpu::request(
            &wgpu::Instance::default(),
            None,
        ))?);
        let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
        rt.set_canvas_image_presenter(true);
        let deadline = Instant::now() + Duration::from_secs(180);
        let press = |buttons_pressed| InputFrame {
            buttons_pressed,
            ..Default::default()
        };
        if !via_menu {
            // Sample the localized warning during its steady hold.
            rt.tick(1500, press(0))?;
            let mut picture = rt
                .host
                .engine
                .layers
                .get(client, 0x4c55_6001)
                .context("missing warning")?
                .clone();
            assert_eq!(picture.opacity, 255);
            assert_eq!(picture.rect, [0., 0., 1920., 1080.]);
            picture.order = [0, 0];
            let layers = Arc::new(vec![picture]);
            let pixels = loop {
                if let Some(pixels) = renderer.materialize_snapshot(
                    &mut rt.assets,
                    client.0,
                    adapter::CANVAS,
                    &layers,
                )? {
                    break pixels;
                }
                ensure!(Instant::now() < deadline, "LUCA warning timeout");
                rt.tick(1, press(0))?;
                std::thread::sleep(Duration::from_millis(1));
            };
            let mut range = (255u8, 0u8);
            for p in pixels.pixels().filter(|p| p[3] > 192) {
                range = (range.0.min(p[0]), range.1.max(p[0]));
            }
            ensure!(range.1.saturating_sub(range.0) > 100, "blank LUCA warning");
        }
        finish_intro(rt)?;
        if !via_menu {
            // Halfway through the 90-tick wipe, sample the outgoing image
            // in isolation. The same title background sits below it.
            for ms in [1500, 1500, 1500, 1250] {
                rt.tick(ms, press(0))?;
            }
            let mut overlay = rt
                .host
                .engine
                .layers
                .get(client, 0x4c55_6009)
                .context("missing title wipe")?
                .clone();
            assert!(
                overlay
                    .filter
                    .as_ref()
                    .and_then(|f| f.program.as_ref())
                    .is_some()
            );
            overlay.order = [0, 0];
            let layers = Arc::new(vec![overlay]);
            let pixels = loop {
                if let Some(image) = renderer.materialize_snapshot(
                    &mut rt.assets,
                    client.0,
                    adapter::CANVAS,
                    &layers,
                )? {
                    break image;
                }
                ensure!(Instant::now() < deadline, "LUCA title wipe timeout");
                rt.tick(1, press(0))?;
                std::thread::sleep(Duration::from_millis(1));
            };
            assert_eq!(pixels.get_pixel(960, 100)[3], 0);
            assert!((126..=130).contains(&pixels.get_pixel(960, 540)[3]));
            assert_eq!(pixels.get_pixel(960, 950)[3], 255);
            rt.tick(800, press(0))?;
        } else {
            rt.tick(600, press(buttons::ENTER))?;
        }
        assert!(rt.host.engine.layers.get(client, 0x4c55_6009).is_none());
        assert_eq!(
            rt.inspect()["sessions"][0]["native"]["title"]["selected"],
            "Start"
        );
        // Verify the installed sheet's two focus states in the presenter.
        let mut title_pixels = |rt: &mut Runtime, options: bool| -> Result<Vec<u8>> {
            let mut layers = rt
                .host
                .engine
                .layers
                .prefix_snapshot_specs(client, [7, 0])?;
            if !options {
                assert_eq!(layers.len(), 9);
            }
            for layer in &mut layers {
                if layer.id != 0x4c55_6000 {
                    layer.parent = Some(0x4c55_6000);
                }
            }
            let layers = Arc::new(layers);
            loop {
                if let Some(image) = renderer.materialize_snapshot(
                    &mut rt.assets,
                    client.0,
                    adapter::CANVAS,
                    &layers,
                )? {
                    return Ok(image.into_raw());
                }
                ensure!(Instant::now() < deadline, "LUCA title timeout");
                rt.tick(1, press(0))?;
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let start = title_pixels(rt, false)?;
        rt.tick(1, press(buttons::DOWN))?;
        let load = title_pixels(rt, false)?;
        let mut changed = [0; 2];
        for (i, (a, b)) in start.chunks_exact(4).zip(load.chunks_exact(4)).enumerate() {
            if a != b {
                let (x, y) = (i % 1920, i / 1920);
                ensure!(
                    (780..1140).contains(&x) && (334..540).contains(&y),
                    "LUCA title change outside button"
                );
                changed[usize::from(y >= 430)] += 1;
            }
        }
        assert!(changed.iter().all(|&n| n > 200));
        rt.tick(1, press(buttons::UP))?;
        if quick {
            // Compare the two preview lines in isolation from the labels.
            // Continue into the story and quick-load with the replacement face.
            let menu = |rt: &mut Runtime, key| -> Result<()> {
                rt.tick(16, press(key))?;
                loop {
                    let state = rt.inspect();
                    let vm = &state["sessions"][0]["native"];
                    ensure!(
                        Instant::now() < deadline
                            && vm["pc"] == 0
                            && vm["title"]["failure"].is_null(),
                        "LUCA preview {vm}"
                    );
                    if vm["title"]["loading"] == false {
                        return Ok(());
                    }
                    rt.tick(1, press(0))?;
                    std::thread::sleep(Duration::from_millis(1));
                }
            };
            for key in [
                buttons::DOWN,
                buttons::DOWN,
                buttons::DOWN,
                buttons::ENTER,
                buttons::KEY_T,
            ] {
                menu(rt, key)?;
            }
            let original = title_pixels(rt, true)?;
            menu(rt, buttons::RIGHT)?;
            let alternate = title_pixels(rt, true)?;
            for first in [620, 720] {
                let mut changed = 0;
                for y in first..first + 80 {
                    for x in 480..1430 {
                        let offset = 4 * (1920 * y + x);
                        if original[offset..offset + 4] != alternate[offset..offset + 4] {
                            changed += 1;
                        }
                    }
                }
                ensure!(changed > 150, "LUCA preview unchanged at row {first}");
            }
            for key in [
                buttons::ESCAPE,
                buttons::ESCAPE,
                buttons::UP,
                buttons::UP,
                buttons::UP,
            ] {
                menu(rt, key)?;
            }
            assert_eq!(
                rt.inspect()["sessions"][0]["native"]["options"]["font_style"],
                1
            );
        }
        let mut check_fade = quick;
        let mut page_window = None;
        let mut page_text = None;
        let mut window_assets = Vec::new();
        let mut key = buttons::ENTER;
        loop {
            rt.tick(120, press(key))?;
            let state = rt.inspect();
            let vm = &state["sessions"][0]["native"];
            ensure!(
                Instant::now() < deadline,
                "LUCA chapter two timeout at {vm}"
            );
            if check_fade && vm["revealing_text"] == true {
                // At 25 ms the first cell has received 25/48 of its
                // coverage, including the leading unit at time zero.
                rt.tick(25, press(0))?;
                let mut text = rt
                    .host
                    .engine
                    .layers
                    .get(client, 0x4c55_0101)
                    .context("fading text")?
                    .clone();
                let crysirror_scene::layer::Paint::GlyphRun { glyphs, .. } = &text.paint else {
                    anyhow::bail!("LUCA reveal lost positioned glyphs")
                };
                assert_eq!(glyphs.last().context("first cell")?.color.unwrap()[3], 132);
                let bounds = [text.rect[2] as u32, text.rect[3] as u32];
                text.rect[..2].fill(0.);
                let layers = Arc::new(vec![text]);
                loop {
                    if let Some(image) =
                        renderer.materialize_snapshot(&mut rt.assets, client.0, bounds, &layers)?
                    {
                        let peak = image
                            .pixels()
                            .map(|pixel| pixel[3])
                            .max()
                            .unwrap_or_default();
                        ensure!(
                            (120..=133).contains(&peak),
                            "LUCA partial glyph peak alpha {peak}"
                        );
                        break;
                    }
                    ensure!(Instant::now() < deadline, "LUCA fade readback timeout");
                    rt.tick(1, press(0))?;
                    std::thread::sleep(Duration::from_millis(1));
                }
                check_fade = false;
            }
            key = 0;
            if vm["input"] == true {
                if quick && vm["chapter"] == 2 && vm["pc"] == 306 {
                    page_window = rt.host.engine.layers.get(client, 0x4c55_0100).cloned();
                    page_text = rt.host.engine.layers.get(client, 0x4c55_0101).cloned();
                }
                if vm["chapter"] == 2 && vm["pc"] == 26944 {
                    break;
                }
                key = buttons::ENTER;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        ensure!(!check_fade, "missing live LUCA text fade");
        // DRAW 18 at PC 26936 overlaps this MESSAGE. Wait for the
        // actor to settle before saving the static scene.
        rt.tick(500, InputFrame::default())?;
        if quick {
            // Re-read the earlier full page after switching to dialogue.
            // Both CZ surfaces must still be bound until replacement commits.
            let page = page_window.context("chapter two page window")?;
            let dialogue = rt
                .host
                .engine
                .layers
                .get(client, 0x4c55_0100)
                .context("held window")?
                .clone();
            assert_eq!(page.rect, [0., 0., 1920., 1080.]);
            assert_eq!(dialogue.rect, [0., 675., 1920., 405.]);
            for (panel, y) in [(page, 540), (dialogue, 880)] {
                let crysirror_scene::layer::Paint::Image { asset, .. } = &panel.paint else {
                    anyhow::bail!("missing window artwork")
                };
                window_assets.push(asset.clone());
                let layers = Arc::new(vec![panel]);
                loop {
                    if let Some(image) = renderer.materialize_snapshot(
                        &mut rt.assets,
                        client.0,
                        adapter::CANVAS,
                        &layers,
                    )? {
                        assert_eq!(image.get_pixel(0, y)[3], 0);
                        assert_eq!(image.get_pixel(960, 0)[3], 0);
                        if y == 880 {
                            assert_eq!(image.get_pixel(960, 740)[3], 0);
                            assert_eq!(image.get_pixel(960, 1075)[3], 0);
                        }
                        let [r, g, b, a] = image.get_pixel(960, y).0;
                        assert_eq!([r, g, b], [0; 3]);
                        assert!((159..=161).contains(&a), "window alpha {a}");
                        break;
                    }
                    ensure!(Instant::now() < deadline, "LUCA window readback timeout");
                    rt.tick(1, press(0))?;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            assert_ne!(window_assets[0], window_assets[1]);
            // Draw the same two cells on the first and last rows of the
            // chapter's actual viewport. Blank lines still consume pitch.
            let face = rt
                .host
                .font_library(client)?
                .resolve("luca-dialogue-46-style-1")?
                .context("LUCA spread face")?;
            let mut layer = page_text.context("chapter two page text")?;
            assert_eq!(layer.rect, [147., 159., 1550., 780.]);
            let crysirror_scene::layer::Paint::GlyphRun { font, size, .. } = &layer.paint else {
                anyhow::bail!("unpositioned page text")
            };
            assert_eq!(font, &face.alias);
            assert_eq!(*size, 46.);
            let prefix = format!("天空{}", "\n".repeat(11));
            layer.paint = crysirror_scene::layer::Paint::wrapped_spans_with_pitch(
                rt.host.text_measurement(client)?.as_ref(),
                &face.alias,
                46,
                [1550, 780],
                &[(&prefix, [98, 188, 255, 255]), ("天空", [255; 4])],
                65,
            )?;
            let layers = Arc::new(vec![layer]);
            loop {
                if let Some(image) = renderer.materialize_snapshot(
                    &mut rt.assets,
                    client.0,
                    adapter::CANVAS,
                    &layers,
                )? {
                    let mut blue = Vec::new();
                    let mut white = Vec::new();
                    for (x, y, pixel) in image.enumerate_pixels() {
                        let [r, g, b, a] = pixel.0;
                        if a < 240 {
                            continue;
                        }
                        ensure!(
                            (147..260).contains(&x) && (159..939).contains(&y),
                            "spread outside bounds"
                        );
                        if r < g && g < b {
                            blue.push(y);
                        }
                        if r > 230 && g > 230 && b > 230 {
                            white.push(y);
                        }
                    }
                    ensure!(
                        blue.len() > 20 && blue.iter().map(|y| y + 715).eq(white.iter().copied()),
                        "mixed spread readback, blue={} white={}",
                        blue.len(),
                        white.len()
                    );
                    break;
                }
                ensure!(Instant::now() < deadline, "LUCA spread timeout");
                rt.tick(1, press(0))?;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let wait_panel = |rt: &mut Runtime, field: &str| -> Result<()> {
            loop {
                let state = rt.inspect();
                let vm = &state["sessions"][0]["native"];
                ensure!(
                    Instant::now() < deadline && vm["pc"] == 26944,
                    "LUCA {field} wait {vm}"
                );
                if vm[field]["loading"] == false {
                    return Ok(());
                }
                rt.tick(1, press(0))?;
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        if via_menu {
            rt.tick(1, press(buttons::MOUSE_RIGHT))?;
            wait_panel(rt, "system_menu")?;
            assert_eq!(
                rt.inspect()["sessions"][0]["native"]["system_menu"]["selected"],
                "Save"
            );
            let icon = rt
                .host
                .engine
                .layers
                .get(client, 0x4c55_6001)
                .context("LUCA save button")?
                .clone();
            let layers = Arc::new(vec![icon]);
            loop {
                if let Some(image) = renderer.materialize_snapshot(
                    &mut rt.assets,
                    client.0,
                    adapter::CANVAS,
                    &layers,
                )? {
                    let ink = image
                        .as_raw()
                        .chunks_exact(4)
                        .filter(|px| px[3] > 192)
                        .count();
                    ensure!(
                        (20_000..65_000).contains(&ink),
                        "LUCA system icon ink {ink}"
                    );
                    break;
                }
                ensure!(Instant::now() < deadline, "LUCA system icon timeout");
                rt.tick(1, press(0))?;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        let mut captures = 0;
        let keys: &[u64] = if quick {
            rt.tick(1, press(buttons::DOWN))?;
            wait_panel(rt, "system_menu")?;
            assert_eq!(
                rt.inspect()["sessions"][0]["native"]["system_menu"]["selected"],
                "QuickSave"
            );
            &[buttons::ENTER, buttons::MOUSE_LEFT]
        } else if via_menu {
            // Save once, confirm the selected slot a second time, then load
            // from the newly published page. Both captures exclude the UI.
            &[
                buttons::ENTER,
                buttons::MOUSE_LEFT,
                buttons::ENTER,
                buttons::RIGHT,
                buttons::ENTER,
            ]
        } else {
            &[buttons::KEY_L, buttons::KEY_S]
        };
        for (step, &key) in keys.iter().enumerate() {
            let mut captured = false;
            rt.tick(
                1,
                InputFrame {
                    pointer_x: if quick { 1150 } else { 300 },
                    pointer_y: if quick { 754 } else { 256 },
                    ..press(key)
                },
            )?;
            loop {
                let state = rt.inspect();
                let vm = &state["sessions"][0]["native"];
                let slots = &vm["slots"];
                ensure!(
                    Instant::now() < deadline && slots["error"].is_null(),
                    "LUCA capture failed {vm}"
                );
                assert_eq!(vm["pc"], 26944);
                if quick && step == 1 && slots.is_null() {
                    assert_eq!(vm["system_menu"]["selected"], "QuickSave");
                    break;
                }
                if slots["loading"] == false {
                    assert_eq!(slots["slot"], if quick { 121 } else { 1 });
                    assert_eq!(slots["state"], if step == 0 { "empty" } else { "preview" });
                    if step == 2 || step == 3 {
                        let accepting = step == 3;
                        assert_eq!(
                            slots["overwrite"],
                            if accepting { "replace" } else { "cancel" }
                        );
                        // Render only the overlay. Sample outside the text to
                        // check the initial safe focus and its keyboard change.
                        let mut layers = rt
                            .host
                            .engine
                            .layers
                            .prefix_snapshot_specs(client, [11, 0])?;
                        layers.retain(|layer| layer.order[0] == 10);
                        // Use the full-canvas dimmer as the local snapshot root.
                        for layer in &mut layers {
                            if layer.id != 0x4c55_5000 {
                                layer.parent = Some(0x4c55_5000);
                            }
                        }
                        let layers = Arc::new(layers);
                        let image = loop {
                            if let Some(image) = renderer.materialize_snapshot(
                                &mut rt.assets,
                                client.0,
                                adapter::CANVAS,
                                &layers,
                            )? {
                                break image;
                            }
                            ensure!(Instant::now() < deadline, "LUCA confirmation timeout");
                            rt.tick(1, press(0))?;
                            std::thread::sleep(Duration::from_millis(1));
                        };
                        let cancel = image.get_pixel(560, 730)[0];
                        let replace = image.get_pixel(1000, 730)[0];
                        assert!(cancel.abs_diff(replace) > 20);
                        assert_eq!(replace < cancel, accepting);
                    } else {
                        assert!(slots["overwrite"].is_null());
                    }
                    break;
                }
                rt.prepare_canvas_images(|request, assets| {
                    assert_eq!(request.size, [1920, 1080]);
                    assert!(request.layers.iter().all(|layer| layer.order < [8, 0]));
                    assert!(
                        request
                            .layers
                            .iter()
                            .filter(|l| matches!(
                                l.paint,
                                crysirror_scene::layer::Paint::Image { .. }
                            ))
                            .count()
                            >= 2
                    );
                    captured = true;
                    renderer.snapshot_readback(
                        assets,
                        request.client,
                        request.size,
                        &request.layers,
                    )
                })?;
                rt.tick(1, InputFrame::default())?;
                std::thread::sleep(Duration::from_millis(1));
            }
            captures += usize::from(captured);
        }
        assert_eq!(captures, if via_menu && !quick { 2 } else { 1 });
        let storage = rt.host.storage(client)?;
        let read = |name: &str| storage.read(&VfsPath::new(Mount::Save, name)?);
        let cx = DecodeContext::new(client);
        let prefix = if quick { "data121" } else { "data001" };
        let thumb = crysirror_luca::save::decode_thumbnail(&cx, &read(&format!("{prefix}.thm"))?)?;
        assert!(
            thumb
                .rgba
                .chunks_exact(4)
                .any(|pixel| pixel != &thumb.rgba[..4])
        );
        let game = crysirror_luca::Harmonia::open(
            storage.open_read(&VfsPath::new(Mount::Asset, "files/SCRIPT.PAK")?)?,
            storage.open_read(&VfsPath::new(Mount::Asset, "files/PARAM.PAK")?)?,
            &cx,
        )?;
        let story =
            crysirror_luca::save::StoryData::parse(&game, &cx, &read(&format!("{prefix}.dat"))?)?;
        assert_eq!(story.location().pc, 26944);
        assert!(!story.backlog().is_empty());
        let images = story.current().images();
        assert!(
            images
                .iter()
                .any(|(_, row)| u16::from_le_bytes([row[76], row[77]]) == 10755)
        );
        if via_menu {
            if !quick {
                rt.tick(1, press(buttons::KEY_R))?;
                assert_eq!(
                    rt.inspect()["sessions"][0]["native"]["slots"]["loading"],
                    false
                );
                rt.tick(1, press(buttons::ESCAPE))?;
            }
            rt.tick(1, press(buttons::RIGHT))?;
            if quick {
                assert_eq!(
                    rt.inspect()["sessions"][0]["native"]["system_menu"]["selected"],
                    "QuickLoad"
                );
            }
            rt.tick(1, press(buttons::ENTER))?;
            wait_panel(rt, "slots")?;
            assert_eq!(
                rt.inspect()["sessions"][0]["native"]["slots"]["state"],
                "preview"
            );
            rt.tick(1, press(buttons::ENTER))?;
        } else {
            rt.tick(1, press(buttons::KEY_R))?;
        }
        loop {
            rt.tick(1, InputFrame::default())?;
            let state = rt.inspect();
            let vm = &state["sessions"][0]["native"];
            ensure!(
                Instant::now() < deadline && vm["slots"]["error"].is_null(),
                "LUCA reload failed {vm}"
            );
            if vm["slots"].is_null() {
                assert!(vm["system_menu"].is_null());
                assert!(rt.host.engine.layers.get(client, 0x4c55_6000).is_none());
                assert_eq!(vm["pc"], 26944);
                assert_eq!(vm["input"], true);
                assert!(rt.host.audio_playing(client, 0)?);
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        for asset in window_assets {
            assert!(rt.host.published_image_resource(client, &asset)?.is_none());
        }
        // Isolate the restored text on a transparent canvas. This exercises
        // the presenter catalogue, including canonical client scope.
        let mut text = rt
            .host
            .engine
            .layers
            .get(client, 0x4c55_0101)
            .context("restored dialogue")?
            .clone();
        let crysirror_scene::layer::Paint::Text { font, size, .. } = &text.paint else {
            anyhow::bail!("LUCA dialogue lost text")
        };
        assert_eq!(*size, 40);
        assert!(font.starts_with("__font/1/"));
        let size = [text.rect[2] as u32, text.rect[3] as u32];
        text.rect[..2].fill(0.);
        let layers = Arc::new(vec![text]);
        let reader = loop {
            if let Some(reader) =
                renderer.snapshot_readback(&mut rt.assets, client.0, size, &layers)?
            {
                break reader;
            }
            ensure!(Instant::now() < deadline, "LUCA text readback timeout");
            rt.tick(1, InputFrame::default())?;
            std::thread::sleep(Duration::from_millis(1));
        };
        let pixels = crysirror_resource::read_all(&*reader, 8 << 20)?;
        assert_eq!(pixels.len(), (size[0] * size[1] * 4) as usize);
        let ink = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 192)
            .count();
        ensure!(
            ink > 40 && ink < pixels.len() / 8,
            "missing or opaque LUCA text"
        );
        Ok(())
    }
}
