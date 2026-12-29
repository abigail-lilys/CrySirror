// SPDX-License-Identifier: MPL-2.0
//! Opt-in verification against an external copy of the stock loose project.
use crysirror_core::{
    service::{HostServices, InputFrame, buttons},
    state::ClientId,
};
use crysirror_runtime::{AdapterRegistry, Project, Runtime};
use crysirror_yuris::{CANVAS, Config, ENGINE_ID};
use serde_json::{Value, json};
use std::path::Path;

fn gather(root: &Path, rel: &str, output: &mut Vec<String>) {
    for row in std::fs::read_dir(root.join(rel)).unwrap() {
        let row = row.unwrap();
        let child = format!("{rel}/{}", row.file_name().into_string().unwrap());
        if row.file_type().unwrap().is_dir() {
            gather(root, &child, output);
        } else if child.to_ascii_lowercase().ends_with(".txt") {
            output.push(child);
        }
    }
}

fn boot(root: &Path, save: &Path) -> Runtime {
    let project =
        crysirror_yuris::project_folder(&std::fs::read(root.join("system/ysconfig.txt")).unwrap())
            .unwrap();
    let profile = crysirror_yuris::bootstrap_profile(
        &std::fs::read(root.join(format!("{project}/script/system_start.yst"))).unwrap(),
    )
    .unwrap()
    .unwrap();
    let mut scripts = vec![];
    gather(root, &format!("{project}/script/UserScript"), &mut scripts);
    scripts.sort();
    let p: Project = serde_json::from_value(
        json!({"schema":2,"name":"ERIS stable sample","content_revision":"1",
        "assets":"game","canvas":CANVAS,
        "clients":[{"name":"game","game":"eris-stable-sample","adapter":ENGINE_ID,
            "config":Config{root:project,scripts,font:"default".into(),profile}}]}),
    )
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_yuris::register(&mut registry).unwrap();
    Runtime::with_asset_root(p, root, save, registry).unwrap()
}
fn add_cjk_test_font(rt: &mut Runtime) {
    let path = std::env::var_os("CRYSIRROR_YST_TEST_FONT")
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
        .add_font("default", std::fs::read(path).unwrap())
        .unwrap();
}
fn state(rt: &Runtime) -> Value {
    rt.inspect()["sessions"][0]["native"].clone()
}
fn until(rt: &mut Runtime, check: impl Fn(&Value) -> bool) {
    for _ in 0..800 {
        let s = state(rt);
        if check(&s) {
            return;
        }
        rt.tick(16, InputFrame::default()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("ERIS route did not arrive: {}", state(rt));
}
fn press(rt: &mut Runtime, bit: u64) {
    rt.tick(
        16,
        InputFrame {
            buttons_pressed: bit,
            ..Default::default()
        },
    )
    .unwrap();
}
fn choice_len(v: &Value, n: usize) -> bool {
    v["wait"]["Choice"].as_array().is_some_and(|c| c.len() == n)
}

#[test]
#[ignore = "set CRYSIRROR_YURIS_REFERENCE to the unpacked vendor β4.7 system directory"]
fn official_stable_sample_title_choice_and_restart() {
    let root = std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YURIS_REFERENCE").unwrap());
    if let Some(dir) = std::env::var_os("CRYSIRROR_YURIS_RESTORE_STATE_DIR") {
        let dir = std::path::PathBuf::from(dir);
        let state_expected: Value =
            serde_json::from_slice(&std::fs::read(dir.join("expected.json")).unwrap()).unwrap();
        let mut restored = boot(&root, &dir);
        restored
            .restore(&std::fs::read(dir.join("quick.save")).unwrap())
            .unwrap();
        assert_eq!(state(&restored), state_expected);
        assert!(
            restored.inspect()["engine"]
                .to_string()
                .contains("ＢＧＭを再生しました。")
        );
        press(&mut restored, buttons::ENTER);
        until(&mut restored, |s| s["wait"] == "Text");
        assert_eq!(state(&restored)["dialogue"], "単発ＳＥを再生しました。");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let mut rt = boot(&root, data.path());
    until(&mut rt, |s| s["wait"]["Title"] == 4001);
    assert!(
        rt.inspect()["engine"]
            .to_string()
            .contains("cgsys/title/back.png")
    );
    press(&mut rt, buttons::DOWN);
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| s["wait"] == "Text");
    assert_eq!(state(&rt)["dialogue"], "エピローグ。");
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| s["wait"]["Title"] == 4001);
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 4) || choice_len(s, 5));
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 7));
    for _ in 0..5 {
        press(&mut rt, buttons::DOWN);
    }
    assert_eq!(state(&rt)["selected"], 5);
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 2));
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| s["wait"] == "Text");
    let initial = state(&rt);
    assert_eq!(initial["scenario"], "SAMPLE_BASIC");
    assert_eq!(initial["dialogue"], "ＢＧＭを再生しました。");
    assert!(rt.host.audio_playing(ClientId(1), 20).unwrap());
    assert!(
        rt.inspect()["engine"]
            .to_string()
            .contains("ＢＧＭを再生しました。")
    );
    let file = data.path().join("quick.save");
    std::fs::write(&file, rt.snapshot().unwrap()).unwrap();
    std::fs::write(
        data.path().join("expected.json"),
        serde_json::to_vec(&initial).unwrap(),
    )
    .unwrap();
    drop(rt);

    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "official_stable_sample_title_choice_and_restart",
            "--ignored",
            "--nocapture",
        ])
        .env("CRYSIRROR_YURIS_RESTORE_STATE_DIR", data.path())
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "fresh-process ERIS restore failed: {}
{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}

