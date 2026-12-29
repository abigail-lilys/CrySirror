// SPDX-License-Identifier: MPL-2.0
//! Independent, entirely authored plaintext PSB fixture. No vendor PSB bytes
//! or sample model data are used.
use crysirror_core::{
    service::{InputFrame, buttons},
    state::ClientId,
};
use crysirror_runtime::{AdapterRegistry, Project, Runtime};
use crysirror_yuris::{CANVAS, Config, ENGINE_ID, Profile};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

fn unsigned_array(items: &[u32]) -> Vec<u8> {
    let mut bytes = vec![0x10];
    bytes.extend((items.len() as u32).to_le_bytes());
    bytes.push(0x10);
    bytes.extend(items.iter().flat_map(|n| n.to_le_bytes()));
    bytes
}

#[derive(Default)]
struct PlainFixture {
    names: BTreeMap<String, u32>,
    strings: BTreeMap<String, u32>,
}
impl PlainFixture {
    fn value(&mut self, value: &Value) -> Vec<u8> {
        match value {
            Value::Null => vec![1],
            Value::Bool(b) => vec![if *b { 3 } else { 2 }],
            Value::Number(n) => {
                [vec![8], (n.as_i64().unwrap() as i32).to_le_bytes().to_vec()].concat()
            }
            Value::String(s) => {
                let len = self.strings.len() as u32;
                let index = *self.strings.entry(s.clone()).or_insert(len);
                [vec![0x18], index.to_le_bytes().to_vec()].concat()
            }
            Value::Array(items) => {
                let mut data = Vec::new();
                let mut offsets = Vec::new();
                for item in items {
                    offsets.push(data.len() as u32);
                    data.extend(self.value(item));
                }
                [vec![0x20], unsigned_array(&offsets), data].concat()
            }
            Value::Object(fields) => {
                let (mut ids, mut offsets, mut data) = (Vec::new(), Vec::new(), Vec::new());
                for (key, item) in fields {
                    let index = self.names.len() as u32;
                    ids.push(*self.names.entry(key.clone()).or_insert(index));
                    offsets.push(data.len() as u32);
                    data.extend(self.value(item));
                }
                [
                    vec![0x21],
                    unsigned_array(&ids),
                    unsigned_array(&offsets),
                    data,
                ]
                .concat()
            }
        }
    }
    fn pack(mut self, root: Value, rgba: Vec<u8>) -> Vec<u8> {
        let body = self.value(&root);
        let mut names = self.names.into_iter().collect::<Vec<_>>();
        names.sort_by_key(|(_, id)| *id);
        // Tiny uncompressed trie for the test keys only.
        let (mut base, mut parent, mut ids) = (vec![0u32; 257], vec![0u32; 257], Vec::new());
        base[0] = 1;
        fn branch(base: &mut Vec<u32>, parent: &mut Vec<u32>, at: usize) -> usize {
            if base[at] == 0 {
                base[at] = base.len() as u32;
                base.resize(base.len() + 256, 0);
                parent.resize(base.len(), 0);
            }
            base[at] as usize
        }
        for (name, _) in names {
            let mut at = 0;
            for b in name.bytes() {
                let node = branch(&mut base, &mut parent, at) + b as usize;
                parent[node] = at as u32;
                at = node;
            }
            let terminal = branch(&mut base, &mut parent, at);
            parent[terminal] = at as u32;
            ids.push(terminal as u32);
        }
        let mut strings = self.strings.into_iter().collect::<Vec<_>>();
        strings.sort_by_key(|(_, id)| *id);
        let (mut string_offsets, mut string_pool) = (Vec::new(), Vec::new());
        for (string, _) in strings {
            string_offsets.push(string_pool.len() as u32);
            string_pool.extend(string.as_bytes());
            string_pool.push(0);
        }
        let mut output = b"PSB\0\x02\0\0\0".to_vec();
        output.extend(40u32.to_le_bytes());
        let parts = [
            [
                unsigned_array(&base),
                unsigned_array(&parent),
                unsigned_array(&ids),
            ]
            .concat(),
            unsigned_array(&string_offsets),
            string_pool,
            unsigned_array(&[0]),
            unsigned_array(&[rgba.len() as u32]),
            rgba,
            body,
        ];
        let mut offset = 40u32;
        for piece in &parts {
            output.extend(offset.to_le_bytes());
            offset += piece.len() as u32;
        }
        for piece in parts {
            output.extend(piece);
        }
        output
    }
}
fn tile_model() -> Vec<u8> {
    let geom = |t, x| json!({"time":t,"type":3,"content":{"src":"tileAtlas","icon":"tileIcon","coord":[x,0,0],"opa":255}});
    let control = |t, value| json!({"time":t,"type":1,"content":{"value":value}});
    let track = |name, end, on| {
        json!({"label":name,"lastTime":60,"loopBegin":if on {0}else{-1},"loopEnd":if on {60}else{-1},"diff":on,
        "variableList":[{"label":"handmadeSlide","frameList":[control(0,0),control(10,end),control(50,0),control(60,end)]}]} )
    };
    PlainFixture::default().pack(json!({
        "object":{"handmadeActor":{"motion":{"rest":{"lastTime":60,"layer":[{"type":0,"parameterize":0,"frameList":[geom(0,0),geom(60,120)]}]}}}},
        "source":{"tileAtlas":{"texture":{"pixel":0,"width":32,"height":32,"type":"BERGBA8"},"icon":{"tileIcon":{"left":0,"top":0,"width":32,"height":32}}}},
        "parameter":[{"id":"handmadeSlide","rangeBegin":0,"rangeEnd":100,"division":60}],
        "metadata":{"timelineControl":[track("handmade-motion",100,false),track("handmade-overlay",10,true)]}
    }), [48,192,224,255].repeat(32*32))
}

