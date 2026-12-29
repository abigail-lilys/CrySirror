// SPDX-License-Identifier: MPL-2.0
//! The original loose fixture is external and is not redistributed.
use crysirror_core::service::{InputFrame, buttons};
use crysirror_runtime::{AdapterRegistry, Project, Runtime};
use crysirror_yuris::{
    YST_ENGINE_ID, YST_PROJECT_CONFIG, YST_SYSTEM_SOURCE, YstConfig, yst_project_settings,
};
use serde_json::{Value, json};
use std::path::Path;

fn boot(root: &Path, save: &Path) -> Runtime {
    let (canvas, sound) = yst_project_settings(
        &std::fs::read(root.join(YST_PROJECT_CONFIG)).unwrap(),
        &std::fs::read(root.join(YST_SYSTEM_SOURCE)).unwrap(),
    )
    .unwrap()
    .unwrap();
    fn gather(root: &Path, relative: &str, out: &mut Vec<String>) {
        for p in std::fs::read_dir(root.join(relative)).unwrap() {
            let p = p.unwrap();
            let name = format!("{relative}/{}", p.file_name().into_string().unwrap());
            if p.file_type().unwrap().is_dir() {
                gather(root, &name, out);
            } else if p.file_type().unwrap().is_file()
                && name.to_ascii_lowercase().ends_with(".yst")
            {
                out.push(name);
            }
        }
    }
    let mut scripts = vec![];
    gather(root, "script", &mut scripts);
    scripts.sort();
    let p: Project = serde_json::from_value(
        json!({"schema":2,"name":"YU-RIS standalone sample","content_revision":"1",
        "assets":"game","canvas":if canvas == [0,0] { [1,1] } else { canvas },
        "clients":[{"name":"game","game":"yst-original",
        "adapter":YST_ENGINE_ID,"config":YstConfig{scripts,canvas,sound,compiled:None}}]}),
    )
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_yuris::register(&mut registry).unwrap();
    Runtime::with_asset_root(p, root, save, registry).unwrap()
}
fn add_cjk_test_font(rt: &mut Runtime) {
    let font = std::env::var_os("CRYSIRROR_YST_TEST_FONT")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            [
                "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
            ]
            .into_iter()
            .map(std::path::PathBuf::from)
            .find(|p| p.is_file())
        })
        .expect("set CRYSIRROR_YST_TEST_FONT to a local CJK font");
    rt.host
        .text
        .add_font("default", std::fs::read(font).unwrap())
        .unwrap();
}
fn state(rt: &Runtime) -> Value {
    rt.inspect()["sessions"][0]["native"].clone()
}
fn tick(rt: &mut Runtime, click: bool) {
    rt.tick(
        17,
        InputFrame {
            buttons_pressed: if click { buttons::ENTER } else { 0 },
            ..Default::default()
        },
    )
    .unwrap();
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_REFERENCE to the original sample_005 directory"]
fn official_standalone_scale_rotate_and_halt() {
    let root = std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YST_0276_REFERENCE").unwrap());
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&root, save.path());
    for _ in 0..500 {
        tick(&mut rt, false);
        if state(&rt)["waiting_for_input"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(state(&rt)["dialogue"], "拡大縮小のサンプルです。\n");
    tick(&mut rt, false);
    assert_eq!(state(&rt)["dialogue"], "拡大縮小のサンプルです。\n");
    tick(&mut rt, true);
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    assert_eq!(
        state(&rt)["dialogue"],
        "Ｓｉｎの値を使ってゆらゆら拡大縮小させてみます。\n"
    );
    tick(&mut rt, true);
    assert_eq!(state(&rt)["loops"], 1);
    assert!(rt.inspect()["engine"].to_string().contains("cg/cg.jpg"));
    for _ in 0..35 {
        tick(&mut rt, false);
    }
    assert_eq!(state(&rt)["loops"], 1);
    let mut observed_rotation = false;
    let mut observed_benchmark = false;
    for _ in 0..2200 {
        let s = state(&rt);
        if s["halted"] == true {
            break;
        }
        let dialogue = s["dialogue"].as_str().unwrap();
        observed_rotation |= dialogue.contains("通常の回転");
        observed_benchmark |= dialogue.contains("ミリ秒");
        tick(&mut rt, s["waiting_for_input"] == true);
    }
    let final_state = state(&rt);
    assert!(observed_rotation && observed_benchmark);
    assert_eq!(final_state["halted"], true, "{final_state}");
    assert_eq!(final_state["dialogue"], "ｍ（＿　＿）ｍ\n");
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_DRAG_REFERENCE to the original sample_006 directory"]
fn official_standalone_drag_obeys_source_alpha_and_release() {
    let root =
        std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YST_0276_DRAG_REFERENCE").unwrap());
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&root, save.path());
    let rect = |r: &Runtime| {
        r.inspect()["engine"]["layers"]["clients"]["1"]
            .as_object()
            .into_iter()
            .flat_map(|layers| layers.values())
            .find(|layer| layer["paint"]["asset"] == "cg/tip.png")
            .map(|layer| layer["rect"].clone())
    };
    let sample = |rt: &mut Runtime, [x, y]: [i32; 2], held: bool, pressed: bool| {
        rt.tick(
            17,
            InputFrame {
                pointer_x: x,
                pointer_y: y,
                buttons_down: if held { buttons::MOUSE_LEFT } else { 0 },
                buttons_pressed: if pressed { buttons::MOUSE_LEFT } else { 0 },
            },
        )
        .unwrap();
    };
    for _ in 0..400 {
        sample(&mut rt, [0, 0], false, false);
        if rect(&rt).is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(rect(&rt), Some(json!([0., 0., 240., 180.])));
    // Top-left is transparent in the original image. Moving onto an opaque
    // texel without pressing again must not start the drag.
    sample(&mut rt, [0, 0], true, true);
    for _ in 0..400 {
        sample(&mut rt, [0, 0], true, false);
        if state(&rt)["coverage_pending"] == false {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(state(&rt)["coverage_pending"], false);
    sample(&mut rt, [50, 50], true, false);
    assert_eq!(rect(&rt), Some(json!([0., 0., 240., 180.])));
    sample(&mut rt, [50, 50], false, false);
    sample(&mut rt, [50, 50], true, true);
    sample(&mut rt, [90, 80], true, false);
    assert_eq!(rect(&rt), Some(json!([40., 30., 240., 180.])));
    sample(&mut rt, [90, 80], false, false);
    sample(&mut rt, [100, 100], false, false);
    assert_eq!(rect(&rt), Some(json!([40., 30., 240., 180.])));
}

fn bundle() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YST_0276_BUNDLE").unwrap())
}

fn until(rt: &mut Runtime, predicate: impl Fn(&Runtime) -> bool) {
    for _ in 0..400 {
        if predicate(rt) {
            return;
        }
        tick(rt, false);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("unexpected YST state: {}", state(rt));
}

fn click(rt: &mut Runtime, [x, y]: [i32; 2]) {
    rt.tick(
        17,
        InputFrame {
            pointer_x: x,
            pointer_y: y,
            buttons_down: buttons::MOUSE_LEFT,
            buttons_pressed: buttons::MOUSE_LEFT,
            ..Default::default()
        },
    )
    .unwrap();
    rt.tick(
        17,
        InputFrame {
            pointer_x: x,
            pointer_y: y,
            ..Default::default()
        },
    )
    .unwrap();
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_original_menu_codes_reach_original_modal_actions() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_002"), save.path());
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    let intro = state(&rt)["dialogue"].as_str().unwrap().to_owned();
    assert!(intro.contains("簡易ＡＤＶスクリプトサンプル"));
    let engine = rt.inspect()["engine"].to_string();
    assert!(engine.contains("階層テスト") && engine.contains("バージョン情報"));
    click(&mut rt, [240, 12]);
    click(&mut rt, [240, 35]);
    until(&mut rt, |r| {
        r.inspect()["engine"]["ui"]["dialogs"]
            .to_string()
            .contains("YU-RIS サンプル２")
    });
    tick(&mut rt, true);
    until(&mut rt, |r| {
        !r.inspect()["engine"]["ui"]["dialogs"]
            .to_string()
            .contains("YU-RIS サンプル２")
    });
    assert_eq!(state(&rt)["dialogue"], intro);
    click(&mut rt, [40, 12]);
    click(&mut rt, [40, 35]);
    until(&mut rt, |r| {
        r.inspect()["engine"]["ui"]["dialogs"]
            .to_string()
            .contains("宜しいですか")
    });
    // The authored yes branch terminates the application from its task.
    tick(&mut rt, true);
    until(&mut rt, |r| state(r)["halted"] == true);
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_text_analysis_task_updates_counter_icon_and_completes() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_007"), save.path());
    // The desktop host loads this fallback before ticking. A bare Runtime
    // test must provide the same font service when exercising TEXTINFO.
    add_cjk_test_font(&mut rt);
    let layers = |r: &Runtime| r.inspect()["engine"]["layers"]["clients"]["1"].clone();
    let visible_icon = |r: &Runtime| {
        layers(r)
            .as_object()
            .into_iter()
            .flat_map(|l| l.values())
            .find(|l| {
                l["opacity"] == 255
                    && l["paint"]["asset"]
                        .as_str()
                        .is_some_and(|p| p.starts_with("cg/icon"))
            })
            .map(|l| l["paint"]["asset"].as_str().unwrap().to_owned())
    };
    until(&mut rt, |r| {
        state(r)["waiting_for_input"] == true && visible_icon(r).is_some()
    });
    let first = state(&rt)["dialogue"]
        .as_str()
        .unwrap()
        .trim_end()
        .to_owned();
    assert_eq!(first, "ユーリスの世界へようこそ。");
    assert!(layers(&rt).to_string().contains(&format!(
        "今処理しているテキストは{}文字です。",
        first.chars().count()
    )));
    let icon = visible_icon(&rt).unwrap();
    for _ in 0..18 {
        tick(&mut rt, false);
    }
    assert_ne!(visible_icon(&rt), Some(icon));
    assert!(state(&rt)["dialogue"].as_str().unwrap().contains(&first));
    tick(&mut rt, true); // あいうえお
    tick(&mut rt, false);
    until(&mut rt, |r| {
        layers(r)
            .to_string()
            .contains("今処理しているテキストは5文字です。")
    });
    for _ in 0..8 {
        if state(&rt)["halted"] == true {
            break;
        }
        tick(&mut rt, true);
        tick(&mut rt, false);
    }
    assert_eq!(state(&rt)["halted"], true, "{}", state(&rt));
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_right_click_restores_original_script_position() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_004"), save.path());
    let background = |r: &Runtime| {
        r.inspect()["engine"]["layers"]["clients"]["1"]["1"]["paint"]["asset"]
            .as_str()
            .map(str::to_owned)
    };
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    assert_eq!(background(&rt).as_deref(), Some("cg/back2.jpg"));
    let intro = state(&rt)["dialogue"].as_str().unwrap().to_owned();
    assert!(intro.contains("セーブロード"));
    for _ in 0..150 {
        let waiting = state(&rt)["waiting_for_input"] == true;
        if waiting && background(&rt).as_deref() == Some("cg/back3.jpg") {
            break;
        }
        tick(&mut rt, waiting);
    }
    assert_eq!(background(&rt).as_deref(), Some("cg/back3.jpg"));
    assert!(
        state(&rt)["dialogue"]
            .as_str()
            .unwrap()
            .contains("あいうえお")
    );

    // Use real right-button input, not script state mutation or a host save API.
    for frame in 0..4 {
        rt.tick(
            17,
            InputFrame {
                buttons_down: buttons::MOUSE_RIGHT,
                buttons_pressed: if frame == 0 { buttons::MOUSE_RIGHT } else { 0 },
                ..Default::default()
            },
        )
        .unwrap();
    }
    tick(&mut rt, false); // release the button
    until(&mut rt, |r| {
        state(r)["waiting_for_input"] == true && background(r).as_deref() == Some("cg/back2.jpg")
    });
    assert_eq!(state(&rt)["dialogue"], intro);

    let mut third = false;
    for _ in 0..220 {
        let s = state(&rt);
        if s["halted"] == true {
            break;
        }
        third |= background(&rt).as_deref() == Some("cg/back4.jpg");
        tick(&mut rt, s["waiting_for_input"] == true);
    }
    assert!(third, "the third original background never appeared");
    assert_eq!(state(&rt)["halted"], true, "{}", state(&rt));
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_maze_obeys_transparent_pixels_and_authored_probe_offsets() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_008"), save.path());
    let layer = |r: &Runtime, id: &str| r.inspect()["engine"]["layers"]["clients"]["1"][id].clone();
    let pointer = |r: &mut Runtime, [x, y]: [i32; 2], frames: usize| {
        for _ in 0..frames {
            r.tick(
                17,
                InputFrame {
                    pointer_x: x,
                    pointer_y: y,
                    ..Default::default()
                },
            )
            .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    until(&mut rt, |r| layer(r, "10")["opacity"] == 255);
    assert_eq!(layer(&rt, "5")["blend"], "multiply");
    pointer(&mut rt, [10, 10], 25); // transparent corner, inside the start sprite's rect
    assert_eq!(layer(&rt, "10")["opacity"], 255);
    assert_eq!(layer(&rt, "50")["opacity"], 0);
    pointer(&mut rt, [30, 30], 25); // visible cyan start pixels, on the black path
    assert_eq!(layer(&rt, "10")["opacity"], 0);
    assert_eq!(layer(&rt, "20")["opacity"], 255);
    assert_eq!(layer(&rt, "50")["rect"], json!([30., 30., 7., 7.]));
    pointer(&mut rt, [40, 81], 3); // center is safe, bottom-row probes overlap white
    let mut shake = false;
    let mut reset = false;
    for _ in 0..100 {
        shake |= layer(&rt, "5")["rect"] == json!([20., 20., 800., 600.]);
        if layer(&rt, "10")["opacity"] == 255 {
            reset = true;
            break;
        }
        tick(&mut rt, false);
    }
    assert!(shake && reset);
    assert_eq!(layer(&rt, "20")["opacity"], 0);
    pointer(&mut rt, [30, 30], 20);
    // Center and most other probes hit transparent pixels; only +(6, 0)
    // is opaque in the original goal. All probes are on nonwhite stage pixels.
    pointer(&mut rt, [461, 337], 25);
    let mut win_shake = false;
    for _ in 0..100 {
        win_shake |= layer(&rt, "5")["rect"] == json!([5., 0., 800., 600.]);
        if state(&rt)["halted"] == true {
            break;
        }
        pointer(&mut rt, [461, 337], 1);
    }
    assert!(win_shake);
    assert_eq!(state(&rt)["halted"], true, "{}", state(&rt));
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_tutorial_uses_original_click_breaks_layers_and_fades() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_001"), save.path());
    let layer = |r: &Runtime, id: &str| r.inspect()["engine"]["layers"]["clients"]["1"][id].clone();
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    assert_eq!(state(&rt)["dialogue"], "ユーリスの世界へようこそ。\n");
    tick(&mut rt, true);
    assert_eq!(
        state(&rt)["dialogue"],
        "ユーリスの簡単な機能説明を行います。"
    );
    tick(&mut rt, false);
    assert_eq!(state(&rt)["waiting_for_input"], true);
    tick(&mut rt, true);
    let line = state(&rt)["dialogue"].as_str().unwrap().to_owned();
    assert!(line.contains("行います。スクリプトファイル sample.yst"));
    tick(&mut rt, true);
    assert_eq!(layer(&rt, "10")["paint"]["asset"], "cg/back.jpg");
    tick(&mut rt, true);
    assert_eq!(layer(&rt, "50")["paint"]["asset"], "cg/frame.png");
    tick(&mut rt, true);
    assert_eq!(layer(&rt, "10")["rect"][0], 150.);
    assert_eq!(layer(&rt, "10")["rect"][1], 50.);
    tick(&mut rt, true);
    assert_eq!(layer(&rt, "10")["rect"][0], 0.);
    tick(&mut rt, true);
    assert_eq!(layer(&rt, "20")["paint"]["asset"], "cg/back3.jpg");
    tick(&mut rt, true);
    assert_eq!(layer(&rt, "20")["opacity"], 95);
    tick(&mut rt, true);
    assert!(layer(&rt, "20").is_null());
    tick(&mut rt, true);
    let moved = layer(&rt, "10")["rect"][0].as_f64().unwrap();
    assert!(moved < 0.);
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    assert_eq!(layer(&rt, "10")["rect"][0], -200.);
    tick(&mut rt, true);
    let mut fades_to_zero = false;
    for _ in 0..220 {
        fades_to_zero |= layer(&rt, "10")["opacity"] == 0;
        if state(&rt)["waiting_for_input"] == true {
            break;
        }
        tick(&mut rt, false);
    }
    assert!(fades_to_zero);
    assert_eq!(layer(&rt, "10")["opacity"], 255);
    assert!(
        state(&rt)["dialogue"]
            .as_str()
            .unwrap()
            .contains("不透明度")
    );
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_tutorial_uses_original_independent_rule_transitions() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_001"), save.path());
    add_cjk_test_font(&mut rt);
    let layer = |r: &Runtime, id: &str| r.inspect()["engine"]["layers"]["clients"]["1"][id].clone();
    let phase = |r: &Runtime, id: &str| {
        layer(r, id)["filter"]["mask"]["coverage"]["progress"]
            .as_f64()
            .unwrap_or(-1.)
    };
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    for _ in 0..1000 {
        let native = state(&rt);
        if native["dialogue"]
            .as_str()
            .unwrap()
            .contains("例を挙げてみます")
        {
            break;
        }
        tick(&mut rt, native["waiting_for_input"] == true);
    }
    assert!(
        state(&rt)["dialogue"]
            .as_str()
            .unwrap()
            .contains("例を挙げてみます")
    );
    assert_eq!(
        layer(&rt, "11")["filter"]["mask"]["asset"],
        "cg/ysr_002.png"
    );
    assert_eq!(layer(&rt, "101")["visible"], false);
    assert_eq!(layer(&rt, "10")["opacity"], 255);
    assert_eq!(phase(&rt, "11"), 1.);
    tick(&mut rt, true);
    for _ in 0..25 {
        tick(&mut rt, false);
    }
    let middle = phase(&rt, "11");
    assert!(middle > 0. && middle < 1., "{middle}");
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    assert_eq!(phase(&rt, "11"), 0.);
    assert!(state(&rt)["dialogue"].as_str().unwrap().contains("従来の"));

    for _ in 0..3 {
        tick(&mut rt, true);
    }
    assert_eq!(
        layer(&rt, "11")["filter"]["mask"]["asset"],
        "cg/ysr_004r.png"
    );
    let mut peak = 0_f64;
    for _ in 0..160 {
        peak = peak.max(phase(&rt, "11"));
        if state(&rt)["waiting_for_input"] == true {
            break;
        }
        tick(&mut rt, false);
    }
    assert!(
        (0.55..0.65).contains(&peak),
        "original cosine phase peaked at {peak}"
    );
    assert_eq!(phase(&rt, "11"), 0.);
    assert!(
        state(&rt)["dialogue"]
            .as_str()
            .unwrap()
            .contains("このような演出")
    );

    tick(&mut rt, true);
    assert_eq!(
        layer(&rt, "12")["filter"]["mask"]["asset"],
        "cg/ysr_004r.png"
    );
    assert_eq!(
        layer(&rt, "13")["filter"]["mask"]["asset"],
        "cg/ysr_003.png"
    );
    let mut concurrent = false;
    for _ in 0..170 {
        concurrent |= ["11", "12", "13"]
            .into_iter()
            .filter(|id| {
                let t = phase(&rt, id);
                t > 0. && t < 1.
            })
            .count()
            > 1;
        if state(&rt)["waiting_for_input"] == true {
            break;
        }
        tick(&mut rt, false);
    }
    assert!(
        concurrent,
        "the tutorial must update multiple native masks in one tick"
    );
    assert!(
        state(&rt)["dialogue"]
            .as_str()
            .unwrap()
            .contains("トランジション中に別のトランジション")
    );
    assert_eq!(phase(&rt, "13"), 1.);
    tick(&mut rt, true);
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    assert!(
        state(&rt)["dialogue"]
            .as_str()
            .unwrap()
            .contains("画像加工機能")
    );
    assert_eq!(layer(&rt, "10")["paint"]["asset"], "cg/back.jpg");
    assert_eq!(layer(&rt, "10")["rect"], layer(&rt, "5")["rect"]);
    assert_eq!(layer(&rt, "10")["opacity"], layer(&rt, "5")["opacity"]);
    for id in ["11", "12", "13", "101", "102", "103"] {
        assert!(layer(&rt, id).is_null());
    }
    let mut generations = std::collections::BTreeSet::new();
    for caption in [
        "彩度をさげました",
        "彩度をあげました",
        "明度を赤",
        "明るさを１９２",
        "明るさを８０",
        "ネガポジ反転",
        "２階調化",
        "モザイク",
        "拡散",
        "ぼかし",
        "水平反転",
        "垂直反転",
    ] {
        tick(&mut rt, true);
        until(&mut rt, |r| state(r)["waiting_for_input"] == true);
        assert!(
            state(&rt)["dialogue"].as_str().unwrap().contains(caption),
            "{}",
            state(&rt)
        );
        let generated = layer(&rt, "10");
        let asset = generated["paint"]["asset"].as_str().unwrap();
        assert!(asset.starts_with("__image_resource/"), "{generated}");
        assert!(generations.insert(asset.to_owned()), "{asset}");
        assert_eq!(layer(&rt, "5")["paint"]["asset"], "cg/back.jpg");
        assert_eq!(generated["rect"], layer(&rt, "5")["rect"]);
        let leases = &rt.inspect()["published_images"];
        assert_eq!(leases["resources"], 1);
        assert_eq!(leases["retired"], 0);
    }
    let advance = |r: &mut Runtime, expected: &str| {
        tick(r, true);
        until(r, |r| state(r)["waiting_for_input"] == true);
        assert!(
            state(r)["dialogue"].as_str().unwrap().contains(expected),
            "{}",
            state(r)
        );
    };
    advance(&mut rt, "拡大縮小");
    assert_eq!(layer(&rt, "10")["paint"]["asset"], "cg/back.jpg");
    assert_eq!(layer(&rt, "10")["rect"], json!([0., 0., 1440., 720.]));
    assert_eq!(rt.inspect()["published_images"]["resources"], 0);
    advance(&mut rt, "回転");
    assert_eq!(layer(&rt, "10")["rect"], json!([0., 0., 960., 480.]));
    assert_eq!(layer(&rt, "5")["opacity"], 0);
    let angle = layer(&rt, "10")["transform"]["rotate"].as_f64().unwrap();
    assert!((angle.to_degrees() - 20.).abs() < 0.001);
    advance(&mut rt, "レイヤーを消去しました");
    for id in ["5", "10", "50", "51"] {
        assert!(layer(&rt, id).is_null());
    }
    advance(&mut rt, "テキスト系命令");
    advance(&mut rt, "テキスト表示位置を変更");
    let text = layer(&rt, "250");
    assert_eq!(text["rect"][0], 20.);
    assert_eq!(text["rect"][1], 20.);
    advance(&mut rt, "文字の色を変更しました。");
    assert_eq!(state(&rt)["dialogue"], "文字の色を変更しました。\n");
    let mut last_x = 19.;
    for (id, content, color) in [
        ("250", "文字", [255, 255, 68, 255]),
        ("32000001", "の", [255, 255, 255, 255]),
        ("32000002", "色", [255, 34, 0, 255]),
        ("32000003", "を", [255, 255, 255, 255]),
        ("32000004", "変更", [85, 153, 255, 255]),
        ("32000005", "しました。\n", [255, 255, 255, 255]),
    ] {
        let r = layer(&rt, id);
        assert_eq!(r["paint"]["text"], content);
        assert_eq!(r["paint"]["color"], json!(color));
        assert_eq!(r["paint"]["size"], 24);
        assert_eq!(r["rect"][1], 20.);
        let x = r["rect"][0].as_f64().unwrap();
        assert!(last_x < x, "same-line runs overlap or were reordered");
        last_x = x;
    }
    tick(&mut rt, true);
    assert_eq!(state(&rt)["text_revealing"], true);
    assert_eq!(state(&rt)["dialogue"], "文");
    for _ in 0..4 {
        tick(&mut rt, false);
        assert_eq!(state(&rt)["dialogue"], "文");
    }
    tick(&mut rt, false);
    assert_eq!(state(&rt)["dialogue"], "文字");
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    assert_eq!(state(&rt)["dialogue"], "文字の表示速度を変更しました。\n");
    assert_eq!(
        layer(&rt, "250")["paint"]["color"],
        json!([255, 255, 255, 255])
    );
    for id in ["32000001", "32000002", "32000003", "32000004", "32000005"] {
        assert!(layer(&rt, id).is_null());
    }
    for _ in 0..130 {
        if state(&rt)["dialogue"]
            .as_str()
            .unwrap()
            .contains("今日の日付は")
        {
            break;
        }
        let waiting = state(&rt)["waiting_for_input"] == true;
        tick(&mut rt, waiting);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let now = state(&rt);
    let text = now["dialogue"].as_str().unwrap();
    let date = text.rsplit_once("今日の日付は").unwrap().1;
    let (month, day) = date.split_once('月').unwrap();
    let day = day.split_once('日').unwrap().0;
    assert!((1..=12).contains(&month.parse::<u8>().unwrap()));
    assert!((1..=31).contains(&day.parse::<u8>().unwrap()));
    advance(&mut rt, "時間は");
    let now = state(&rt);
    let text = now["dialogue"]
        .as_str()
        .unwrap()
        .rsplit_once("時間は")
        .unwrap()
        .1;
    let (hour, rest) = text.split_once('時').unwrap();
    let (minute, rest) = rest.split_once('分').unwrap();
    let (second, _) = rest.split_once('秒').unwrap();
    assert!(hour.parse::<u8>().unwrap() < 24);
    assert!(minute.parse::<u8>().unwrap() < 60);
    assert!(second.parse::<u8>().unwrap() < 61);
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_shooter_starts_moves_and_fires_from_keyboard() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_003"), save.path());
    let frame = |r: &mut Runtime, down, pressed| {
        let f = InputFrame {
            buttons_down: down,
            buttons_pressed: pressed,
            ..Default::default()
        };
        r.host
            .publish_input_sources(crysirror_core::service::InputSourcesFrame {
                keyboard_pointer: f,
                ..Default::default()
            })
            .unwrap();
        r.tick(17, f).unwrap();
    };
    let layer = |r: &Runtime, id: &str| r.inspect()["engine"]["layers"]["clients"]["1"][id].clone();
    let x = |r: &Runtime, id: &str| layer(r, id)["rect"][0].as_f64().unwrap();
    let y = |r: &Runtime, id: &str| layer(r, id)["rect"][1].as_f64().unwrap();

    for _ in 0..400 {
        frame(&mut rt, 0, 0);
        if layer(&rt, "11001")["visible"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(layer(&rt, "11001")["paint"]["asset"], "cg/title.jpg");
    let mut visible = false;
    let mut hidden = false;
    for _ in 0..40 {
        frame(&mut rt, 0, 0);
        visible |= layer(&rt, "11002")["visible"] == true;
        hidden |= layer(&rt, "11002")["visible"] == false;
    }
    assert!(visible && hidden);
    assert_eq!(layer(&rt, "11001")["visible"], true);
    assert_eq!(layer(&rt, "50001")["visible"], false);

    // One real key edge, no script-state changes or forced play label.
    frame(&mut rt, buttons::ENTER, buttons::ENTER);
    for _ in 0..120 {
        frame(&mut rt, 0, 0);
        if layer(&rt, "50001")["visible"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(layer(&rt, "11001").is_null());
    assert_eq!(layer(&rt, "50001")["paint"]["asset"], "cg/player.png");
    assert_eq!([x(&rt, "50001"), y(&rt, "50001")], [80., 220.]);
    assert_eq!(layer(&rt, "10001")["paint"]["asset"], "cg/bg.jpg");
    let scrolling = x(&rt, "10001");

    frame(
        &mut rt,
        buttons::RIGHT | buttons::UP,
        buttons::RIGHT | buttons::UP,
    );
    for _ in 0..13 {
        frame(&mut rt, buttons::RIGHT | buttons::UP, 0);
    }
    frame(&mut rt, 0, 0);
    assert!(x(&rt, "50001") > 110. && y(&rt, "50001") < 200.);
    assert!(x(&rt, "10001") < scrolling);
    assert_eq!(layer(&rt, "20020")["paint"]["asset"], "cg/num_10.jpg");

    frame(&mut rt, buttons::KEY_Z, buttons::KEY_Z);
    let mut shot = None;
    for _ in 0..12 {
        frame(&mut rt, 0, 0);
        if layer(&rt, "100001")["visible"] == true {
            shot = Some(x(&rt, "100001"));
            break;
        }
    }
    let first = shot.expect("original shot sprite never appeared");
    assert_eq!(layer(&rt, "100001")["paint"]["asset"], "cg/player_tama.jpg");
    assert_eq!(layer(&rt, "100001")["blend"], "screen");
    assert_eq!(layer(&rt, "100002")["visible"], false);
    for _ in 0..6 {
        frame(&mut rt, 0, 0);
    }
    assert!(x(&rt, "100001") > first);
    assert_eq!(layer(&rt, "100002")["visible"], false);

    // Steer into an original enemy by following its visible position.
    // This does not depend on the operating system's random seed.
    let mut saw_enemy = false;
    for _ in 0..1800 {
        if layer(&rt, "200000")["visible"] == true {
            break;
        }
        let target = (60001..=60010)
            .map(|id| layer(&rt, &id.to_string()))
            .filter(|l| l["visible"] == true)
            .filter_map(|l| Some((l["rect"][0].as_f64()?, l["rect"][1].as_f64()?)))
            .filter(|(ex, _)| *ex >= 0.)
            .min_by(|(ax, _), (bx, _)| ax.total_cmp(bx));
        let mut movement = 0;
        if let Some((ex, ey)) = target {
            saw_enemy = true;
            let px = x(&rt, "50001");
            let py = y(&rt, "50001");
            if ey > py + 6. {
                movement |= buttons::DOWN;
            } else if ey < py - 6. {
                movement |= buttons::UP;
            }
            if ex < px - 10. {
                movement |= buttons::LEFT;
            } else if ex < px + 96. && ex > px + 12. {
                movement |= buttons::RIGHT;
            }
        }
        frame(&mut rt, movement, 0);
        if !saw_enemy {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    assert!(saw_enemy, "original spawn did not show an enemy");
    let game_over = layer(&rt, "200000");
    assert_eq!(
        game_over["visible"], true,
        "stock collision never ended play"
    );
    assert_eq!(game_over["paint"]["asset"], "cg/gameover.jpg");
    assert_eq!(game_over["rect"][1], 200.);
    for _ in 0..4 {
        frame(&mut rt, 0, 0);
    }

    frame(&mut rt, buttons::ENTER, buttons::ENTER);
    for _ in 0..120 {
        frame(&mut rt, 0, 0);
        if layer(&rt, "11001")["visible"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(layer(&rt, "11001")["visible"], true);
    assert!(layer(&rt, "200000").is_null());
    assert!(layer(&rt, "10001").is_null());
    for id in (60001..=60010).chain(100001..=100020).chain(110001..=110100) {
        assert_eq!(
            layer(&rt, &id.to_string())["visible"], false,
            "stale sprite {id}"
        );
    }

    frame(&mut rt, buttons::ENTER, buttons::ENTER);
    for _ in 0..120 {
        frame(&mut rt, 0, 0);
        if layer(&rt, "50001")["visible"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(layer(&rt, "50001")["visible"], true);
    assert_eq!([x(&rt, "50001"), y(&rt, "50001")], [80., 220.]);
    assert!(layer(&rt, "200000").is_null());
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_adv_runs_declared_style_and_image_fade_macros() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_002"), save.path());
    add_cjk_test_font(&mut rt);
    let layers = |r: &Runtime| r.inspect()["engine"]["layers"]["clients"]["1"].clone();
    let find = |r: &Runtime, prefix: &str| {
        layers(r)
            .as_object()
            .unwrap()
            .values()
            .find(|l| {
                l["paint"]["text"]
                    .as_str()
                    .is_some_and(|s| s.starts_with(prefix))
            })
            .cloned()
    };
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    let title = find(&rt, "簡易ＡＤＶ").unwrap();
    tick(&mut rt, true);
    let original = find(&rt, "簡易ＡＤＶ").unwrap();
    let note = find(&rt, "※スクリプト").unwrap();
    assert_eq!(title["paint"], original["paint"]);
    assert_eq!(note["paint"]["size"], 16.);
    assert_eq!(note["paint"]["color"], json!([153, 187, 255, 255]));
    assert!(note["rect"][1].as_f64() > original["rect"][1].as_f64());
    tick(&mut rt, true);
    assert!(find(&rt, "※スクリプト").is_none());
    let plain = find(&rt, "ＡＤＶスクリプト").unwrap();
    assert_eq!(plain["paint"]["size"], 24.);
    assert_eq!(plain["paint"]["color"], json!([255, 255, 255, 255]));

    let mut first = false;
    let mut second = false;
    let mut fade = false;
    for _ in 0..300 {
        let snapshot = layers(&rt);
        let visible = snapshot
            .as_object()
            .unwrap()
            .values()
            .filter(|l| l["visible"] == true)
            .map(|l| {
                (
                    l["paint"]["asset"].as_str().unwrap_or(""),
                    l["opacity"].as_i64().unwrap_or(0),
                )
            })
            .collect::<Vec<_>>();
        first |= visible.iter().any(|l| l.0 == "cg/test1.jpg" && l.1 == 255);
        second |= visible.iter().any(|l| l.0 == "cg/test2.jpg" && l.1 == 255);
        fade |= visible
            .iter()
            .any(|l| l.0 == "cg/test1.jpg" && l.1 > 0 && l.1 < 255)
            && visible.iter().any(|l| l.0 == "cg/test2.jpg" && l.1 == 255);
        if state(&rt)["dialogue"]
            .as_str()
            .unwrap()
            .contains("かきくけこ")
        {
            break;
        }
        let waiting = state(&rt)["waiting_for_input"] == true;
        tick(&mut rt, waiting);
    }
    assert!(first && second && fade, "actual stock CG fade not observed");
    assert_eq!(state(&rt)["dialogue"], "かきくけこ\n");
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_adv_selects_original_park_branch_and_completes() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_002"), save.path());
    add_cjk_test_font(&mut rt);
    let layer = |r: &Runtime, id: &str| r.inspect()["engine"]["layers"]["clients"]["1"][id].clone();
    until(&mut rt, |r| state(r)["waiting_for_input"] == true);
    for _ in 0..850 {
        if layer(&rt, "303")["paint"]["text"] == "ゲームセンター" {
            break;
        }
        let waiting = state(&rt)["waiting_for_input"] == true;
        tick(&mut rt, waiting);
    }
    assert_eq!(layer(&rt, "301")["paint"]["text"], "図書館");
    assert_eq!(layer(&rt, "302")["paint"]["text"], "公園");
    assert_eq!(layer(&rt, "303")["paint"]["text"], "ゲームセンター");
    assert_eq!(layer(&rt, "402")["opacity"], 0);
    rt.tick(
        17,
        InputFrame {
            pointer_x: 64,
            pointer_y: 386,
            ..Default::default()
        },
    )
    .unwrap();
    rt.tick(
        17,
        InputFrame {
            pointer_x: 64,
            pointer_y: 386,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(layer(&rt, "401")["opacity"], 0);
    assert_eq!(layer(&rt, "402")["opacity"], 255);
    assert_eq!(layer(&rt, "403")["opacity"], 0);
    rt.tick(
        17,
        InputFrame {
            pointer_x: 64,
            pointer_y: 386,
            buttons_pressed: buttons::MOUSE_LEFT,
            buttons_down: buttons::MOUSE_LEFT,
        },
    )
    .unwrap();
    until(&mut rt, |r| state(r)["dialogue"] == "公園へ行きました。\n");
    assert!(layer(&rt, "302").is_null() && layer(&rt, "402").is_null());
    tick(&mut rt, true); // the original branch joins the post-choice tutorial
    for (caption, horizontal, vertical, max) in [
        ("横揺れ。", true, false, 80),
        ("縦揺れ。", false, true, 80),
        ("縦横揺れ。", true, true, 80),
        ("揺れ時間指定。", true, false, 210),
    ] {
        assert_eq!(state(&rt)["dialogue"].as_str().unwrap().trim_end(), caption);
        tick(&mut rt, true);
        let mut changed = [false; 2];
        let mut moved_ticks = 0;
        for _ in 0..max {
            if state(&rt)["waiting_for_input"] == true {
                break;
            }
            let position = layer(&rt, "102")["rect"].clone();
            for axis in 0..2 {
                changed[axis] |= position[axis].as_f64().unwrap() != 0.;
            }
            moved_ticks += 1;
            tick(&mut rt, false);
        }
        assert_eq!(changed, [horizontal, vertical]);
        assert_eq!(state(&rt)["waiting_for_input"], true);
        assert!(
            (max - 38..max).contains(&moved_ticks),
            "{caption}: {moved_ticks}"
        );
        assert_eq!(layer(&rt, "102")["rect"][0], 0.);
        assert_eq!(layer(&rt, "102")["rect"][1], 0.);
    }
    assert_eq!(
        state(&rt)["dialogue"],
        "簡易サンプルを終わります。
"
    );
    tick(&mut rt, true);
    assert_eq!(state(&rt)["halted"], true);
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_standalone_tutorial_persists_counter_and_finishes_original_input_route() {
    let save = tempfile::tempdir().unwrap();
    let project = bundle().join("sample_001");
    let layer =
        |rt: &Runtime, id: &str| rt.inspect()["engine"]["layers"]["clients"]["1"][id].clone();
    let input = |rt: &mut Runtime, point: [i32; 2], button| {
        rt.tick(
            17,
            InputFrame {
                pointer_x: point[0],
                pointer_y: point[1],
                buttons_down: button,
                buttons_pressed: button,
                ..Default::default()
            },
        )
        .unwrap();
    };
    let until_auto_advance = |rt: &mut Runtime, predicate: &dyn Fn(&Runtime) -> bool| {
        for _ in 0..3000 {
            if predicate(rt) {
                return;
            }
            let s = state(rt);
            tick(rt, s["waiting_for_input"] == true);
            if s["line"].as_u64().unwrap_or(0) >= 790 {
                // The owner-controlled host civil/save and pixel workers
                // run independently of deterministic game time.
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        panic!("unexpected stock tutorial state: {}", state(rt));
    };
    let dialogue =
        |rt: &Runtime, needle: &str| state(rt)["dialogue"].as_str().unwrap().contains(needle);
    for (expected, first) in [("今回初めての起動です", true), ("2回目の起動です", false)]
    {
        let mut rt = boot(&project, save.path());
        add_cjk_test_font(&mut rt);
        until_auto_advance(&mut rt, &|r| dialogue(r, expected));
        assert!(dialogue(&rt, "不明"), "{}", state(&rt));
        until_auto_advance(&mut rt, &|r| dialogue(r, "Ｚ"));
        for _ in 0..5 {
            tick(&mut rt, false);
        }
        assert!(dialogue(&rt, "Ｚ"));
        assert_eq!(
            state(&rt)["line"],
            873,
            "original keyboard loop must remain active without Z"
        );
        assert!(layer(&rt, "21").is_null());
        if !first {
            continue;
        }
        input(&mut rt, [1, 60], buttons::KEY_Z);
        until_auto_advance(&mut rt, &|r| layer(r, "21")["opacity"] == 255);
        assert_eq!(layer(&rt, "11")["opacity"], 255);
        input(&mut rt, [1, 60], buttons::MOUSE_LEFT);
        for _ in 0..5 {
            input(&mut rt, [1, 60], 0);
        }
        assert_eq!(layer(&rt, "11")["opacity"], 255);
        for _ in 0..10 {
            input(&mut rt, [88, 60], 0);
            if layer(&rt, "12")["opacity"] == 255 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(layer(&rt, "12")["opacity"], 255);
        assert_eq!(layer(&rt, "22")["opacity"], 255);
        input(&mut rt, [88, 60], buttons::MOUSE_LEFT);
        until_auto_advance(&mut rt, &|r| dialogue(r, "簡易サンプルを終わります"));
        for id in ["11", "12", "13", "21", "22"] {
            assert!(layer(&rt, id).is_null());
        }
        tick(&mut rt, true);
        assert_eq!(state(&rt)["halted"], true);
    }
}

#[test]
#[ignore = "set CRYSIRROR_YST_0276_BUNDLE to the original 11-demo directory"]
fn official_monitor_profile_requires_a_real_native_window() {
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&bundle().join("sample_010"), save.path());
    assert!(rt.native_monitor_boot_requested());
    assert_eq!(rt.project.canvas, [1, 1]);
    for _ in 0..300 {
        match rt.tick(16, InputFrame::default()) {
            Ok(()) => std::thread::sleep(std::time::Duration::from_millis(1)),
            Err(error) => {
                assert!(
                    format!("{error:#}").contains("native single-client monitor-sized game window"),
                    "{error:#}"
                );
                assert_eq!(
                    rt.project.canvas,
                    [1, 1],
                    "missing host must not admit a guessed canvas"
                );
                return;
            }
        }
    }
    panic!("original 010 did not reach its native window capability check");
}

#[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
#[test]
#[ignore = "requires stock YST sample_009/sample_011 and an offscreen Ruffle renderer"]
fn official_flash_routes_run_with_author_supplied_companions() {
    use crysirror_core::state::ClientId;
    const SURFACE: &str = "__surface/4054122496";
    for (demo, sound) in [
        ("sample_009", None),
        ("sample_011", Some(include_bytes!("../../crysirror-video/tests/fixtures/flv1_mp3.flv").as_slice())),
        ("sample_011", Some(include_bytes!("../../crysirror-video/tests/fixtures/flv1_aac.flv").as_slice())),
    ] {
        let src = bundle().join(demo);
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for path in ["config", "script", "cg", "swf"] {
            std::fs::create_dir(root.join(path)).unwrap();
        }
        for file in [YST_PROJECT_CONFIG, YST_SYSTEM_SOURCE, "cg/bg_030.jpg"] {
            std::fs::copy(src.join(file), root.join(file)).unwrap();
        }
        if let Some(sound) = sound {
            let file = "swf/○○○.flv.swf";
            std::fs::copy(src.join(file), root.join(file)).unwrap();
            assert!(!src.join("swf/○○○.flv").exists(),
                "this test expects the stock archive without a companion");
            {
                // An FLV elsewhere in the asset root does not count as the
                // wrapper's companion, even if it has exactly the same name.
                std::fs::write(root.join("○○○.flv"), sound).unwrap();
                let save = tempfile::tempdir().unwrap();
                let mut missing = boot(root, save.path());
                let mut error = None;
                for _ in 0..300 {
                    if let Err(e) = missing.tick(17, InputFrame::default()) {
                        error = Some(format!("{e:#}"));
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                assert!(error.is_some_and(|e| e.contains("Flash needs companion swf/○○○.flv")));
            }
            // Same user-supplied asset slot explicitly described by sample 011.
            std::fs::write(root.join("swf/○○○.flv"), sound).unwrap();
        } else {
            // Same user-supplied asset slot explicitly described by sample 009.
            std::fs::write(root.join("swf/○○○.swf"), authored_stop_movie()).unwrap();
        }
        let save = tempfile::tempdir().unwrap();
        let mut rt = boot(root, save.path());
        add_cjk_test_font(&mut rt);
        let (mut visible, mut audible, mut finished, mut counter) = (false, false, false, false);
        for _ in 0..1500 {
            tick(&mut rt, false);
            let inspect = rt.inspect();
            let layers = inspect["engine"]["layers"]["clients"]["1"].as_object();
            if let Some(layers) = layers {
                counter |= layers.values().any(|l| l["paint"]["text"].as_str().is_some_and(|s| s.ends_with(" / 8")));
                finished = layers.values().any(|l| l["paint"]["text"] == "終了.");
            }
            audible |= rt.host.take_pcm_output().iter().flatten().any(|sample| sample.abs() > 0.002);
            if let Some(surface) = rt.assets.surface(ClientId(1), SURFACE) {
                assert_eq!(inspect["sessions"][0]["native"]["flash"]["rect"], json!([10, 10, 640, 480]));
                // Source colors must reach the actual software-decoded, GPU-rendered
                // surface. A blank Ruffle stage cannot satisfy these predicates.
                visible |= if demo == "sample_009" {
                    surface.rgba.chunks_exact(4).any(|p| p[2] > 200 && p[1] < 140)
                } else {
                    let mut colors = [0usize; 3];
                    for p in surface.rgba.chunks_exact(4) {
                        for c in 0..3 {
                            colors[c] += usize::from(p[c] > 160 && p[(c + 1) % 3] < 100 && p[(c + 2) % 3] < 100);
                        }
                    }
                    colors.iter().all(|&n| n > 20)
                };
            }
            if finished { break; }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(visible && finished, "{demo}: {}", state(&rt));
        if demo == "sample_009" { assert!(counter, "original frame counter did not update"); }
        else { assert!(audible, "companion audio did not reach CrySirror PCM"); }
        assert!(rt.assets.surface(ClientId(1), SURFACE).is_none());
    }
}

// A minimal author-generated SWF with an opaque blue stage and frame-8 Stop.
#[cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]
fn authored_stop_movie() -> Vec<u8> {
    let mut bits = String::from("01011");
    for v in [0, 640, 0, 480] { bits.push_str(&format!("{v:011b}")); }
    while bits.len() % 8 != 0 { bits.push('0'); }
    let mut file = b"FWS\x07\x00\x00\x00\x00".to_vec();
    file.extend(bits.as_bytes().chunks(8).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 2).unwrap()));
    file.extend_from_slice(&[0, 12, 8, 0, 0x43, 2, 32, 96, 240]);
    for _ in 0..7 { file.extend_from_slice(&[0x40, 0]); }
    file.extend_from_slice(&[0x02, 0x03, 0x07, 0, 0x40, 0, 0, 0]);
    let len = file.len() as u32;
    file[4..8].copy_from_slice(&len.to_le_bytes());
    file
}


#[test]
fn authored_pre_0203_cgcolor_reuses_native_color_probe() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("script")).unwrap();
    std::fs::write(
        root.path().join("script/system.yst"),
        r#"#SYSTEM_START
CG[ID=ABC Z=100 X=10 Y=20 SX=12 SY=12 FILE=""]
CGACT[ID=ABC RECTPAINT=1 SET=0x123456]
INT[@OLD]
INT[@NEW]
INT[@OUT]
CGCOLOR[ID=ABC MODE=1 RGB=1 LET=@OLD X=11 Y=21]
CGINFO[ID=ABC ONMOUSE=1 LET=@NEW SET=11 SET2=21]
CGCOLOR[ID=ABC MODE=1 RGB=1 LET=@OUT X=9 Y=21]
IF[@OLD==0x123456 && @OLD==@NEW && @OUT==-1]
    CGACT[ID=ABC RECTPAINT=1 SET=0x225511]
IFEND[]
END[]
"#,
    )
    .unwrap();
    let save = tempfile::tempdir().unwrap();
    let project = serde_json::from_value(json!({
        "schema":2, "name":"authored older CGCOLOR fixture", "content_revision":"1",
        "assets":"game", "canvas":[160,120],
        "clients":[{"name":"game","game":"local","adapter":YST_ENGINE_ID,
            "config":{"scripts":["script/system.yst"],"canvas":[160,120],"sound":false}}]
    }))
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_yuris::register(&mut registry).unwrap();
    let mut rt = Runtime::with_asset_root(project, root.path(), save.path(), registry).unwrap();
    for _ in 0..250 {
        tick(&mut rt, false);
        if state(&rt)["halted"] == true {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(state(&rt)["halted"], true);
    let snapshot = rt.inspect();
    let layers = snapshot["engine"]["layers"]["clients"]["1"]
        .as_object()
        .unwrap();
    assert!(
        layers
            .values()
            .any(|layer| layer["paint"]["color"] == json!([34, 85, 17, 255]))
    );
}