#[test]
#[ignore = "set CRYSIRROR_YURIS_LEGACY_REFERENCE to the unpacked vendor beta-3 system directory"]
fn official_legacy_title_choice_and_restart() {
    let root =
        std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YURIS_LEGACY_REFERENCE").unwrap());
    if let Some(dir) = std::env::var_os("CRYSIRROR_YURIS_LEGACY_RESTORE") {
        let dir = std::path::PathBuf::from(dir);
        let mut restored = boot(&root, &dir);
        restored
            .restore(&std::fs::read(dir.join("quick.save")).unwrap())
            .unwrap();
        assert!(choice_len(&state(&restored), 4));
        assert_eq!(state(&restored)["selected"], 2);
        press(&mut restored, buttons::ENTER);
        until(&mut restored, |s| s["wait"] == "Text");
        assert_eq!(
            state(&restored)["dialogue"],
            "ERISとYU-RISを連動させるサンプルです。"
        );
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let mut rt = boot(&root, data.path());
    until(&mut rt, |s| s["wait"] == "LegacyTitle");
    // The title's own BGM is part of the legacy design, not a default track.
    for _ in 0..120 {
        if rt.host.audio_playing(ClientId(1), 20).unwrap() {
            break;
        }
        rt.tick(16, InputFrame::default()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(rt.host.audio_playing(ClientId(1), 20).unwrap());
    assert!(
        rt.inspect()["engine"]
            .to_string()
            .contains("cg/title/back.jpg")
    );
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 4));
    assert_eq!(state(&rt)["dialogue"], "どの紹介を見ますか？");
    assert!(
        !state(&rt)["wait"]["Choice"]
            .to_string()
            .contains("スタッフロール")
    );
    press(&mut rt, buttons::UP);
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| s["wait"] == "LegacyTitle");
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 4));
    press(&mut rt, buttons::DOWN);
    press(&mut rt, buttons::DOWN);
    assert_eq!(state(&rt)["selected"], 2);
    std::fs::write(data.path().join("quick.save"), rt.snapshot().unwrap()).unwrap();
    drop(rt);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "official_legacy_title_choice_and_restart",
            "--ignored",
            "--nocapture",
        ])
        .env("CRYSIRROR_YURIS_LEGACY_RESTORE", data.path())
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "legacy ERIS restore failed: {}
{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}

