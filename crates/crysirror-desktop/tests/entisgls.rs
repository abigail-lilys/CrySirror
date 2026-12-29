// SPDX-License-Identifier: MPL-2.0
//! Authored legacy Cotopha program. No external SDK or game files.
use std::{fs, path::Path, process::Command};

fn string(out: &mut Vec<u8>, text: &str) {
    out.extend((text.encode_utf16().count() as u32).to_le_bytes());
    out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
}

fn install(dir: &Path) {
    // Window.MessageBox("Continue?", "Test", OK_CANCEL). Taking Cancel
    // jumps past the second prompt and returns to the host.
    let mut prompt = vec![2, 0, 11, 1, 2, 0, 6];
    string(&mut prompt, "Test");
    prompt.extend([2, 0, 6]);
    string(&mut prompt, "Continue?");
    prompt.extend([2, 0, 0]);
    string(&mut prompt, "Window");
    prompt.extend([8, 2, 4, 0, 0, 0]);
    string(&mut prompt, "MessageBox");
    let mut image = prompt.clone();
    image.extend([7, 1]);
    image.extend(((prompt.len() + 1) as u32).to_le_bytes());
    image.extend(prompt);
    image.extend([1, 9, 1]);
    write_image(dir, image);
}

fn write_image(dir: &Path, image: Vec<u8>) {
    let mut table = vec![0; 8];
    table.extend(1u32.to_le_bytes());
    table.extend(0u32.to_le_bytes());
    string(&mut table, "main");
    let mut file = b"Entis\x1a\0\0\xff\xff\xff\xff\0\0\0\0Cotopha Image file".to_vec();
    file.resize(64, 0);
    for (key, body) in [(b"image   ", image), (b"function", table)] {
        file.extend(key);
        file.extend((body.len() as u64).to_le_bytes());
        file.extend(body);
    }
    fs::create_dir_all(dir.join("System")).unwrap();
    fs::write(dir.join("System/Script.csx"), file).unwrap();
}

/// Uncompressed entries. File offsets start after the EMC header.
fn raw_noa(files: &[(&str, &[u8])]) -> Vec<u8> {
    let length = 4 + files
        .iter()
        .map(|(name, _)| 41 + name.len() as u64)
        .sum::<u64>();
    let mut bytes = b"Entis\x1a\0\0\0\x04\0\x02\0\0\0\0ERISA-Archive file".to_vec();
    bytes.resize(64, 0);
    bytes.extend(b"DirEntry");
    bytes.extend(length.to_le_bytes());
    bytes.extend((files.len() as u32).to_le_bytes());
    let mut offset = length + 16;
    for &(name, content) in files {
        let size = content.len() as u64;
        bytes.extend(size.to_le_bytes());
        bytes.extend([0; 8]);
        bytes.extend(offset.to_le_bytes());
        bytes.extend([0; 12]);
        bytes.extend((name.len() as u32 + 1).to_le_bytes());
        bytes.extend(name.as_bytes());
        bytes.push(0);
        offset += 16 + size;
    }
    for &(_, content) in files {
        bytes.extend(b"filedata");
        bytes.extend((content.len() as u64).to_le_bytes());
        bytes.extend(content);
    }
    bytes
}

fn pack(dir: &Path) {
    let loose = dir.join("System/Script.csx");
    let image = fs::read(&loose).unwrap();
    fs::write(dir.join("System.noa"), raw_noa(&[("Script.csx", &image)])).unwrap();
    fs::remove_file(loose).unwrap();
}

#[test]
fn detect_cotopha_requires_the_image_description() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path());
    let detect = || {
        Command::new(env!("CARGO_BIN_EXE_crysirror"))
            .arg("play")
            .arg(dir.path())
            .arg("--detect-only")
            .output()
            .unwrap()
    };
    let out = detect();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["engine"], "EntisGLS");
    let client = &plan["project"]["clients"][0];
    assert_eq!(client["adapter"], "entisgls");
    assert_eq!(client["config"]["script"], "System/Script.csx");
    let path = dir.path().join("System/Script.csx");
    let mut bytes = fs::read(&path).unwrap();
    bytes[16] = b'X';
    fs::write(path, bytes).unwrap();
    assert!(!detect().status.success());
}

