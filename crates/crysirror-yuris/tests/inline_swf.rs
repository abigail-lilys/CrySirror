// SPDX-License-Identifier: MPL-2.0
#![cfg(not(any(target_os = "vita", target_os = "horizon", target_arch = "wasm32")))]

use crysirror_core::{service::InputFrame, state::ClientId};
use crysirror_runtime::{AdapterRegistry, Project, Runtime};
use serde_json::json;

const SURFACE: &str = "__surface/4054122496";
const SOURCE: &str = r#"#SYSTEM_START
CG[ID=BG Z=100 X=0 Y=0 SX=160 SY=120 FILE=""]
CGACT[ID=BG RECTPAINT=1 SET=0x114422]
INT[@N]
INT[@POS]
INT[@GO]
INT[@F]
FLASH[FILE="swf/authored.swf" PLAY=1 X=17 Y=13 SX=80 SY=60]
FLASHINFO[TOTALFRAME=1 LET=@N]
FLASHINFO[X=1 LET=@POS]
IF[@N!=8 || @POS!=17]
    END[]
IFEND[]
LOOP[]
{
    FLASHINFO[PLAY=1 LET=@GO]
    FLASHINFO[FRAME=1 LET=@F]
    IF[@GO==0] LOOPBREAK[] IFEND[]
    WAIT[FRAME=1]
}
LOOPEND[]
FLASHEND[]
IF[@F==8]
    CGACT[ID=BG RECTPAINT=1 SET=0x225511]
IFEND[]
END[]
"#;

fn movie() -> Vec<u8> {
    // Original, single authored SWF; no third-party asset or external fetch.
    // Shape-free timeline with solid stage background and a frame-8 stop.
    let mut bits = String::from("01011");
    for v in [0, 640, 0, 480] {
        bits.push_str(&format!("{v:011b}"));
    }
    while bits.len() % 8 != 0 {
        bits.push('0');
    }
    let mut file = b"FWS\x07\x00\x00\x00\x00".to_vec();
    file.extend(
        bits.as_bytes()
            .chunks(8)
            .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 2).unwrap()),
    );
    file.extend_from_slice(&[0, 12, 8, 0, 0x43, 2, 32, 96, 240]);
    for _ in 0..7 {
        file.extend_from_slice(&[0x40, 0x00]); // ShowFrame.
    }
    // DoAction: Stop, End; ShowFrame; movie End.
    file.extend_from_slice(&[0x02, 0x03, 0x07, 0, 0x40, 0, 0, 0]);
    let len = file.len() as u32;
    file[4..8].copy_from_slice(&len.to_le_bytes());
    file
}

#[test]
#[ignore = "requires an offscreen Ruffle wgpu renderer"]
fn native_swf_is_a_timed_yst_layer_and_end_releases_it() {
    let tpl = tempfile::tempdir().unwrap();
    let root = tpl.path();
    std::fs::create_dir(root.join("swf")).unwrap();
    std::fs::create_dir(root.join("script")).unwrap();
    std::fs::write(root.join("script/system.yst"), SOURCE).unwrap();
    std::fs::write(root.join("swf/authored.swf"), movie()).unwrap();
    let save = tempfile::tempdir().unwrap();
    let config: Project = serde_json::from_value(json!({
        "schema":2, "name":"authored SWF fixture", "content_revision":"1", "assets":"game",
        "canvas":[160,120], "clients":[{"name":"game", "game":"local",
        "adapter":"yuris-yst", "config":{"scripts":["script/system.yst"],"canvas":[160,120],"sound":false}}]
    }))
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_yuris::register(&mut registry).unwrap();
    let mut rt = Runtime::with_asset_root(config, root, save.path(), registry).unwrap();
    let mut visible = false;
    let mut timeline = std::collections::BTreeSet::new();
    let mut final_state = serde_json::Value::Null;
    for _ in 0..2000 {
        rt.tick(17, InputFrame::default()).unwrap();
        final_state = rt.inspect();
        let script = &final_state["sessions"][0]["native"];
        if script["halted"] == true {
            break;
        }
        let flash = &script["flash"];
        if flash["published"] == true {
            let stage = &final_state["engine"]["layers"]["clients"]["1"];
            let swf = stage
                .as_object()
                .unwrap()
                .values()
                .find(|v| v["paint"]["asset"] == SURFACE)
                .unwrap();
            assert_eq!(swf["rect"], json!([17., 13., 80., 60.]));
            assert_eq!(flash["total"], 8);
            if let Some(n) = flash["current"].as_u64() {
                timeline.insert(n);
            }
            let surface = rt.assets.surface(ClientId(1), SURFACE).unwrap();
            assert_eq!((surface.width, surface.height), (32, 24));
            visible |= surface
                .rgba
                .chunks_exact(4)
                .any(|px| px[2] > 180 && px[1] < 140);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(final_state["sessions"][0]["native"]["halted"], true);
    assert!(visible && timeline.len() > 1, "frames={timeline:?}");
    assert!(rt.assets.surface(ClientId(1), SURFACE).is_none());
    let objects = final_state["engine"]["layers"]["clients"]["1"]
        .as_object()
        .unwrap();
    assert_eq!(objects.len(), 1);
    assert_eq!(
        objects.values().next().unwrap()["paint"]["color"],
        json!([34, 85, 17, 255])
    );
}