#[test]
#[ignore = "set CRYSIRROR_YURIS_LEGACY_REFERENCE to the original β3 system directory"]
fn official_legacy_sprite_intro_uses_stock_body_and_expressions() {
    let root =
        std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YURIS_LEGACY_REFERENCE").unwrap());
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&root, save.path());
    until(&mut rt, |s| s["wait"] == "LegacyTitle");
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 4));
    press(&mut rt, buttons::DOWN);
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| s["wait"] == "Text");
    assert_eq!(state(&rt)["dialogue"], "枝理「こんにちはっ」");
    let inspect =
        |rt: &Runtime, whose: &str| rt.inspect()["engine"]["layers"]["clients"]["1"][whose].clone();
    let body = (0x79c0u32 + 2).to_string();
    let face = (0x79c0u32 + 3).to_string();
    assert_eq!(
        inspect(&rt, &body)["paint"]["asset"],
        "sample/cg/stand/eri/P1.png"
    );
    assert_eq!(inspect(&rt, &body)["rect"], json!([200., 104., 405., 496.]));
    assert_eq!(
        inspect(&rt, &face)["paint"]["asset"],
        "sample/cg/stand/eri/21.png"
    );
    assert_eq!(inspect(&rt, &face)["rect"], json!([200., 104., 294., 250.]));
    for _ in 0..24 {
        rt.tick(16, InputFrame::default()).unwrap();
    }
    press(&mut rt, buttons::ENTER);
    assert_eq!(
        state(&rt)["dialogue"],
        "枝理「これから『簡易スプライト機能』について説明しますね♪」"
    );
    assert_eq!(
        inspect(&rt, &face)["paint"]["asset"],
        "sample/cg/stand/eri/03.png"
    );
    assert_eq!(
        inspect(&rt, &body)["paint"]["asset"],
        "sample/cg/stand/eri/P1.png"
    );
    assert!(rt.host.audio_playing(ClientId(1), 20).unwrap());
}