#[test]
#[ignore = "requires a GPU for the actual offscreen player"]
fn modal_result_controls_cotopha_branch() {
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    install(dir.path());
    for (key, halted) in [("enter", false), ("escape", true)] {
        if key == "escape" {
            pack(dir.path());
        }
        let track = state.path().join("track.json");
        fs::write(
            &track,
            serde_json::json!([{"frame":8,"pressed":[key]}]).to_string(),
        )
        .unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_crysirror"))
            .arg("play")
            .arg(dir.path())
            .args(["--headless", "--frames", "20", "--data-dir"])
            .arg(state.path())
            .arg("--input-track")
            .arg(track)
            .arg("--capture")
            .arg(state.path().join("out.png"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let vm = &report["runtime"]["sessions"][0]["native"];
        assert_eq!(vm["halted"], halted, "{key}: {vm}");
        assert_eq!(vm["dialog"], !halted);
    }
}

#[test]
fn explicit_loose_script_precedes_pack_and_ambiguous_packs_fail() {
    let dir = tempfile::tempdir().unwrap();
    install(dir.path());
    let loose = dir.path().join("System/Script.csx");
    let original = fs::read(&loose).unwrap();
    pack(dir.path());
    let detect = || {
        Command::new(env!("CARGO_BIN_EXE_crysirror"))
            .arg("play")
            .arg(dir.path())
            .arg("--detect-only")
            .output()
            .unwrap()
    };
    let out = detect();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["mounts"][0]["source"], "System.noa");
    assert_eq!(
        plan["project"]["clients"][0]["config"]["script"],
        "__entis/Script.csx"
    );
    fs::copy(dir.path().join("System.noa"), dir.path().join("Other.noa")).unwrap();
    assert!(!detect().status.success());
    fs::write(loose, original).unwrap();
    let out = detect();
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["mounts"], serde_json::json!([]));
}

#[test]
#[ignore = "requires a GPU for the actual offscreen player"]
fn message_reveals_during_sleep_and_clears() {
    fn integer(code: &mut Vec<u8>, value: u32) {
        code.extend([2, 0, 4]);
        code.extend(value.to_le_bytes());
    }
    fn member(code: &mut Vec<u8>, name: &str, args: u8) {
        // Load local 0 as the receiver, then discard the member result.
        code.extend([2, 1, 4, 0, 0, 0, 0, 8, 2, args + 1, 0, 0, 0]);
        string(code, name);
        code.push(1);
    }
    let mut image = vec![4];
    string(&mut image, "main");
    image.extend([0, 0, 0, 0, 0, 1, 0]);
    string(&mut image, "MessageSprite");
    string(&mut image, "line");
    integer(&mut image, 100);
    integer(&mut image, 680);
    member(&mut image, "CreateMessage", 2);
    integer(&mut image, 0);
    integer(&mut image, 60);
    member(&mut image, "SetDefaultMsgSpeed", 2);
    image.extend([2, 0, 6]);
    string(&mut image, "Cotopha text");
    member(&mut image, "OutputMessage", 1);
    integer(&mut image, 1200);
    image.extend([8, 3, 1, 0, 0, 0]);
    string(&mut image, "Sleep");
    image.push(1);
    member(&mut image, "ClearMessage", 0);
    image.extend([9, 1]);

    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    write_image(dir.path(), image);
    let capture = |frames: u32| {
        let file = state.path().join(format!("frame-{frames}.png"));
        let out = Command::new(env!("CARGO_BIN_EXE_crysirror"))
            .arg("play")
            .arg(dir.path())
            .args(["--headless", "--frames"])
            .arg(frames.to_string())
            .arg("--data-dir")
            .arg(state.path())
            .arg("--capture")
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let vm = &report["runtime"]["sessions"][0]["native"];
        assert_eq!(vm["halted"], frames == 100);
        fs::read(file).unwrap()
    };
    let partial = capture(8);
    let full = capture(50);
    let cleared = capture(100);
    assert_ne!(partial, full);
    assert_ne!(cleared, full);
    assert_ne!(cleared, partial);
}