fn write(root: &Path, path: &str, value: &[u8]) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, value).unwrap();
}
fn project(path: &Path, model: &[u8], scenario: &[u8]) -> Runtime {
    let script = "data/script/UserScript/authored.txt";
    write(path, script, scenario);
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
        b"@T(22,01)=80\n@T(22,02)=200\n@T(22,03)=1\n@T(22,04)=40\n",
    );
    write(
        path,
        "data/script/UserDefine/トランジション定義.txt",
        b"\\TR.FILE(\"\")\n\\TR.A(0)\n\\TRDEF(\"0\")\n",
    );
    write(path, "data/cg/stand/tile.psb", model);
    let project:Project=serde_json::from_value(json!({
        "schema":2,"name":"authored E-mote tile","content_revision":"1","assets":"game","canvas":CANVAS,
        "clients":[{"name":"game","game":"authored-emote","adapter":ENGINE_ID,
            "config":Config{root:"data".into(),scripts:vec![script.into()],font:"default".into(),profile:Profile::Eris4}}]
    })).unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_yuris::register(&mut registry).unwrap();
    Runtime::with_asset_root(project, path, &path.join("save"), registry).unwrap()
}
fn held(rt: &Runtime) -> String {
    rt.inspect()["sessions"][0]["native"]["dialogue"]
        .as_str()
        .unwrap_or("")
        .into()
}
fn advance(rt: &mut Runtime, ticks: usize) {
    for _ in 0..ticks {
        rt.tick(16, InputFrame::default()).unwrap();
    }
}
fn next(rt: &mut Runtime, next: &str) {
    rt.tick(
        16,
        InputFrame {
            buttons_pressed: buttons::ENTER,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(held(rt), next);
    advance(rt, 1);
}
fn x(rt: &Runtime) -> f32 {
    let frame = rt
        .host
        .engine
        .layers
        .dynamic_puppet_frame(1, 0x7960)
        .unwrap();
    assert_eq!(frame.textures.len(), 1);
    frame
        .parts
        .iter()
        .find(|part| part.visible)
        .unwrap()
        .positions[0][0]
}

#[test]
fn authored_tile_moves_and_holds_through_eris_timeline_commands() {
    let temp = tempfile::tempdir().unwrap();
    let mut rt = project(
        temp.path(),
        &tile_model(),
        br#"#SCENARIO_START
\SP.ST(tile,0)
\SP.ZBXY(50,50,0)
\SP.ZXYZ(0,0,200,0)
\SP.GO(CH_1)
Ready
\SP.EM.PLAY(handmade-motion)
\SP.GO(CH_1)
Playing
\SP.EM.STOP(handmade-motion)
\SP.GO(CH_1)
Held
\SP.EM.DPLAY(handmade-overlay,1000,3)
\SP.GO(CH_1)
Blending
\SP.EM.DSTOP(handmade-overlay,300)
\SP.GO(CH_1)
Stopping blend
\SP.DEL(CH_1)
Removed
\END
"#,
    );
    for _ in 0..800 {
        advance(&mut rt, 1);
        if held(&rt) == "Ready" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(held(&rt), "Ready");
    let original = x(&rt);
    next(&mut rt, "Playing");
    advance(&mut rt, 14);
    assert!(x(&rt) > original + 1.);
    assert!(
        rt.inspect()["sessions"][0]["native"]["stand"][0]["timelines"]["handmade-motion"]
            .is_number()
    );
    next(&mut rt, "Held");
    let stopped = x(&rt);
    advance(&mut rt, 16);
    assert_eq!(x(&rt), stopped);
    assert!(
        rt.inspect()["sessions"][0]["native"]["stand"][0]["timelines"]["handmade-motion"].is_null()
    );
    assert!(rt.snapshot().is_err());
    next(&mut rt, "Blending");
    advance(&mut rt, 70);
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["stand"][0]["timelines"]["handmade-overlay"],
        3.
    );
    next(&mut rt, "Stopping blend");
    advance(&mut rt, 25);
    assert!(
        rt.inspect()["sessions"][0]["native"]["stand"][0]["timelines"]["handmade-overlay"]
            .is_null()
    );
    next(&mut rt, "Removed");
    assert!(rt.host.engine.layers.get(ClientId(1), 0x7960).is_none());
    assert!(rt.snapshot().is_ok());
}

#[test]
fn protection_flag_fails_closed_at_the_eris_model_boundary() {
    let temp = tempfile::tempdir().unwrap();
    let mut flagged = tile_model();
    // An intentionally forbidden envelope, not encrypted data.
    flagged[6] = 1;
    let mut rt = project(
        temp.path(),
        &flagged,
        br#"#SCENARIO_START
\SP.ST(tile,0)
\SP.GO(CH_1)
Unreachable
\END
"#,
    );
    for _ in 0..800 {
        if let Err(error) = rt.tick(16, InputFrame::default()) {
            assert!(
                format!("{error:#}").contains("unsupported non-plain ERIS PSB"),
                "{error:#}"
            );
            assert!(rt.host.engine.layers.get(ClientId(1), 0x7960).is_none());
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("expected explicit rejection of model envelope");
}

#[test]
fn authored_pcm_drives_mapped_puppet_parameter_through_eris_voice() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write(
        root,
        "data/script/UserDefine/キャラ番号・音声定義.txt",
        br#"\VO.PATH.STR("TEST_")
\VO.PATH.FOLDER("tiles/")
\VO.PATHDEF(01)
"#,
    );
    let pcm = (0..8000)
        .flat_map(|n| if n % 40 < 20 { 24000i16 } else { -24000i16 }.to_le_bytes())
        .collect::<Vec<_>>();
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + pcm.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1u16, 1].into_iter().flat_map(u16::to_le_bytes));
    wav.extend([8000u32, 16000].into_iter().flat_map(u32::to_le_bytes));
    wav.extend([2u16, 16].into_iter().flat_map(u16::to_le_bytes));
    wav.extend(b"data");
    wav.extend((pcm.len() as u32).to_le_bytes());
    wav.extend(pcm);
    write(root, "data/voice/tiles/test_0001.wav", &wav);
    let mut rt = project(
        root,
        &tile_model(),
        br#"#SCENARIO_START
\SP.ST(tile,0)
\SP.GO(CH_1)
\SP.EM.VO(handmadeSlide,1)
\SP.GO(CH_1)
\VO(TEST_0001)
Metering
\END
"#,
    );
    for _ in 0..800 {
        advance(&mut rt, 1);
        if held(&rt) == "Metering" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(held(&rt), "Metering");
    advance(&mut rt, 8);
    assert!(
        rt.inspect()["sessions"][0]["native"]["stand"][0]["voice"][1]
            .as_f64()
            .unwrap()
            > 1.
    );
    assert!(
        x(&rt) > 400.5,
        "meter reached binding but did not update the shared mesh"
    );
    advance(&mut rt, 70);
    assert_eq!(
        rt.inspect()["sessions"][0]["native"]["stand"][0]["voice"][1],
        0.
    );
    assert_eq!(x(&rt), 400.);
}