#[test]
#[ignore = "set CRYSIRROR_YURIS_LEGACY_REFERENCE to the original β3 system directory"]
fn official_legacy_sprite_movement_and_fade() {
    let root =
        std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YURIS_LEGACY_REFERENCE").unwrap());
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&root, save.path());
    until(&mut rt, |s| s["wait"] == "LegacyTitle");
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 4));
    press(&mut rt, buttons::DOWN);
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| s["wait"] == "Text");
    let sprite = |rt: &Runtime| {
        rt.inspect()["engine"]["layers"]["clients"]["1"][(0x79e0u32).to_string()].clone()
    };
    let advance = |rt: &mut Runtime, predicate: &dyn Fn(&Value) -> bool| {
        for _ in 0..30 {
            if predicate(&state(rt)) {
                return;
            }
            press(rt, buttons::ENTER);
            for _ in 0..16 {
                if predicate(&state(rt)) {
                    return;
                }
                rt.tick(16, InputFrame::default()).unwrap();
            }
        }
        panic!("original LSP route stopped: {}", state(rt));
    };
    let has_text = |s: &Value, text: &str| {
        s["wait"] == "Text" && s["dialogue"].as_str().is_some_and(|v| v.contains(text))
    };
    let waiting = |s: &Value| s["wait"]["Delay"]["click"] == false;
    advance(&mut rt, &|s| has_text(s, "表示されました"));
    assert_eq!(sprite(&rt)["paint"]["asset"], "sample/cg/tip/ev030.jpg");
    assert_eq!(sprite(&rt)["rect"][0], 20.);
    assert_eq!(sprite(&rt)["rect"][1], 150.);
    advance(&mut rt, &waiting);
    for _ in 0..60 {
        press(&mut rt, buttons::ENTER);
    }
    assert!(waiting(&state(&rt)), "WAIT must ignore clicks");
    let x = sprite(&rt)["rect"][0].as_f64().unwrap();
    assert!((230. ..300.).contains(&x), "mid-slide x={x}");
    until(&mut rt, |s| has_text(s, "動きました"));
    assert_eq!(sprite(&rt)["rect"][0], 540.);
    advance(&mut rt, &waiting);
    until(&mut rt, |s| has_text(s, "半透明になりました"));
    assert_eq!(sprite(&rt)["opacity"], 128);
    advance(&mut rt, &waiting);
    until(&mut rt, |s| has_text(s, "完全に透明になって"));
    assert_eq!(sprite(&rt)["opacity"], 0);
    advance(&mut rt, &waiting);
    until(&mut rt, |s| has_text(s, "また出てきます"));
    assert_eq!(sprite(&rt)["opacity"], 255);
    advance(&mut rt, &waiting);
    until(&mut rt, |s| has_text(s, "こんな感じです"));
    assert_eq!(sprite(&rt)["rect"][1], 300.);
    assert_eq!(sprite(&rt)["opacity"], 96);
    advance(&mut rt, &|s| has_text(s, "これで完全に消えました"));
    assert!(sprite(&rt).is_null());

    advance(&mut rt, &waiting); // Original second image fades in.
    until(&mut rt, |s| has_text(s, "次は、スプライトを動かしながら"));
    assert_eq!(sprite(&rt)["paint"]["asset"], "sample/cg/tip/ev040.jpg");
    advance(&mut rt, &|s| has_text(s, "ひつじが１０匹"));
    let running_x = sprite(&rt)["rect"][0].as_f64().unwrap();
    assert!(running_x > 20. && running_x < 540.);
    press(&mut rt, buttons::ENTER);
    assert!(waiting(&state(&rt)));
    for _ in 0..90 {
        if !waiting(&state(&rt)) {
            break;
        }
        rt.tick(250, InputFrame::default()).unwrap();
    }
    assert!(has_text(&state(&rt), "数えました"));
    assert_eq!(sprite(&rt)["rect"][0], 540.);

    advance(&mut rt, &|s| has_text(s, "普通はこういう"));
    assert_eq!(sprite(&rt)["blend"], "normal");
    advance(&mut rt, &|s| has_text(s, "こういう風に合成したり…"));
    assert_eq!(sprite(&rt)["blend"], "add");
    advance(&mut rt, &|s| has_text(s, "こういう風に合成したりできます"));
    assert_eq!(sprite(&rt)["blend"], "subtract");

    advance(&mut rt, &waiting);
    until(&mut rt, |s| has_text(s, "私が見えないですね"));
    assert_eq!(sprite(&rt)["rect"], json!([100., 75., 600., 450.]));
    advance(&mut rt, &|s| has_text(s, "ちょっとずらしますね"));
    press(&mut rt, buttons::ENTER);
    assert!(waiting(&state(&rt)));
    until(&mut rt, |s| has_text(s, "ちっちゃくなりながら"));
    assert_eq!(sprite(&rt)["rect"], json!([-20., 210., 240., 180.]));
    press(&mut rt, buttons::ENTER);
    for _ in 0..25 {
        rt.tick(16, InputFrame::default()).unwrap();
    }
    let shrunk = sprite(&rt)["rect"].clone();
    let halfway_width = shrunk[2].as_f64().unwrap();
    assert!((110. ..130.).contains(&halfway_width));
    assert!((shrunk[0].as_f64().unwrap() + halfway_width * 0.5 - 100.).abs() < 0.01);
    until(&mut rt, |s| has_text(s, "次はレイヤのアニメーション"));
    assert!(sprite(&rt).is_null());

    // The art is staged as a still until the actual ANSTART/START pair.
    let asset = |rt: &Runtime, slot: u32| {
        rt.inspect()["engine"]["layers"]["clients"]["1"][(0x79e0u32 + slot - 1).to_string()]
            ["paint"]["asset"].as_str().unwrap().to_owned()
    };
    advance(&mut rt, &|s| has_text(s, "読み込みました"));
    assert!(asset(&rt, 1).ends_with("/ani_01.png"));
    for _ in 0..9 {
        rt.tick(16, InputFrame::default()).unwrap();
    }
    assert!(asset(&rt, 1).ends_with("/ani_01.png"));
    advance(&mut rt, &|s| has_text(s, "アニメーション開始しました"));
    assert!(asset(&rt, 1).ends_with("/ani_01.png"));
    for _ in 0..7 {
        rt.tick(16, InputFrame::default()).unwrap();
    }
    assert!(asset(&rt, 1).ends_with("/ani_02.png"));
    advance(&mut rt, &|s| has_text(s, "アニメーションさせながら"));
    press(&mut rt, buttons::ENTER);
    for _ in 0..70 {
        rt.tick(16, InputFrame::default()).unwrap();
    }
    let moved = sprite(&rt);
    assert!((175. ..265.).contains(&moved["rect"][0].as_f64().unwrap()));
    assert!((175..220).contains(&moved["opacity"].as_u64().unwrap()));
    assert!(state(&rt)["wait"]["LegacyDelay"].is_object());
    until(&mut rt, |s| has_text(s, "こんな感じです"));
    assert_eq!(sprite(&rt)["rect"][0], 540.);
    assert_eq!(sprite(&rt)["opacity"], 96);
    advance(&mut rt, &|s| has_text(s, "複数レイヤを同時に処理"));
    assert!(asset(&rt, 1).ends_with("/ani_01.png"));
    assert!(asset(&rt, 2).ends_with("/ani_01.png"));
    for _ in 0..20 {
        rt.tick(16, InputFrame::default()).unwrap();
    }
    assert!(asset(&rt, 1).ends_with("/ani_04.png"));
    assert!(asset(&rt, 2).ends_with("/ani_02.png"));
    assert!(sprite(&rt)["rect"][0].as_f64().unwrap() < 540.);
    let second = &rt.inspect()["engine"]["layers"]["clients"]["1"][0x79e1u32.to_string()];
    assert!(second["rect"][0].as_f64().unwrap() > 20.);

    // Force both original active tracks to their authored endpoints without
    // deleting the layers. A subsequent tick must not restart interpolation.
    press(&mut rt, buttons::ENTER);
    assert!(has_text(&state(&rt), "強制的に演出を終わらせました"));
    let finished_a = sprite(&rt);
    let layer = |rt: &Runtime, slot: u32| {
        rt.inspect()["engine"]["layers"]["clients"]["1"][(0x79e0u32 + slot - 1).to_string()].clone()
    };
    let finished_b = layer(&rt, 2);
    let graph = rt.inspect()["engine"]["layers"].clone();
    assert!(
        graph["transition"].is_null(),
        "portrait must not fade the canvas"
    );
    let fade = &graph["crossfades"]["1"][0x7a01u32.to_string()];
    assert_eq!(fade["source"], 0x7a00);
    assert_eq!(fade["duration_ms"], 250);
    assert_eq!(finished_a["rect"][0], 20.);
    assert_eq!(finished_a["rect"][1], 150.);
    assert_eq!(finished_a["opacity"], 255);
    assert_eq!(finished_b["rect"][0], 540.);
    assert_eq!(finished_b["rect"][1], 300.);
    rt.tick(16, InputFrame::default()).unwrap();
    assert_eq!(sprite(&rt), finished_a);
    assert_eq!(layer(&rt, 2), finished_b);
    rt.tick(250, InputFrame::default()).unwrap();
    assert_eq!(sprite(&rt), finished_a);
    assert_eq!(layer(&rt, 2), finished_b);
    rt.tick(16, InputFrame::default()).unwrap();
    assert!(rt.inspect()["engine"]["layers"]["crossfades"]["1"][0x7a01u32.to_string()].is_null());

    advance(&mut rt, &|s| has_text(s, "さらに、アニメしながら"));
    for slot in 1..=3 {
        assert!(layer(&rt, slot).is_null());
    }
    advance(&mut rt, &|s| has_text(s, "計３つを動かしてみます"));
    assert!(asset(&rt, 1).ends_with("/ani_01.png"));
    assert!(asset(&rt, 2).ends_with("/ani_01.png"));
    assert!(asset(&rt, 3).ends_with("/ev030.jpg"));
    for _ in 0..63 {
        rt.tick(16, InputFrame::default()).unwrap();
    }
    assert!(asset(&rt, 1).ends_with("/ani_06.png"));
    assert!(asset(&rt, 2).ends_with("/ani_02.png"));
    assert_eq!(layer(&rt, 3)["rect"][0], 540.);
    assert!((170. ..185.).contains(&layer(&rt, 3)["rect"][1].as_f64().unwrap()));
    for slot in [1, 2] {
        let rect = layer(&rt, slot)["rect"].clone();
        let center = rect[0].as_f64().unwrap() + rect[2].as_f64().unwrap() / 2.;
        assert!(
            (215. ..235.).contains(&center) && slot == 1
                || (420. ..445.).contains(&center) && slot == 2
        );
    }
    advance(&mut rt, &|s| has_text(s, "移動、大きさ、不透明度"));
    advance(&mut rt, &|s| has_text(s, "それでは、また"));
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 5));
    assert_eq!(state(&rt)["wait"]["Choice"][3], "スタッフロールサンプル");
    assert_eq!(state(&rt)["scenario"], "SCENARIO_TITLESTART");
    for slot in 1..=3 {
        assert!(
            layer(&rt, slot).is_null(),
            "tutorial sprite {slot} was not removed"
        );
    }
    let data = rt.snapshot().unwrap();
    let mut restored = boot(&root, save.path());
    restored.restore(&data).unwrap();
    assert_eq!(state(&restored), state(&rt));
    let mut rt = restored;
    for _ in 0..3 {
        press(&mut rt, buttons::DOWN);
    }
    let rt_start = rt.now_ms();
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| {
        s["scenario"] == "ROLLSAMPLE"
            && s["wait"]["LegacyDelay"]["ctrl"] == false
            && s["wait"]["LegacyDelay"]["until"]
                .as_u64()
                .is_some_and(|t| t > rt_start + 10_000)
    });
    let first_end = state(&rt)["wait"]["LegacyDelay"]["until"].as_u64().unwrap();
    assert_eq!(asset(&rt, 5), "sample/cg/tip/staffroll_1.png");
    assert_eq!(layer(&rt, 5)["rect"][0], 432.);
    assert_eq!(layer(&rt, 5)["rect"][1], 620.);
    assert_eq!(asset(&rt, 1), "sample/cg/tip/bg_040.jpg");
    assert!(layer(&rt, 2).is_null());
    let held = InputFrame {
        buttons_down: buttons::CTRL,
        buttons_pressed: buttons::ENTER,
        ..Default::default()
    };
    fn advance_clock(rt: &mut Runtime, until: u64, input: InputFrame) {
        while rt.now_ms() < until {
            rt.tick((until - rt.now_ms()).min(100), input).unwrap();
        }
    }
    advance_clock(&mut rt, first_end - 8_000, held);
    assert_eq!(state(&rt)["wait"]["LegacyDelay"]["until"], first_end);
    assert!(layer(&rt, 5)["rect"][1].as_f64().unwrap() < 620.);
    assert_eq!(layer(&rt, 1)["opacity"], 255);
    assert!(layer(&rt, 2).is_null());

    advance_clock(&mut rt, first_end, held);
    assert_eq!(asset(&rt, 2), "sample/cg/tip/bg_030.jpg");
    assert_eq!(layer(&rt, 2)["opacity"], 0);
    let second_end = state(&rt)["wait"]["LegacyDelay"]["until"].as_u64().unwrap();
    assert_eq!(second_end - first_end, 30_000);
    advance_clock(&mut rt, second_end - 2_000, held);
    assert_eq!(layer(&rt, 5)["rect"][1], -1140.);
    assert_eq!(layer(&rt, 2)["opacity"], 255);
    advance_clock(&mut rt, second_end, held);
    assert_eq!(asset(&rt, 6), "sample/cg/bg/black.png");
    assert_eq!(layer(&rt, 6)["opacity"], 0);
    advance_clock(&mut rt, second_end + 2_500, held);
    assert!((125..=130).contains(&layer(&rt, 6)["opacity"].as_i64().unwrap()));
    advance_clock(&mut rt, second_end + 5_000, held);
    until(&mut rt, |s| choice_len(s, 5));
    assert_eq!(state(&rt)["wait"]["Choice"][3], "スタッフロールサンプル");
    for slot in [1, 2, 5, 6] {
        assert!(
            layer(&rt, slot).is_null(),
            "credits sprite {slot} was not removed"
        );
    }
}