#[test]
#[ignore = "requires a GPU for the actual offscreen player"]
fn attached_sprite_is_drawn_at_its_parent_offset() {
    fn local(code: &mut Vec<u8>, id: u8) {
        code.extend([2, 1, 4, id, 0, 0, 0]);
    }
    fn member(code: &mut Vec<u8>, id: u8, name: &str, n: u8) {
        local(code, id);
        code.extend([8, 2, n + 1, 0, 0, 0]);
        string(code, name);
        code.push(1);
    }
    fn nums(code: &mut Vec<u8>, id: u8, name: &str, args: &[u32]) {
        for n in args.iter().rev() {
            code.extend([2, 0, 4]);
            code.extend(n.to_le_bytes());
        }
        member(code, id, name, args.len() as u8);
    }
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let path = dir.path().join("Tiles");
    fs::create_dir(&path).unwrap();
    for (file, color, w, h) in [
        ("bg.png", [255u8, 0, 0, 255], 100, 60),
        ("fg.png", [0, 255, 255, 255], 32, 28),
    ] {
        image::RgbaImage::from_pixel(w, h, image::Rgba(color))
            .save(path.join(file))
            .unwrap();
    }
    let mut code = vec![4];
    string(&mut code, "main");
    code.extend(0u32.to_le_bytes());
    for (class, name) in [
        ("Window", "root"),
        ("Sprite", "bg"),
        ("Resource", "asset"),
        ("Sprite", "fg"),
    ] {
        code.extend([0, 1, 0]);
        string(&mut code, class);
        string(&mut code, name);
    }
    code.extend([2, 0, 4]);
    code.extend(600u32.to_le_bytes());
    code.extend([2, 0, 4]);
    code.extend(800u32.to_le_bytes());
    code.extend([2, 0, 11, 0, 2, 0, 6]);
    string(&mut code, "Test");
    member(&mut code, 0, "CreateDisplay", 4);
    for (id, file) in [(1, r"Tiles\bg.png"), (2, r"Tiles\fg.png")] {
        code.extend([2, 0, 6]);
        string(&mut code, file);
        member(&mut code, id, "LoadImage", 1);
    }
    local(&mut code, 2);
    member(&mut code, 3, "AttachImage", 1);
    member(&mut code, 2, "Release", 0);
    nums(&mut code, 1, "MovePosition", &[200, 150]);
    nums(&mut code, 3, "MovePosition", &[20, 10]);
    for (parent, child) in [(0, 1), (1, 3)] {
        local(&mut code, child);
        code.extend([2, 0, 11, 2]);
        member(&mut code, parent, "AddSprite", 2);
    }
    fs::write(path.join("dot.eri"), black_eri()).unwrap();
    for phase in [
        "visible", "hidden", "detached", "eri", "animated", "resized", "closed",
    ] {
        match phase {
            "hidden" => nums(&mut code, 3, "SetVisible", &[0]),
            "detached" => {
                nums(&mut code, 3, "SetVisible", &[1]);
                local(&mut code, 3);
                member(&mut code, 1, "DetachSprite", 1);
            }
            "eri" => {
                code.extend([2, 0, 6]);
                string(&mut code, "Tiles/dot.eri");
                member(&mut code, 3, "LoadImage", 1);
                local(&mut code, 3);
                code.extend([2, 0, 11, 2]);
                member(&mut code, 1, "AddSprite", 2);
            }
            "animated" => nums(&mut code, 3, "BeginAnimation", &[1, 0, 100]),
            "resized" => nums(&mut code, 0, "ChangeDisplaySize", &[960, 540]),
            "closed" => member(&mut code, 0, "CloseDisplay", 0),
            _ => {}
        }
        let mut program = code.clone();
        program.extend([2, 0, 4]);
        program.extend(60_000u32.to_le_bytes());
        program.extend([8, 3, 1, 0, 0, 0]);
        string(&mut program, "Sleep");
        program.extend([1, 9, 1]);
        write_image(dir.path(), program);
        let capture = state.path().join(format!("{phase}.png"));
        let out = Command::new(env!("CARGO_BIN_EXE_crysirror"))
            .arg("play")
            .arg(dir.path())
            .args(["--headless", "--frames", "60", "--data-dir"])
            .arg(state.path())
            .arg("--capture")
            .arg(&capture)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{phase}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let vm = &report["runtime"]["sessions"][0]["native"];
        let expected = match phase {
            "closed" => 0,
            "detached" => 2,
            _ => 3,
        };
        assert_eq!(vm["layers"], expected, "{phase} {vm}");
        let frame = image::open(capture).unwrap().to_rgb8();
        if phase == "resized" {
            assert_eq!(frame.dimensions(), (960, 540));
            assert_eq!(vm["canvas"], serde_json::json!([960, 540]));
        }
        let back = if phase == "closed" {
            [0, 0, 0]
        } else {
            [255, 0, 0]
        };
        assert_eq!(frame.get_pixel(25, 20).0, [0, 0, 0], "{phase}");
        assert_eq!(frame.get_pixel(205, 155).0, back, "{phase}");
        let front = if phase == "visible" {
            [0, 255, 255]
        } else {
            back
        };
        assert_eq!(frame.get_pixel(228, 170).0, front, "{phase}");
        if matches!(phase, "eri" | "animated") {
            let dot = report["runtime"]["engine"]["layers"]["clients"]["1"]
                .as_object()
                .unwrap()
                .values()
                .find(|l| l["paint"]["asset"] == "Tiles/dot.eri")
                .unwrap();
            let uv = if phase == "eri" {
                [0., 0.5, 1., 1.]
            } else {
                [0., 0., 1., 0.5]
            };
            assert_eq!(dot["uv"], serde_json::json!(uv), "{phase}");
            assert_eq!(frame.get_pixel(220, 160).0, [0, 0, 0]);
            assert_eq!(frame.get_pixel(221, 160).0, back);
            assert_eq!(frame.get_pixel(220, 161).0, back);
        }
    }
}

