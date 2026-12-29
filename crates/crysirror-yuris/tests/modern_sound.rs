// SPDX-License-Identifier: MPL-2.0
use crysirror_core::{
    service::{HostServices, InputFrame, buttons},
    state::ClientId,
};
use crysirror_runtime::{AdapterRegistry, Project, Runtime};
use crysirror_yuris::{CANVAS, Config, ENGINE_ID, Profile};
use serde_json::json;
use std::path::Path;

fn write(root: &Path, p: &str, bytes: &[u8]) {
    let p = root.join(p);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, bytes).unwrap();
}

fn wav() -> Vec<u8> {
    let frames = (0..8000)
        .flat_map(|n| if n % 80 < 40 { 1000i16 } else { -1000i16 }.to_le_bytes())
        .collect::<Vec<_>>();
    let n = frames.len() as u32;
    let mut file = b"RIFF".to_vec();
    file.extend((36 + n).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(1u16.to_le_bytes());
    file.extend(8000u32.to_le_bytes());
    file.extend(16000u32.to_le_bytes());
    file.extend(2u16.to_le_bytes());
    file.extend(16u16.to_le_bytes());
    file.extend(b"data");
    file.extend(n.to_le_bytes());
    file.extend(frames);
    file
}

#[test]
fn separately_configured_effect_music_and_system_sound_reach_distinct_host_channels() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let program = "data/script/UserScript/main.txt";
    write(
        path,
        program,
        br#"#SCENARIO_START
\EBGM(same)
\SSE4(same)
testing both configured paths
\EBGM.STOP(0)
only system sound
\SSE4.STOP(0)
done
\END
"#,
    );
    write(
        path,
        "data/script/UserDesign/タイトル画面設計.txt",
        br#"#=ES.TITLE.BTDEF
\BT.CGSYS("start")
\BT.XY(40,50)
\BT.Z(20)
\BT.SET(BTN.START,1)
RETURN[]
"#,
    );
    write(
        path,
        "data/script/UserDefine/選択肢定義.txt",
        br#"@T(22,01)=80
@T(22,02)=200
@T(22,03)=1
@T(22,04)=40
"#,
    );
    write(
        path,
        "data/script/UserDefine/トランジション定義.txt",
        br#"\TR.FILE("ysr000")
\TR.A(0)
\TRDEF("0")
"#,
    );
    write(
        path,
        "data/script/UserDefine/フォルダ定義.txt",
        br#"#=ES.FOLDER.DEFINE
$T(38,14)="music/events/"
$T(38,21)="ui/sounds/"
RETURN[]
"#,
    );
    let data = wav();
    write(path, "data/music/events/same.wav", &data);
    write(path, "data/ui/sounds/same.wav", &data);
    let config = Config {
        root: "data".into(),
        scripts: vec![program.into()],
        font: "default".into(),
        profile: Profile::Eris4,
    };
    let project: Project = serde_json::from_value(json!({
        "schema":2, "name":"authored audio folder witness", "content_revision":"1",
        "assets":"game", "canvas": CANVAS, "clients":[{"name":"game", "game":"authored-audio",
            "adapter": ENGINE_ID, "config": config}],
    }))
    .unwrap();
    let mut reg = AdapterRegistry::default();
    crysirror_yuris::register(&mut reg).unwrap();
    let mut rt = Runtime::with_asset_root(project, path, &path.join("save"), reg).unwrap();
    let inspect = |rt: &Runtime| {
        rt.inspect()["sessions"][0]["native"]["dialogue"]
            .as_str()
            .unwrap_or("")
            .to_string()
    };
    for _ in 0..800 {
        rt.tick(16, InputFrame::default()).unwrap();
        if inspect(&rt) == "testing both configured paths" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(inspect(&rt), "testing both configured paths");
    assert!(rt.host.audio_playing(ClientId(1), 48).unwrap());
    assert!(rt.host.audio_playing(ClientId(1), 71).unwrap());
    let input = InputFrame {
        buttons_pressed: buttons::ENTER,
        ..Default::default()
    };
    rt.tick(16, input.clone()).unwrap();
    assert_eq!(inspect(&rt), "only system sound");
    assert!(!rt.host.audio_playing(ClientId(1), 48).unwrap());
    assert!(rt.host.audio_playing(ClientId(1), 71).unwrap());
    rt.tick(16, input).unwrap();
    assert_eq!(inspect(&rt), "done");
    assert!(!rt.host.audio_playing(ClientId(1), 71).unwrap());
}