#[test]
#[ignore = "set CRYSIRROR_YURIS_LEGACY_REFERENCE to the original β3 system directory"]
fn official_legacy_eris_yst_maze_returns_with_original_result() {
    let root =
        std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YURIS_LEGACY_REFERENCE").unwrap());
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&root, save.path());
    add_cjk_test_font(&mut rt);
    until(&mut rt, |s| s["wait"] == "LegacyTitle");
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 4));

    let layer =
        |rt: &Runtime, id: &str| rt.inspect()["engine"]["layers"]["clients"]["1"][id].clone();
    let pointer = |rt: &mut Runtime, x, y, frames| {
        for _ in 0..frames {
            rt.tick(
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
    for (goal, expected) in [
        ((40, 81), "ゴールできませんでした。"),
        ((461, 337), "ゴールおめでとうございます！"),
    ] {
        press(&mut rt, buttons::DOWN);
        press(&mut rt, buttons::DOWN);
        press(&mut rt, buttons::ENTER);
        until(&mut rt, |s| s["wait"] == "Text");
        for _ in 0..4 {
            press(&mut rt, buttons::ENTER);
        }
        let style = layer(&rt, "31104");
        assert_eq!(style["paint"]["text"], "★");
        assert_eq!(style["paint"]["size"], 48);
        assert_eq!(style["paint"]["color"], json!([0, 255, 255, 255]));
        let plain = layer(&rt, "31105");
        assert!(
            plain["paint"]["text"]
                .as_str()
                .unwrap()
                .starts_with("マーク")
        );
        assert_eq!(plain["paint"]["size"], 23);
        for _ in 0..2 {
            press(&mut rt, buttons::ENTER);
        }
        pointer(&mut rt, 10, 10, 25);
        assert_eq!(layer(&rt, "10")["opacity"], 255);
        assert_eq!(layer(&rt, "50")["opacity"], 0);
        assert_eq!(layer(&rt, "5")["blend"], "multiply");
        pointer(&mut rt, 30, 30, 20);
        assert_eq!(layer(&rt, "10")["opacity"], 0);
        assert_eq!(layer(&rt, "50")["rect"], json!([30., 30., 7., 7.]));
        pointer(&mut rt, goal.0, goal.1, 100);
        until(&mut rt, |s| s["dialogue"] == "戻ってきました。");
        for id in ["1", "5", "10", "20", "50"] {
            assert!(layer(&rt, id).is_null(), "embedded layer {id} leaked");
        }
        press(&mut rt, buttons::ENTER);
        assert_eq!(state(&rt)["dialogue"], expected);
        press(&mut rt, buttons::ENTER);
        until(&mut rt, |s| choice_len(s, 4));
    }
}

#[test]
#[ignore = "set CRYSIRROR_YURIS_LEGACY_REFERENCE to the original β3 system directory"]
fn official_legacy_basic_date_uses_authored_art_and_positions() {
    let root =
        std::path::PathBuf::from(std::env::var_os("CRYSIRROR_YURIS_LEGACY_REFERENCE").unwrap());
    let save = tempfile::tempdir().unwrap();
    let mut rt = boot(&root, save.path());
    until(&mut rt, |s| s["wait"] == "LegacyTitle");
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| choice_len(s, 4));
    press(&mut rt, buttons::ENTER);
    until(&mut rt, |s| {
        s["scenario"] == "INTRODUCTION" && s["wait"] == "Text"
    });
    assert_eq!(state(&rt)["dialogue"], "枝理「こんにちはっ♪」");
    let inspect = |rt: &Runtime| rt.inspect()["engine"]["layers"]["clients"]["1"].clone();
    let layers = inspect(&rt);
    for (i, (name, xy)) in [
        ("back", [0., 20.]),
        ("month_07", [10., 34.]),
        ("day_21", [76., 34.]),
        ("week_fri", [148., 34.]),
    ]
    .into_iter()
    .enumerate()
    {
        let layer = &layers[(0x7904 + i).to_string()];
        assert_eq!(
            layer["paint"]["asset"],
            format!("sample/cg/date/{name}.png")
        );
        assert_eq!(layer["rect"][0], xy[0]);
        assert_eq!(layer["rect"][1], xy[1]);
    }
    let data = rt.snapshot().unwrap();
    let mut restored = boot(&root, save.path());
    add_cjk_test_font(&mut restored);
    restored.restore(&data).unwrap();
    assert_eq!(state(&restored), state(&rt));
    for i in 0..4 {
        let id = (0x7904 + i).to_string();
        assert_eq!(inspect(&restored)[&id], layers[&id]);
    }
    press(&mut restored, buttons::ENTER);
    let runs = inspect(&restored);
    let span = |index: usize| &runs[(0x7980 + index).to_string()]["paint"];
    assert!(
        span(0)["text"]
            .as_str()
            .unwrap()
            .ends_with("はじめまして。")
    );
    assert_eq!(span(0)["color"], json!([239, 246, 255, 255]));
    assert_eq!(span(1)["text"], "≪YU-RIS／ユーリス≫β３");
    assert_eq!(span(1)["color"], json!([0, 255, 255, 255]));
    assert!(span(2)["text"].as_str().unwrap().starts_with("の機能"));
    assert_eq!(span(2)["color"], json!([239, 246, 255, 255]));
    press(&mut restored, buttons::ENTER);
    assert!(inspect(&restored)["31104"].is_null());
    assert_eq!(
        inspect(&restored)["30978"]["paint"]["color"],
        json!([239, 246, 255, 255])
    );
    let advance_text = |rt: &mut Runtime| {
        press(rt, buttons::ENTER);
        until(rt, |s| s["wait"] == "Text");
    };
    for _ in 0..32 {
        if state(&restored)["dialogue"]
            .as_str()
            .unwrap()
            .contains("ちょっと動いてみますね")
        {
            break;
        }
        advance_text(&mut restored);
    }
    assert!(
        state(&restored)["dialogue"]
            .as_str()
            .unwrap()
            .contains("ちょっと動いてみますね")
    );
    let assert_pose = |rt: &Runtime, x: i32, expected: &str, size: u16| {
        assert!(state(rt)["dialogue"].as_str().unwrap().contains(expected));
        let layers = inspect(rt);
        let body = &layers[(0x79c0 + 2).to_string()];
        assert_eq!(body["paint"]["asset"], "sample/cg/stand/eri/P1.png");
        assert_eq!(body["rect"][0], f64::from(x));
        assert_eq!(body["rect"][1], 104.);
        let text = if size == 23 { 0x7902 } else { 0x7980 };
        assert_eq!(layers[text.to_string()]["paint"]["size"], size);
    };
    for (x, line, size) in [(400, "ほっ", 32), (0, "ほっ", 32), (200, "ほぉっ", 48)] {
        advance_text(&mut restored);
        assert_pose(&restored, x, line, size);
    }
    advance_text(&mut restored);
    assert_pose(&restored, 200, "第２パラメータ", 23);
    advance_text(&mut restored);
    assert_pose(&restored, 200, "細かい位置指定", 23);
    for (x, line, size) in [
        (178, "こそ…", 16),
        (156, "こそこそ…", 16),
        (134, "Ｐ２７", 23),
    ] {
        advance_text(&mut restored);
        assert_pose(&restored, x, line, size);
    }
}