// Two copies of the one-pixel grayscale fixture from the shared arc decoder.
// The reverse sequence exercises both UV bands even with identical colors.
fn black_eri() -> Vec<u8> {
    fn section(name: &[u8; 8], data: &[u8]) -> Vec<u8> {
        let mut b = name.to_vec();
        b.extend((data.len() as u64).to_le_bytes());
        b.extend(data);
        b
    }
    let mut info = Vec::new();
    for v in [0x20100u32, 0x03020000, u32::MAX, 2, 1, u32::MAX, 8] {
        info.extend(v.to_le_bytes());
    }
    info.extend([0; 24]);
    info.extend(1u32.to_le_bytes());
    info.extend([0; 12]);
    let mut b = b"Entis\x1a\0\0\0\x01\0\x03\0\0\0\0Entis Rasterized Image".to_vec();
    b.resize(0x40, 0);
    let fields = |words: &[u32]| {
        words
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>()
    };
    let mut header = section(b"FileHdr ", &fields(&[0x20100, 1, 0, 2, 100]));
    header.extend(section(b"ImageInf", &info));
    header.extend(section(b"Sequence", &fields(&[1, 1, 0, 1])));
    b.extend(section(b"Header  ", &header));
    let frame = section(b"ImageFrm", &[8, 0, 0, 8, 0x28]);
    b.extend(section(b"Stream  ", &frame.repeat(2)));
    b
}

#[test]
#[ignore = "requires a GPU for the actual offscreen player"]
fn missing_image_returns_failure_to_cotopha() {
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let mut image = vec![2, 0, 6];
    string(&mut image, "missing.png");
    image.extend([2, 0, 0]);
    string(&mut image, "Resource");
    image.extend([8, 2, 2, 0, 0, 0]);
    string(&mut image, "LoadImage");
    // A non-zero return must skip the deliberately invalid opcode.
    image.extend([7, 1, 1, 0, 0, 0, 0xff, 9, 1]);
    write_image(dir.path(), image);
    let out = Command::new(env!("CARGO_BIN_EXE_crysirror"))
        .arg("play")
        .arg(dir.path())
        .args(["--headless", "--frames", "60", "--data-dir"])
        .arg(state.path())
        .arg("--capture")
        .arg(state.path().join("frame.png"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let vm = &report["runtime"]["sessions"][0]["native"];
    assert_eq!(vm["halted"], true, "{vm}");
    assert_eq!(vm["layers"], 0);
}

#[test]
#[ignore = "requires a GPU for the actual offscreen player"]
fn indexed_input_filter_loads_xml_and_resumes_on_a_host_key() {
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let mut image = vec![4];
    string(&mut image, "main");
    image.extend(0u32.to_le_bytes());
    for (i, local) in ["mapping", "received"].iter().enumerate() {
        image.extend([0, 1, 9, i as u8, 0, 0, 0]);
        string(&mut image, local);
    }
    let local = |out: &mut Vec<u8>, index| out.extend([2, 1, 4, index, 0, 0, 0]);
    let call = |out: &mut Vec<u8>, method: &str, argc| {
        local(out, 0);
        out.extend([8, 2, argc, 0, 0, 0]);
        string(out, method);
        out.push(1);
    };
    image.extend([2, 0, 6]);
    string(&mut image, "$(CURRENT)\\filter.xml");
    call(&mut image, "LoadInputFilter", 2);
    image.extend([2, 0, 11, 0]);
    call(&mut image, "OpenFilter", 2);
    image.extend([2, 0, 11, 4]);
    call(&mut image, "FlushInputQueue", 2);
    image.extend([2, 0, 11, 255]);
    local(&mut image, 1);
    call(&mut image, "GetInputEvent", 3);
    local(&mut image, 1);
    image.extend([10, 6]);
    string(&mut image, "strCommand");
    image.extend([8, 2, 1, 0, 0, 0]);
    string(&mut image, "GetLength");
    // An unmapped event has no command. Never execute the invalid opcode.
    image.extend([7, 1, 1, 0, 0, 0, 255, 9, 1]);
    write_image(dir.path(), image);
    let path = dir.path().join("System/Script.csx");
    let mut file = fs::read(&path).unwrap();
    let mut classes = 2u32.to_le_bytes().to_vec();
    for name in ["InputFilter", "InputEvent"] {
        string(&mut classes, name);
    }
    for name in ["InputFilter", "InputEvent"] {
        let native = name == "InputFilter";
        classes.extend((if native { 1u32 << 31 } else { 0 }).to_le_bytes());
        string(&mut classes, name);
        string(&mut classes, name);
        classes.extend([0; 8]);
        classes.extend((if native { 0u32 } else { 4 }).to_le_bytes());
        if !native {
            for field in ["idType", "iDevNum", "iKeyNum", "strCommand"] {
                string(&mut classes, field);
                classes.extend([0; 4]);
                if field == "strCommand" {
                    classes.extend(6u32.to_le_bytes());
                    string(&mut classes, "");
                } else {
                    classes.extend(4u32.to_le_bytes());
                    classes.extend([0; 8]);
                }
            }
        }
        classes.extend([0; 8]);
    }
    file.extend(b"classinf");
    file.extend((classes.len() as u64).to_le_bytes());
    file.extend(classes);
    fs::write(path, file).unwrap();
    fs::write(dir.path().join("filter.xml"),r#"<filter><key_assign><input device="keyboard" key="code:13"/><output device="command" command="continue"/></key_assign></filter>"#).unwrap();
    let track = state.path().join("input.json");
    fs::write(&track, r#"[{"frame":12,"pressed":["enter"]}]"#).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_crysirror"))
        .arg("play")
        .arg(dir.path())
        .args(["--headless", "--frames", "26", "--data-dir"])
        .arg(state.path())
        .arg("--input-track")
        .arg(track)
        .arg("--capture")
        .arg(state.path().join("screen.png"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["runtime"]["sessions"][0]["native"]["halted"], true);
}

#[test]
#[ignore = "requires the actual offscreen player and mixer"]
fn sound_resource_loads_a_generated_pcm_pulse_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36u32 + 96000).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    bytes.extend([1, 0, 1, 0]);
    bytes.extend(48000u32.to_le_bytes());
    bytes.extend(96000u32.to_le_bytes());
    bytes.extend([2, 0, 16, 0]);
    bytes.extend(b"data");
    bytes.extend(96000u32.to_le_bytes());
    for i in 0..48000 {
        let sample: i16 = if i % 97 == 0 { 4096 } else { 0 };
        bytes.extend(sample.to_le_bytes());
    }
    fs::write(dir.path().join("test.wav"), bytes).unwrap();
    let mut b = vec![4];
    string(&mut b, "main");
    b.extend([0, 0, 0, 0, 0, 1, 0]);
    string(&mut b, "Resource");
    string(&mut b, "voice");
    let member = |b: &mut Vec<u8>, n: u8, method: &str| {
        b.extend([2, 1, 4, 0, 0, 0, 0, 8, 2, n + 1, 0, 0, 0]);
        string(b, method);
        // A non-zero return falls through to a deliberately invalid opcode.
        b.extend([7, 0, 1, 0, 0, 0, 0xff]);
    };
    b.extend([2, 0, 6]);
    string(&mut b, "test.wav");
    member(&mut b, 1, "LoadSound");
    member(&mut b, 0, "Play");
    for ms in [240u32, 800] {
        b.extend([2, 0, 4]);
        b.extend(ms.to_le_bytes());
        b.extend([8, 3, 1, 0, 0, 0]);
        string(&mut b, "Sleep");
        b.push(1);
        if ms == 240 {
            member(&mut b, 0, "Stop");
        }
    }
    b.extend([9, 1]);
    write_image(dir.path(), b);
    let out = state.path().join("mix.wav");
    let run = Command::new(env!("CARGO_BIN_EXE_crysirror"))
        .arg("play")
        .arg(dir.path())
        .args(["--headless", "--frames", "50", "--data-dir"])
        .arg(state.path())
        .env("CRYSIRROR_HEADLESS_PCM_WAV", &out)
        .env("CRYSIRROR_HEADLESS_PCM_RANGE", "1:48")
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let mix = fs::read(out).unwrap();
    let pcm = &mix[44..];
    assert!(
        pcm[..768 * 4 * 20].iter().any(|&b| b != 0),
        "missing playback"
    );
    assert!(
        pcm[768 * 4 * 35..].iter().all(|&b| b == 0),
        "failed to stop"
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn cotopha_context_resumes_after_save_on_second_boot() {
    context_roundtrip(false);
}

#[test]
#[ignore = "requires a GPU adapter"]
fn nested_cotopha_context_returns_to_the_caller_after_restart() {
    context_roundtrip(true);
}

fn context_roundtrip(nested: bool) {
    fn call(code: &mut Vec<u8>, name: &str, n: u8) {
        code.extend([2, 1, 4, 0, 0, 0, 0, 8, 2, n + 1, 0, 0, 0]);
        string(code, name);
    }
    fn path(code: &mut Vec<u8>) {
        code.extend([2, 0, 6]);
        string(code, "slot.dat");
    }
    fn check(code: &mut Vec<u8>) {
        code.extend([7, 0, 1, 0, 0, 0, 0xff]);
    }
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let mut code = vec![4];
    string(&mut code, "main");
    code.extend([0; 4]);
    code.extend([0, 1, 0]);
    string(&mut code, "File");
    string(&mut code, "file");
    path(&mut code);
    call(&mut code, "IsExisting", 1);
    code.extend([7, 1]);
    let jump = code.len();
    code.extend([0; 4]);
    code.extend([2, 0, 11, 5]);
    path(&mut code);
    call(&mut code, "Open", 2);
    check(&mut code);
    // A transient sprite must leave scope before saving the root frame.
    image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 100, 50, 255]))
        .save(dir.path().join("preview.png"))
        .unwrap();
    code.push(4);
    string(&mut code, "preview");
    code.extend([0; 4]);
    code.extend([0, 1, 0]);
    string(&mut code, "Sprite");
    string(&mut code, "src");
    code.extend([2, 0, 6]);
    string(&mut code, "preview.png");
    code.extend([2, 1, 6]);
    string(&mut code, "src");
    code.extend([8, 2, 2, 0, 0, 0]);
    string(&mut code, "LoadImage");
    check(&mut code);
    code.extend([2, 0, 11, 8, 2, 0, 11, 16, 2, 1, 6]);
    string(&mut code, "src");
    code.extend([2, 1, 6]);
    string(&mut code, "file");
    code.extend([8, 2, 4, 0, 0, 0]);
    string(&mut code, "SaveThumbnailImage");
    check(&mut code);
    code.push(5);
    if nested {
        // ExCall File into a child frame. On reload the child must
        // return to this exact caller, past the saved branch.
        code.extend([2, 1, 4, 0, 0, 0, 0, 17, 1, 0, 0, 0, 0, 4]);
        let start = (code.len() + 6) as u32;
        code.extend(start.to_le_bytes());
        code.extend([9, 1]);
        code.push(4);
        string(&mut code, "store");
        code.extend(1u32.to_le_bytes());
        code.push(1);
        string(&mut code, "file");
        code.extend([0, 1, 2]);
        string(&mut code, "entries");
        code.extend([2, 0, 11, 33, 2, 1, 4, 1, 0, 0, 0, 8, 2, 2, 0, 0, 0]);
        string(&mut code, "Push");
        code.push(1);
    }
    code.extend([2, 0, 6]);
    string(&mut code, "Slot 1");
    call(&mut code, "SaveContext", 1);
    check(&mut code);
    if nested {
        code.extend([2, 1, 4, 1, 0, 0, 0, 8, 2, 1, 0, 0, 0]);
        string(&mut code, "Pop");
        code.extend([2, 0, 11, 33, 14, 0]);
        check(&mut code);
    }
    code.extend([9, 1]);
    let delta = (code.len() - jump - 4) as u32;
    code[jump..jump + 4].copy_from_slice(&delta.to_le_bytes());
    path(&mut code);
    call(&mut code, "Open", 1);
    check(&mut code);
    code.extend([0, 1, 6]);
    string(&mut code, "caption");
    code.extend([2, 1, 4, 1, 0, 0, 0]);
    call(&mut code, "LoadContextTitle", 1);
    check(&mut code);
    code.extend([2, 1, 4, 1, 0, 0, 0, 2, 0, 6]);
    string(&mut code, "Slot 1");
    code.extend([14, 0]);
    check(&mut code);
    call(&mut code, "LoadContext", 0);
    // Falling through means the saved instruction pointer was not restored.
    code.push(0xff);
    write_image(dir.path(), code);
    let mut counts = vec![];
    for _ in 0..2 {
        let out = Command::new(env!("CARGO_BIN_EXE_crysirror"))
            .arg("play")
            .arg(dir.path())
            .args(["--headless", "--frames", "60", "--data-dir"])
            .arg(state.path())
            .arg("--capture")
            .arg(state.path().join("frame.png"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let vm = &report["runtime"]["sessions"][0]["native"];
        assert_eq!(vm["halted"], true, "{vm}");
        counts.push(vm["instructions"].as_u64().unwrap());
    }
    fn find_slot(root: &Path) -> Option<Vec<u8>> {
        for f in fs::read_dir(root).ok()? {
            let f = f.ok()?;
            if f.file_type().ok()?.is_dir() {
                if let Some(data) = find_slot(&f.path()) {
                    return Some(data);
                }
            } else if f.file_name() == "slot.dat" {
                return fs::read(f.path()).ok();
            }
        }
        None
    }
    let data = find_slot(state.path()).expect("missing save");
    let n = u32::from_le_bytes(data[2..6].try_into().unwrap()) as usize;
    assert!(data[n..].starts_with(b"Entis"));
    let thumb = image::load_from_memory(&data[..n]).unwrap().to_rgb8();
    assert_eq!(thumb.dimensions(), (16, 8));
    assert_eq!(thumb.get_pixel(7, 4).0, [200, 100, 50]);
    assert_ne!(counts[0], counts[1], "second boot repeated save branch");
}

#[test]
#[ignore = "requires a GPU adapter"]
fn mutable_sprite_and_movie_are_presented_by_the_player() {
    fn reference(b: &mut Vec<u8>, i: u8) {
        b.extend([2, 1, 4, i, 0, 0, 0]);
    }
    fn call(b: &mut Vec<u8>, i: u8, name: &str, n: u8) {
        reference(b, i);
        b.extend([8, 2, n + 1, 0, 0, 0]);
        string(b, name);
        if name == "IsMoviePlaying" {
            b.extend([7, 1, 1, 0, 0, 0, 0xff]);
        } else if matches!(name, "OpenMovie" | "PlayMovie" | "DrawImage") {
            b.extend([7, 0, 1, 0, 0, 0, 0xff]);
        } else {
            b.push(1);
        }
    }
    fn int(b: &mut Vec<u8>, i: u32) {
        b.extend([2, 0, 4]);
        b.extend(i.to_le_bytes());
    }
    fn literal(b: &mut Vec<u8>, s: &str) {
        b.extend([2, 0, 6]);
        string(b, s);
    }
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("movie.ogv"),
        include_bytes!("../../crysirror-video/tests/fixtures/colour-grid.ogv"),
    )
    .unwrap();
    image::RgbaImage::from_pixel(48, 48, image::Rgba([0, 255, 255, 255]))
        .save(dir.path().join("dot.png"))
        .unwrap();
    let mut code = vec![4];
    string(&mut code, "main");
    code.extend([0; 4]);
    for (class, name) in [
        ("Window", "window"),
        ("Sprite", "src"),
        ("Sprite", "dst"),
        ("SpriteParam", "param"),
        ("MovieSprite", "movie"),
    ] {
        code.extend([0, 1, 0]);
        string(&mut code, class);
        string(&mut code, name);
    }
    let b = &mut code;
    for v in [600, 800, 0] {
        int(b, v);
    }
    literal(b, "Test");
    call(b, 0, "CreateDisplay", 4);
    literal(b, "dot.png");
    call(b, 1, "LoadImage", 1);
    for v in [80, 80, 0] {
        int(b, v);
    }
    call(b, 2, "CreateSprite", 3);
    reference(b, 3);
    reference(b, 1);
    call(b, 2, "DrawImage", 2);
    call(b, 1, "Release", 0);
    literal(b, "movie.ogv");
    call(b, 4, "OpenMovie", 1);
    call(b, 4, "PlayMovie", 0);
    call(b, 4, "IsMoviePlaying", 0);
    for (i, x) in [(2, 100), (4, 300)] {
        int(b, 100);
        int(b, x);
        call(b, i, "MovePosition", 2);
        reference(b, i);
        int(b, 2);
        call(b, 0, "AddSprite", 2);
    }
    int(b, 60000);
    b.extend([8, 3, 1, 0, 0, 0]);
    string(b, "Sleep");
    b.extend([1, 9, 1]);
    write_image(dir.path(), code);
    let mut defs = 2u32.to_le_bytes().to_vec();
    for name in ["Point", "SpriteParam"] {
        string(&mut defs, name);
    }
    for (class, fields) in [
        ("Point", &["x", "y"][..]),
        (
            "SpriteParam",
            &[
                "ptDstPos",
                "ptRevCenter",
                "nFlags",
                "rHorzUnit",
                "rVertUnit",
                "rRevAngle",
                "nTransparency",
            ][..],
        ),
    ] {
        defs.extend([0; 4]);
        string(&mut defs, class);
        string(&mut defs, class);
        defs.extend([0; 8]);
        defs.extend((fields.len() as u32).to_le_bytes());
        for &name in fields {
            string(&mut defs, name);
            defs.extend([0; 4]);
            if name.starts_with("pt") {
                defs.extend([0; 4]);
                string(&mut defs, "Point");
            } else {
                defs.extend(4u32.to_le_bytes());
                defs.extend(i64::from(name.ends_with("Unit")).to_le_bytes());
            }
        }
        defs.extend([0; 8]);
    }
    let script = dir.path().join("System/Script.csx");
    let mut file = fs::read(&script).unwrap();
    file.extend(b"classinf");
    file.extend((defs.len() as u64).to_le_bytes());
    file.extend(defs);
    fs::write(script, file).unwrap();
    let capture = state.path().join("picture.png");
    let out = Command::new(env!("CARGO_BIN_EXE_crysirror"))
        .arg("play")
        .arg(dir.path())
        .args(["--headless", "--frames", "24", "--data-dir"])
        .arg(state.path())
        .arg("--capture")
        .arg(&capture)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let frame = image::open(capture).unwrap().to_rgb8();
    assert_eq!(frame.get_pixel(118, 118).0, [0, 255, 255]);
    assert_ne!(frame.get_pixel(118, 118), frame.get_pixel(172, 172));
    assert!(
        (302..330).any(|x| (102..130).any(|y| frame.get_pixel(x, y).0.iter().any(|&c| c > 80))),
        "movie is black"
    );
}

#[test]
#[ignore = "requires a GPU adapter"]
fn execute_operates_on_shared_data_through_the_player() {
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let mut code = vec![];
    for expr in [
        r#"table.items.Push("entry")"#,
        r#"table.items[0].GetLength() == 5 ? 42 : 0"#,
    ] {
        code.extend([2, 0, 6]);
        string(&mut code, expr);
        code.extend([8, 2, 1, 0, 0, 0]);
        string(&mut code, "Execute");
        if expr.starts_with("table.items.Push") {
            code.push(1);
        }
    }
    // The error opcode runs if the returned value differs from 42.
    code.extend([2, 0, 11, 42, 14, 0, 7, 0, 1, 0, 0, 0, 0xff, 9, 1]);
    write_image(dir.path(), code);
    let path = dir.path().join("System/Script.csx");
    let mut bytes = fs::read(&path).unwrap();
    let mut data = 1u32.to_le_bytes().to_vec();
    string(&mut data, "table");
    data.extend(1u32.to_le_bytes());
    string(&mut data, "items");
    data.extend(2u32.to_le_bytes());
    data.extend(0u32.to_le_bytes());
    bytes.extend(b"data    ");
    bytes.extend((data.len() as u64).to_le_bytes());
    bytes.extend(data);
    fs::write(path, bytes).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_crysirror"))
        .arg("play")
        .arg(dir.path())
        .args(["--headless", "--frames", "12", "--data-dir"])
        .arg(state.path())
        .arg("--capture")
        .arg(state.path().join("end.png"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["runtime"]["sessions"][0]["native"]["halted"], true);
}

#[test]
#[ignore = "requires a GPU for the actual offscreen player"]
fn frontmost_form_button_survives_an_opaque_background_declared_last() {
    let dir = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let xml = br#"<skin>
        <resource><image id="sheet" src="sheet.png"/></resource>
        <declare_style><style id="action"><normal image="sheet:RECT(0,0,64,64)"/></style></declare_style>
        <page id="menu" width="960" height="540">
            <button id="go" x="820" y="200" width="64" height="64" style="action"/>
            <image id="background" rsrc="sheet:RECT(64,0,64,64)"/>
        </page></skin>"#;
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_fn(128, 64, |x, _| {
        image::Rgba(if x < 64 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        })
    })
    .write_to(&mut png, image::ImageFormat::Png)
    .unwrap();
    fs::write(
        dir.path().join("ui.noa"),
        raw_noa(&[("system.inf", xml), ("sheet.png", png.get_ref())]),
    )
    .unwrap();

    let mut b = vec![4];
    string(&mut b, "main");
    b.extend([0; 4]);
    for (class, name) in [("Window", "window"), ("Sprite", "page")] {
        b.extend([0, 1, 0]);
        string(&mut b, class);
        string(&mut b, name);
    }
    b.extend([0, 1, 9, 0, 0, 0, 0]);
    string(&mut b, "manager");
    let local = |b: &mut Vec<u8>, id| b.extend([2, 1, 4, id, 0, 0, 0]);
    let call = |b: &mut Vec<u8>, id, method: &str, count: u8| {
        local(b, id);
        b.extend([8, 2, count + 1, 0, 0, 0]);
        string(b, method);
        b.push(1);
    };
    call(&mut b, 0, "CreateDisplay", 0);
    b.extend([2, 0, 6]);
    string(&mut b, "ui.noa");
    call(&mut b, 2, "LoadResource", 1);
    b.extend([2, 0, 6]);
    string(&mut b, "menu");
    local(&mut b, 1);
    call(&mut b, 2, "CreateFormPage", 2);
    local(&mut b, 1);
    b.extend([2, 0, 11, 0]);
    call(&mut b, 0, "AddSprite", 2);
    b.extend([2, 0, 4]);
    b.extend(60000u32.to_le_bytes());
    b.extend([8, 3, 1, 0, 0, 0]);
    string(&mut b, "Sleep");
    b.extend([1, 9, 1]);
    write_image(dir.path(), b);
    let script = dir.path().join("System/Script.csx");
    let mut file = fs::read(&script).unwrap();
    let mut classes = 1u32.to_le_bytes().to_vec();
    string(&mut classes, "ResourceManager");
    classes.extend((1u32 << 31).to_le_bytes());
    string(&mut classes, "ResourceManager");
    string(&mut classes, "ResourceManager");
    classes.extend([0; 20]);
    file.extend(b"classinf");
    file.extend((classes.len() as u64).to_le_bytes());
    file.extend(classes);
    fs::write(script, file).unwrap();
    let capture = state.path().join("menu.png");
    let out = Command::new(env!("CARGO_BIN_EXE_crysirror"))
        .arg("play")
        .arg(dir.path())
        .args(["--headless", "--frames", "60", "--data-dir"])
        .arg(state.path())
        .arg("--capture")
        .arg(&capture)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let frame = image::open(capture).unwrap().to_rgb8();
    assert_eq!(frame.dimensions(), (960, 540));
    assert_eq!(frame.get_pixel(600, 232).0, [0, 0, 255]);
    assert_eq!(frame.get_pixel(852, 232).0, [255, 0, 0]);
}

#[test]
fn gds1_detection_checks_version_and_keeps_installed_spelling() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Demo.GDE");
    let mut header = b"Entis\x1a\0\0\0\x01\0\xff\0\0\0\0Game Development System Execute-File\0".to_vec();
    header.resize(64, 0);
    fs::write(&file, &header).unwrap();
    let detect = || {
        Command::new(env!("CARGO_BIN_EXE_crysirror"))
            .arg("play")
            .arg(dir.path())
            .arg("--detect-only")
            .output()
            .unwrap()
    };
    assert!(!detect().status.success());
    fs::write(dir.path().join("EGLD1.Exe"), []).unwrap();
    let out = detect();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let plan: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let client = &plan["project"]["clients"][0];
    assert_eq!(client["adapter"], "entisgds");
    assert_eq!(client["config"]["script"], "Demo.GDE");
    assert_eq!(client["config"]["codec"], "EGLD1.Exe");
    header[9] = 2;
    fs::write(&file, header).unwrap();
    assert!(!detect().status.success());
}
