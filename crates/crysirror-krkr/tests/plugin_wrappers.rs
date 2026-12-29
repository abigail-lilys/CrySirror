// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. A copy is available at https://mozilla.org/MPL/2.0/.
//! lzfs / yuzuex wrapper media, getLangName and the option-only plug-ins.
//! Self-authored fixtures only.
use crysirror_core::service::InputFrame;
use crysirror_runtime::{AdapterRegistry, Runtime};
use serde_json::json;
use std::io::Write;

fn run(files: &[(&str, Vec<u8>)], config: serde_json::Value, marker: &str) {
    run_with(files, config, marker, false)
}

/// `presenter` enables the shared canvas capture so layer pixels drawn by
/// canvas operations can be read back.
/// Test presenter: straight-alpha source-over of solid and nearest-sampled
/// image layers, in request order (no transforms, clips or opacity).
fn raster(
    request: &crysirror_scene::canvas::MaterializeRequest,
    assets: &mut crysirror_runtime::assets::Assets,
) -> std::sync::Arc<dyn crysirror_core::service::AssetReader> {
    use crysirror_scene::layer::Paint;
    let [w, h] = request.size;
    let mut out = vec![0u8; (w * h * 4) as usize];
    for layer in request.layers.iter() {
        let [x0, y0, rw, rh] = layer.rect;
        let (image, solid) = match &layer.paint {
            Paint::Solid { color } => (None, *color),
            Paint::Image { asset, .. } => {
                (Some(assets.surface(crysirror_core::state::ClientId(request.client), asset).unwrap().clone()), [0; 4])
            }
            other => panic!("test presenter paint {other:?}"),
        };
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 + 0.5 - x0, y as f32 + 0.5 - y0);
                if fx < 0. || fy < 0. || fx >= rw || fy >= rh {
                    continue;
                }
                let src = match &image {
                    None => solid,
                    Some(s) => {
                        let (sx, sy) = ((fx / rw * s.width as f32) as u32, (fy / rh * s.height as f32) as u32);
                        let i = ((sy * s.width + sx) * 4) as usize;
                        s.rgba[i..i + 4].try_into().unwrap()
                    }
                };
                let d = &mut out[((y * w + x) * 4) as usize..][..4];
                let a = u32::from(src[3]);
                for c in 0..3 {
                    d[c] = ((u32::from(src[c]) * a + u32::from(d[c]) * (255 - a)) / 255) as u8;
                }
                d[3] = (a + u32::from(d[3]) * (255 - a) / 255) as u8;
            }
        }
    }
    std::sync::Arc::new(crysirror_core::service::MemoryAssetReader(std::sync::Arc::from(out)))
}

fn run_with(files: &[(&str, Vec<u8>)], config: serde_json::Value, marker: &str, presenter: bool) {
    let temp = tempfile::tempdir().unwrap();
    let assets = temp.path().join("game");
    for (name, bytes) in files {
        let path = assets.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let mut config = config;
    config["canvas"] = json!([64, 64]);
    let project = serde_json::from_value(json!({"schema":2,"name":"wrappers",
        "content_revision":"1","assets":"game","canvas":[64,64],
        "clients":[{"name":"game","game":"authored","adapter":"krkr","config":config}]}))
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let mut rt = Runtime::with_asset_root(project, &assets, &temp.path().join("state"), registry).unwrap();
    rt.set_canvas_image_presenter(presenter);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        rt.tick(1, InputFrame::default()).unwrap();
        if presenter {
            rt.prepare_canvas_images(|request, assets| Ok(Some(raster(request, assets)))).unwrap();
        }
        let info = rt.inspect();
        if info["sessions"][0]["native"]["log_tail"].to_string().contains(marker) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "{info}");
        std::thread::yield_now();
    }
}

#[test]
fn lzfs_serves_frames_decoded_and_other_files_raw() {
    let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::new());
    encoder.write_all("packed text 圧縮".as_bytes()).unwrap();
    let packed = encoder.finish().unwrap();
    run(
        &[
            ("data/packed.txt", packed),
            ("data/plain.txt", "plain text".as_bytes().to_vec()),
            (
                "startup.tjs",
                r#"
                var missing = false;
                try { Storages.getFullPath("lzfs://./x"); } catch(e) { missing = true; }
                if (!missing) throw "lzfs before link";
                Plugins.link("lzfs.dll");
                Storages.addAutoPath("data/");
                if (!Storages.isExistentStorage("lzfs://./packed.txt")) throw "lzfs miss";
                if ([].load("lzfs://./packed.txt")[0] !== "packed text 圧縮") throw "not decoded";
                if ([].load("lzfs://./plain.txt")[0] !== "plain text") throw "not raw";
                if (Storages.isExistentStorage("lzfs://./absent.txt")) throw "invented file";
                Debug.message("lzfs passed");
            "#
                .as_bytes()
                .to_vec(),
            ),
        ],
        json!({}),
        "lzfs passed",
    );
}

#[test]
fn local_steam_startup_requires_the_selected_application() {
    run(&[("startup.tjs", br#"
        Plugins.link("krkrsteam.dll");
        if (Steam.initialized !== 0 || Steam.initializeSteamAPI() !== 0) throw "early init";
        if (Steam.restartAppIfNecessary(-1) !== 0 || Steam.initializeSteamAPI() !== 0) throw "invalid app";
        if (Steam.restartAppIfNecessary(100) !== 0 || Steam.initializeSteamAPI() !== 0) throw "wrong app";
        if (Steam.restartAppIfNecessary(101) !== 0) throw "local restart";
        if (Steam.initializeSteamAPI() !== 1 || Steam.initialized !== 1) throw "local init";
        if (Steam.initializeSteamAPI() !== 1 || Steam.cloudEnabled !== 0) throw "local state";
        Debug.message("local Steam initialized");
    "#.to_vec())], json!({"offline_steam_app_id": 101}), "local Steam initialized");
}

#[test]
fn proxy_media_maps_exact_lowercased_keys_through_auto_paths() {
    run(
        &[
            ("plugin/target.txt", b"target".to_vec()),
            (
                "startup.tjs",
                br#"
                Plugins.link("yuzuex.dll");
                if (typeof global.ProxyStorageMap != "Object") throw "map absent";
                ProxyStorageMap["./alias.txt"] = System.exePath + "plugin/target.txt";
                ProxyStorageMap["./thumb/a"] = <% 00 01 %>;
                Storages.addAutoPath("proxy://./");
                if ([].load("proxy://./ALIAS.txt")[0] !== "target") throw "proxy read";
                if ([].load("alias.txt")[0] !== "target") throw "auto path";
                if (Storages.isExistentStorage("proxy://./thumb/a")) throw "octet mapped";
                if (Storages.isExistentStorage("proxy://./absent")) throw "absent mapped";
                Debug.message("proxy passed");
            "#
                .to_vec(),
            ),
        ],
        json!({}),
        "proxy passed",
    );
}

#[test]
fn lang_name_follows_configured_locale_and_option_plugins_link() {
    run(
        &[(
            "startup.tjs",
            br#"
            Plugins.link("getLangName.dll");
            if (System.getCurrentUILangName() !== "ja") throw "ui " + System.getCurrentUILangName();
            if (System.getCurrentLocaleName() !== "ja-JP") throw "locale";
            Plugins.link("kagexopt.dll");
            Plugins.link("wuopus.dll");
            if (Plugins.getStatus("kagexopt.dll").kind != "engine_facade") throw "kagexopt";
            Debug.message("lang passed");
        "#
            .to_vec(),
        )],
        json!({"locale": "ja_JP.UTF-8"}),
        "lang passed",
    );
}

fn wav(samples: &[i16], rate: u32) -> Vec<u8> {
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

#[test]
fn get_sample_reads_the_playing_window() {
    // A constant positive level, then silence: the reference average of the
    // non-negative samples is the level itself.
    let samples: Vec<i16> = (0..44100 * 4).map(|i| if i % 2 == 0 { 1000 } else { -1000 }).collect();
    run(
        &[
            ("voice.wav", wav(&samples, 44100)),
            (
                "startup.tjs",
                br#"
                Plugins.link("getSample.dll");
                var w = new WaveSoundBuffer(null);
                if (w.getSample() !== 0) throw "stopped buffer has samples";
                if (w.sampleCount !== 100 || w.sampleAhead !== 0) throw "defaults";
                WaveSoundBuffer.setDefaultCounts(50);
                var w2 = new WaveSoundBuffer(null);
                if (w2.sampleCount !== 50) throw "static default";
                w.open("voice.wav");
                w.play();
                var t = new Timer(function() {
                    var level = w.getSample(64);
                    var peak = w.sampleValue;
                    if (level == 0) return;
                    if (level !== 1000) throw "level " + level;
                    if (Math.abs(peak - (1000.0/32768)*(1000.0/32768)) > 1e-9) throw "peak " + peak;
                    t.enabled = false;
                    Debug.message("getSample passed");
                }, "");
                t.interval = 1;
                t.enabled = true;
            "#
                .to_vec(),
            ),
        ],
        json!({}),
        "getSample passed",
    );
}

#[test]
fn launcher_draw_device_and_compat_plugins_report_their_profiles() {
    run(
        &[(
            "startup.tjs",
            br#"
            var w = new Window();
            w.visible = false;
            w.fullScreen = true;
            if (!w.visible) throw "entering fullscreen must show the output window";
            w.visible = false;
            w.fullScreen = true;
            if (w.visible) throw "assigning the same mode must preserve visibility";
            w.fullScreen = false;
            if (!w.visible) throw "leaving fullscreen must show the output window";
            Plugins.link("k2compat.dll");
            var hits = 0;
            w.onMouseDown = function(x, y, b, s) { if (x == 3 && y == 4) hits++; };
            var tm = new Window.TouchMouse(w);
            if (tm.enabled !== 0) throw "touch default";
            tm.enabled = true;
            tm.onTouchMouseDown(3, 4, 0, 0);
            if (hits != 1) throw "touch forward";
            var owner = new System.ModelessOwnerWindow();
            owner.show(true);
            owner.stayOnTop = true;
            if (owner.stayOnTop !== 1) throw "owner";
            Plugins.link("dmmcloud.dll");
            if ((new DMMCloud()).open_store("x") !== 0) throw "dmm";
            Plugins.link("krkrsteam.dll");
            if (Steam.requestInitialize() !== 0 || Steam.initialized !== 0) throw "steam";
            if (Steam.restartAppIfNecessary(1234) !== 0 || Steam.initializeSteamAPI() !== 0) throw "steam offline startup";
            if (Steam.getLanguage() !== "japanese") throw "steam language";
            if (Steam.getAchievement("A").achieved !== 0) throw "achievement record";
            var refused = false; try { new Steam(); } catch(e) { refused = true; }
            if (!refused) throw "steam instance";
            Plugins.link("DrawDeviceD2Dm.dll");
            w.drawDevice = new DrawDeviceD2D();
            var main = new Layer(w, null);
            var view = new Layer(w, null);
            view.viewState.setRect(4, 2, 28, 26, 0);
            view.viewState.visible = 0;
            view.viewState.opacity = 128;
            view.viewState.order = -1;
            if (w.primaryLayer !== main || view.viewState.visible || view.viewState.opacity != 128
                || view.viewState.order != -1) throw "secondary view replaced the primary or lost its state";
            invalidate view;
            if (w.primaryLayer !== main) throw "removing a secondary view detached the primary";
            Plugins.link("DrawDeviceD2D.dll");
            Plugins.link("SteamDrawDevice.dll");
            w.drawDevice = new DrawDeviceD2D();
            w.drawDevice.recreate();
            w.drawDevice = new DualDrawDevice_Z();
            Plugins.link("DrawDeviceForSteam.dll");
            w.drawDevice = new DrawDeviceForSteam();
            w.drawDevice.recreate();
            Plugins.link("krglhwebp.dll");
            if (Plugins.getStatus("krglhwebp.dll").kind !== "engine_facade") throw "WebP registration";
            Plugins.link("win32ole.dll");
            var voice = new WIN32OLE("SAPI.SpVoice");
            var voices;
            try { voices = voice.invoke("GetVoices"); } catch(e) { voices = "failed"; }
            if (voices !== "failed") throw "ole transport invented";
            voice.addEvent("Word", w);
            var x = new ActiveX("Shell.Explorer", w, 1, 2, 30, 40);
            if (x.width !== 30 || x.visible !== 0) throw "activex geometry";
            Debug.message("compat passed");
        "#
            .to_vec(),
        )],
        json!({"locale": "ja-JP"}),
        "compat passed",
    );
}

#[test]
fn http_request_reaches_only_authorized_origins() {
    use std::io::{BufRead as _, BufReader, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(3) {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(&stream).lines();
            let first = lines.next().unwrap().unwrap();
            assert!(matches!(first.split_once(" HTTP/").unwrap().0,
                "GET /sync" | "GET /async" | "PATCH /hello"));
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let body = "こんにちは";
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nX-Test: yes\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    let temp = tempfile::tempdir().unwrap();
    let assets = temp.path().join("game");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(
        assets.join("startup.tjs"),
        format!(
            r#"
            var w = new Window();
            Plugins.link("httprequest.dll");
            Plugins.link("xmlhttprequest.dll");
            global.xhr = new XMLHttpRequest();
            var early=false;
            try {{ var forbidden=xhr.status; }} catch(e) {{ early=true; }}
            if(!early) throw "premature response";
            xhr.open("GET","http://127.0.0.1:{port}/sync",false);
            xhr.send();
            if(xhr.status!=200||xhr.readyState!=4||xhr.responseText.length!=15)throw "sync xhr";
            xhr.open("GET","http://127.0.0.1:{port}/async");
            global.callbackCount=0;
            xhr.onreadystatechange=function(req){{
                global.callbackCount++;
                if(req.readyState==4 && req.status==200 && req.getResponseHeader("X-test")=="yes")
                    Debug.message("xhr passed");
            }};
            xhr.send();
            System.addContinuousHandler(function(t) {{
                if(global.xhr.readyState==4 && !global.callbackCount) global.xhr.executeCallback();
            }});
            global.states = [];
            global.ok = new HttpRequest(w);
            var ok = global.ok;
            ok.onReadyStateChange = function(s) {{
                var ok = global.ok;
                global.states.add(s);
                if (s != HttpRequest.LOADED) return;
                if (ok.status !== 200 || ok.statusText !== "OK") throw "status " + ok.status + " " + ok.statusText;
                if (ok.response !== "こんにちは") throw "body " + ok.response;
                if (ok.getResponseHeader("x-test") !== "yes") throw "header";
                if (ok.contentTypeEncoding !== "utf-8") throw "charset";
                global.denied = new HttpRequest(w);
                global.denied.onReadyStateChange = function(s) {{
                    if (s != HttpRequest.LOADED) return;
                    if (global.denied.status !== 0) throw "unauthorized origin reached";
                    Debug.message("http passed " + global.states.join(","));
                }};
                global.denied.open("GET", "http://127.0.0.2:{port}/");
                global.denied.send();
            }};
            var badMethod=false;
            try {{ ok.open("bad method","http://127.0.0.1:{port}/hello"); }} catch(e) {{ badMethod=true; }}
            if(!badMethod) throw "invalid method accepted";
            ok.open("patch", "http://127.0.0.1:{port}/hello");
            ok.send();
        "#
        ),
    )
    .unwrap();
    let project = serde_json::from_value(json!({"schema":2,"name":"http",
        "content_revision":"1","assets":"game","canvas":[64,64],
        "clients":[{"name":"game","game":"authored","adapter":"krkr","config":{"canvas":[64,64]}}]}))
    .unwrap();
    let mut registry = AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let mut rt = Runtime::with_asset_root(project, &assets, &temp.path().join("state"), registry).unwrap();
    rt.host.grant_http_origin(crysirror_core::state::ClientId(1), &format!("http://127.0.0.1:{port}")).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        rt.tick(1, InputFrame::default()).unwrap();
        let log = rt.inspect()["sessions"][0]["native"]["log_tail"].to_string();
        if log.contains("http passed 1,2,3,4") && log.contains("xhr passed") {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "{}", rt.inspect());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A 4x2 RGB document: folder "Chara" (id 9) holding "Face" (id 7, 2x2 at
/// x=1, multiply, opacity 200) and its closing divider, one vertical guide.
fn psd_fixture(adjust: bool) -> Vec<u8> {
    fn be16(v: &mut Vec<u8>, x: u16) {
        v.extend(x.to_be_bytes());
    }
    fn be32(v: &mut Vec<u8>, x: u32) {
        v.extend(x.to_be_bytes());
    }
    fn record(info: &mut Vec<u8>, rect: [u32; 4], channels: &[(i16, usize)], blend: &[u8; 4], opacity: u8, name: &str, extra: &[u8]) {
        for v in rect {
            be32(info, v);
        }
        be16(info, channels.len() as u16);
        for (id, len) in channels {
            be16(info, *id as u16);
            be32(info, *len as u32);
        }
        info.extend(b"8BIM");
        info.extend(blend);
        info.extend([opacity, 0, 0, 0]);
        let mut e = Vec::new();
        be32(&mut e, 0);
        be32(&mut e, 0);
        let mut pascal = vec![name.len() as u8];
        pascal.extend(name.as_bytes());
        while pascal.len() % 4 != 0 {
            pascal.push(0);
        }
        e.extend(pascal);
        e.extend(extra);
        be32(info, e.len() as u32);
        info.extend(e);
    }
    let block = |key: &[u8; 4], body: &[u8]| {
        let mut v = b"8BIM".to_vec();
        v.extend(key);
        v.extend((body.len() as u32).to_be_bytes());
        v.extend(body);
        v
    };
    let mut f = b"8BPS".to_vec();
    be16(&mut f, 1);
    f.extend([0; 6]);
    be16(&mut f, 3);
    be32(&mut f, 2);
    be32(&mut f, 4);
    be16(&mut f, 8);
    be16(&mut f, 3);
    be32(&mut f, 0);
    let mut res = b"8BIM".to_vec();
    be16(&mut res, 1032);
    res.extend([0, 0]);
    let mut guide = Vec::new();
    for v in [1u32, 576, 576, 1, 64] {
        be32(&mut guide, v);
    }
    guide.extend([0, 0]);
    be32(&mut res, 21);
    res.extend(&guide);
    be32(&mut f, res.len() as u32);
    f.extend(res);
    let raw = |plane: [u8; 4]| {
        let mut v = vec![0, 0];
        v.extend(plane);
        v
    };
    let face: Vec<Vec<u8>> = vec![raw([255, 255, 255, 128]), raw([10, 20, 30, 40]), raw([50, 60, 70, 80]), raw([90, 100, 110, 120])];
    let empty = vec![0u8, 0];
    let mut info = Vec::new();
    if adjust {
        be16(&mut info, 2);
        let ids: Vec<_> = [-1i16,0,1,2].into_iter().zip(&face).map(|(id,d)|(id,d.len())).collect();
        record(&mut info, [0,1,2,3], &ids, b"norm", 255, "face", &[]);
        record(&mut info, [0;4], &[], b"norm", 255, "invert", &block(b"nvrt",&[]));
        for data in &face {info.extend(data);}
    } else {
        be16(&mut info, 3);
        let mut divider = Vec::new();
        divider.extend(block(b"lsct", &3u32.to_be_bytes()));
        record(&mut info, [0; 4], &[(-1, 2), (0, 2), (1, 2), (2, 2)], b"norm", 255, "</Layer group>", &divider);
        let mut face_extra = block(b"lyid", &7u32.to_be_bytes());
        face_extra.extend(block(b"luni", &[0, 0, 0, 4, 0, b'F', 0, b'a', 0, b'c', 0, b'e']));
        let ids: Vec<(i16, usize)> = [-1i16, 0, 1, 2].iter().zip(&face).map(|(id, d)| (*id, d.len())).collect();
        record(&mut info, [0, 1, 2, 3], &ids, b"mul ", 200, "face", &face_extra);
        let mut folder = block(b"lsct", &1u32.to_be_bytes());
        folder.extend(block(b"lyid", &9u32.to_be_bytes()));
        record(&mut info, [0; 4], &[(-1, 2), (0, 2), (1, 2), (2, 2)], b"norm", 255, "Chara", &folder);
        for _ in 0..4 {
            info.extend(&empty);
        }
        for d in &face {
            info.extend(d);
        }
        for _ in 0..4 {
            info.extend(&empty);
        }
    }
    let mut section = Vec::new();
    be32(&mut section, info.len() as u32);
    section.extend(info);
    be32(&mut section, 0);
    be32(&mut f, section.len() as u32);
    f.extend(section);
    if adjust {return f;}
    be16(&mut f, 0);
    for c in 0..3u8 {
        f.extend([c * 10 + 1; 8]);
    }
    f
}

#[test]
fn psd_class_reads_layers_into_krkr_layers_and_serves_psd_media() {
    run(
        &[
            ("art.psd", psd_fixture(false)),
            (
                "startup.tjs",
                br#"
                Plugins.link("psd.dll");
                var p = new PSD();
                if (p.width !== -1) throw "facts before load";
                var nodata = false; try { p.getLayerType(0); } catch(e) { nodata = (e.message == "no data"); }
                if (!nodata) throw "no data";
                if (!p.load("art.psd")) throw "load";
                if (p.width !== 4 || p.height !== 2 || p.layer_count !== 3 || p.color_mode !== PSD.color_mode_rgb) throw "facts";
                if (p.getLayerType(2) !== PSD.layer_type_folder || p.getLayerType(0) !== PSD.layer_type_hidden) throw "types";
                var info = p.getLayerInfo(1);
                if (info.name !== "Face" || info.layer_id !== 7 || info.group_layer_id !== 9) throw "info " + info.name;
                if (info.blend_mode !== PSD.blend_mode_multiply || info.type !== ltPsMultiplicative || info.opacity !== 200) throw "blend";
                var range = false; try { p.getLayerName(3); } catch(e) { range = (e.message == "not such layer"); }
                if (!range) throw "range";
                var bad = false; try { p.getLayerData(p, 1); } catch(e) { bad = (e.message == "not layer"); }
                if (!bad) throw "not layer";
                var w = new Window();
                var base = new Layer(w, null);
                var l = new Layer(w, base);
                p.getLayerData(l, 1);
                if (l.left !== 1 || l.top !== 0 || l.width !== 2 || l.imageWidth !== 2 || l.opacity !== 200 || l.name !== "Face") throw "assign";
                if (l.type !== ltPsMultiplicative) throw "type";
                var folder = false; try { p.getLayerData(l, 2); } catch(e) { folder = (e.message == "invalid layer type"); }
                if (!folder) throw "folder data";
                var g = p.getGuides();
                if (g.vertical[0] !== 64 || g.horizontal.count !== 0) throw "guides";
                if (p.getSlices() !== void || p.getLayerComp() !== void) throw "absent resources";
                var merged = new Layer(w, base);
                if (!p.getBlend(merged) || merged.imageWidth !== 4) throw "blend image";
                if (!Storages.isExistentStorage("psd://art.psd/root/chara/face.bmp")) throw "media path";
                if (!Storages.isExistentStorage("psd://ART.PSD/id/7.bmp")) throw "media id";
                if (Storages.isExistentStorage("psd://art.psd/root/face.bmp")) throw "media folder";
                var t = new Layer(w, base);
                t.loadImages("psd://art.psd/root/chara/face.bmp");
                if (t.imageWidth !== 2 || t.imageHeight !== 2) throw "media image";
                var timer = new Timer(function() {
                    if ((l.getMainPixel(0, 0) & 0xffffff) != 0x0a325a || l.getMaskPixel(0, 0) != 255) throw "pixel " + l.getMainPixel(0, 0);
                    if (l.getMaskPixel(1, 1) != 128) throw "alpha " + l.getMaskPixel(1, 1);
                    timer.enabled = false;
                    Debug.message("psd passed");
                }, "");
                timer.interval = 1;
                timer.enabled = true;
            "#
                .to_vec(),
            ),
        ],
        json!({}),
        "psd passed",
    );
}

#[test]
fn wave_filter_plugins_prepare_filtered_resources() {
    let samples: Vec<i16> = (0..44100).map(|i| ((i % 100) as i16 - 50) * 200).collect();
    run(
        &[
            ("voice.wav", wav(&samples, 44100)),
            (
                "startup.tjs",
                br#"
                Plugins.link("wfBasicEffect.dll");
                Plugins.link("wfTypicalDSP.dll");
                var d = new WaveSoundBuffer.DelayEffect(100, 0.5, 0.8, 500);
                var v = new WaveSoundBuffer.StkFreeVerb();
                if (v.effectMix != 0.75 || v.roomSize != 0.75 || v.damping != 0.25 || v.extend != 1000) throw "verb defaults";
                v.effectMix = 2;
                if (v.effectMix != 1) throw "effectMix clamp";
                var e = new WaveSoundBuffer.GraphicEqualizer();
                if (e.getGain(3) != 1 || e.getGain(10) != 0) throw "eq gains";
                e.setGain(3, 0.5);
                e.setGain(12, 0.5);
                if (e.getGain(3) != 0.5) throw "setGain";
                var f = new WaveSoundBuffer.WaveDSPFilter("BandPass", "Butterworth");
                if (f.setParams(void, 2, 1900, 2900) != 4) throw "param count";
                var i = f.getParamInfo(2);
                if (i.label != "Fc" || i.name != "Center Frequency" || i.currentValue != 1900 || i.defaultValue != 2000) throw "param info";
                if (f.getParamInfo(1).max != 50 || f.getParamInfo(0).currentValue != 44100) throw "order/rate info";
                if (f.getParamInfo(4) !== void) throw "info range";
                if (typeof f.interface != "Integer") throw "interface";
                var bad = false;
                try { new WaveSoundBuffer.WaveDSPFilter("LowShelf", "Elliptic"); } catch (x) { bad = true; }
                if (!bad) throw "unsupported design accepted";
                var w = new WaveSoundBuffer(null);
                w.filters.add(f);
                w.filters.add(d);
                w.open("voice.wav");
                if (w.totalSamples != 44100 + 22050) throw "delay tail " + w.totalSamples;
                w.play();
                var r = new WaveSoundBuffer(null);
                r.filters.add(v);
                r.open("voice.wav");
                if (r.totalSamples != 44100 + 44100) throw "verb tail " + r.totalSamples;
                r.filters.clear();
                r.play();
                if (r.totalSamples != 44100 || r.status != "play") throw "filter removal before play";
                var pv = new WaveSoundBuffer.PhaseVocoder();
                if (pv.window != 4096 || pv.overlap != 0) throw "vocoder defaults";
                pv.window = 1024;
                if (pv.window != 1024) throw "vocoder window";
                Debug.message("wave filters passed");
            "#
                .to_vec(),
            ),
        ],
        json!({}),
        "wave filters passed",
    );
}

#[test]
fn plugin_loading_prefers_builtins_and_preserves_the_prumai_fallback() {
    let flash = crysirror_krkr::has_builtin_plugin("plugin/KrFlash.tpm");
    assert_eq!(
        flash,
        cfg!(all(
            feature = "flash",
            not(any(
                target_arch = "wasm32",
                target_os = "vita",
                target_os = "horizon"
            ))
        ))
    );
    let mut shells = vec!["prmi.tpm"];
    if !flash {
        shells.push("krflash.dll");
    }
    let startup = br#"
        if (!Plugins.getStatus("shrinkCopy.dll").loaded) throw "TPM autoload";
        Plugins.link("krflash.dll");
        var status = Plugins.getStatus("krflash.dll");
        if (!status.loaded || Plugins.getStatus("prmi.tpm").kind != "registration_only")
            throw "Prumai plugin selection";
        Debug.message("krflash-" + status.kind);
    "#;
    run(
        &[
            ("startup.tjs", startup.to_vec()),
            ("system/ShrinkCopy.tpm", vec![]),
        ],
        json!({"plugin_shells": shells}),
        if flash {
            "krflash-engine_facade"
        } else {
            "krflash-registration_only"
        },
    );
}

#[test]
fn raster_self_copy_reads_forward_within_clip() {
    run(
        &[("startup.tjs", br#"
            Plugins.link("layerExRaster.dll");
            var w = new Window(), root = new Layer(w,null), a = new Layer(w,root);
            a.setImageSize(7,4);
            for (var x=0; x<7; x++) a.fillRect(x,0,1,4,0xff000000+x);
            a.setClip(1,1,5,3);
            a.copyRaster(a,2,4,1,0);
            var right=[0,1,2,1,2,1,6], left=[0,3,4,5,4,5,6];
            for (var i=0; i<7; i++) {
                if ((a.getMainPixel(i,1)&255)!=right[i]) throw "right overlap";
                if ((a.getMainPixel(i,3)&255)!=left[i]) throw "left overlap";
                if ((a.getMainPixel(i,2)&255)!=i) throw "zero shift";
            }
            Debug.message("forward copy passed");
        "#.to_vec())],
        json!({}),
        "forward copy passed",
    );
}

#[test]
fn layer_ex_btoa_and_shrink_copy_members() {
    run(
        &[(
            "startup.tjs",
            br#"
            if (!CanLoadPlugin("shrinkCopy.dll")) throw "shrinkCopy not available";
            Plugins.link("shrinkCopy.dll");
            var status = Plugins.getStatus("SHRINKCOPY.tpm");
            if (!status.loaded || status.kind != "engine_facade") throw "shrinkCopy not linked";
            var w = new Window();
            var base = new Layer(w, null);
            var a = new Layer(w, base);
            a.setImageSize(4, 4);
            a.fillRect(0, 0, 4, 4, 0xff000000);
            a.fillRect(0, 2, 4, 2, 0xff000080);
            a.copyBottomBlueToTopAlpha();
            if (a.getMaskPixel(1, 1) != 0x80) throw "btoa " + a.getMaskPixel(1, 1);
            var s = new Layer(w, base);
            s.setImageSize(4, 4);
            s.fillRect(0, 0, 2, 4, 0xff000000);
            s.fillRect(2, 0, 2, 4, 0xff0000c8);
            var d = new Layer(w, base);
            d.setImageSize(2, 2);
            d.fillRect(0, 0, 2, 2, 0);
            d.shrinkCopy(0, 0, 2, 2, s, 0, 0, 4, 4);
            if ((d.getMainPixel(1, 0) & 0xff) != 0xc8 || (d.getMainPixel(0, 0) & 0xff) != 0) throw "shrink " + d.getMainPixel(1, 0);
            var f = new Layer(w, base);
            f.setImageSize(1, 1);
            f.shrinkCopyFast(s, 4, 2);
            if (f.imageWidth != 1 || f.imageHeight != 2 || (f.getMainPixel(0, 0) & 0xff) != 0x64) throw "fast " + f.imageWidth + " " + f.getMainPixel(0, 0);
            var o = new Layer(w, base);
            o.setImageSize(2, 1);
            o.fillRect(0, 0, 2, 1, 0xff102030);
            var m = new Layer(w, base);
            m.setImageSize(2, 1);
            m.fillRect(0, 0, 1, 1, 0x00ffffff);
            m.fillRect(1, 0, 1, 1, 0xff405060);
            o.overwrapRect(0, 0, m, 0, 0, 2, 1);
            if ((o.getMainPixel(0, 0) & 0xffffff) != 0x102030 || (o.getMainPixel(1, 0) & 0xffffff) != 0x405060) throw "overwrap";
            Debug.message("layerex passed");
        "#
            .to_vec(),
        )],
        json!({}),
        "layerex passed",
    );
}

#[test]
fn batch_plugin_members_smoke() {
    let samples: Vec<i16> = (0..22050).map(|i| ((i % 64) as i16 - 32) * 400).collect();
    run(
        &[
            ("voice.wav", wav(&samples, 44100)),
            (
                "startup.tjs",
                br#"
                Plugins.link("layerStwCopy.dll");
                Plugins.link("GlitchEffect.dll");
                Plugins.link("gamepad.dll");
                Plugins.link("wumultitrack.dll");
                Plugins.link("wfBasicEffect.dll");
                var w = new Window();
                var base = new Layer(w, null);
                var s = new Layer(w, base);
                s.setImageSize(4, 2);
                s.fillRect(0, 0, 4, 2, 0xff000000);
                s.fillRect(0, 0, 1, 2, 0xff0000ff);
                var d = new Layer(w, base);
                d.setImageSize(4, 2);
                d.fillRect(0, 0, 4, 2, 0);
                // Row 0 starts at source column 1, row 1 at column 0.
                d.stitchWrappedCopy(0, 0, 4, 2, s, 0, 0, 4, 2, [1, 0]);
                if ((d.getMainPixel(3, 0) & 0xff) != 0xff || (d.getMainPixel(0, 0) & 0xff) != 0) throw "stitch row0";
                if ((d.getMainPixel(0, 1) & 0xff) != 0xff) throw "stitch row1";
                var g = new Layer(w, base);
                g.setImageSize(4, 2);
                g.fillRect(0, 0, 4, 2, 0);
                g.doGlitch(s, %[seed: 7, noise: 0, per_x: 0, per_y: 0, per_col: 0]);
                if ((g.getMainPixel(0, 0) & 0xff) != 0xff || g.getMaskPixel(2, 1) != 255) throw "glitch identity";
                g.glitchCopy(0, 0, s, 0, 0, 4, 2, %[seed: 3]);
                var p = new Layer(w, base);
                p.setImageSize(2, 1);
                p.fillRect(0, 0, 1, 1, 0xff112233);
                p.fillRect(1, 0, 1, 1, 0x10112233);
                p.copyAlphaToProvince(128, 5, 0);
                if (p.getProvincePixel(0, 0) != 5 || p.getProvincePixel(1, 0) != 0) throw "alpha to province";
                var hit = p.fillToProvince(0x112233, 9, 1);
                if (hit[2] != 2 || p.getProvincePixel(1, 0) != 9) throw "fill to province";
                p.fillByProvince(9, 0xff010203);
                if ((p.getMainPixel(0, 0) & 0xffffff) != 0x010203) throw "fill by province";
                var port = new GamepadPort();
                port.initialize(0);
                if (port.count != 0 || port.getController(0) !== null) throw "gamepad";
                if (typeof WaveSoundBuffer.multiTrackOpenCallbacks != "Object") throw "multitrack callbacks";
                WaveSoundBuffer.setMultiTrackMask("bgm", void, 1);
                if (System.waitForAppLock("x", 0) != 1) throw "app lock";
                var W = WaveSoundBuffer;
                var ring = new W.RingModulation(new W.OscFilter(new W.OscNoise(0.8), new W.MathAbs(), new W.MathConstAdd(0.2)));
                var voc = new W.Vocoder(new W.OscMix(new W.OscNoise(4), new W.OscBlit(24, 48), new W.OscBlitSaw(32, 96), new W.OscBlitSquare(8, 120), new W.OscSineWave(1, 440)), 1.5);
                if (voc.bands != 24 || voc.filtersPerBand != 6) throw "vocoder defaults";
                var b1 = new WaveSoundBuffer(null);
                b1.filters.add(new W.GainLimit(6, 0.5, 4));
                b1.filters.add(ring);
                b1.open("voice.wav");
                if (b1.totalSamples != 22050) throw "ring length " + b1.totalSamples;
                var b2 = new WaveSoundBuffer(null);
                b2.filters.add(voc);
                b2.filters.add(new W.GainLimit(0, 0.9, -1));
                b2.open("voice.wav");
                if (b2.totalSamples != 22050) throw "vocoder length";
                Plugins.link("wvdecoder.dll");
                Plugins.link("win32dialog.dll");
                var data = new WaveSoundData.F32("voice.wav");
                if (data.channels != 1 || data.frequency != 44100 || data.samples != 22050) throw "wave data " + data.samples;
                if (Math.abs(data.totalTime - 500) > 0.001 || data.format != 0x01010020) throw "wave format";
                if (Math.abs(data.getSample(1) - (-31 * 400 / 32768)) > 1e-6 || data.getSample(22050) !== void) throw "getSample";
                if (Math.abs(data.setSample(1, 0.25) - (-31 * 400 / 32768)) > 1e-6 || data.getSample(1) != 0.25) throw "setSample";
                var loop = new W.OscLoop(data, 1);
                invalidate data;
                var b3 = new WaveSoundBuffer(null);
                var pv = new W.PhaseVocoder();
                pv.pitch = 1.3; pv.window = 256;
                b3.filters.add(new W.RingModulation(loop));
                b3.filters.add(pv);
                b3.open("voice.wav");
                if (b3.totalSamples <= 20000 || b3.totalSamples > 22050) throw "phase vocoder length " + b3.totalSamples;
                Debug.message("batch passed");
            "#
                .to_vec(),
            ),
        ],
        json!({}),
        "batch passed",
    );
}

/// Minimal RGBA PNG (stored deflate blocks).
fn png(w: u32, h: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        let mut c = !0u32;
        for b in data {
            c ^= u32::from(*b);
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend((body.len() as u32).to_be_bytes());
        let mut both = kind.to_vec();
        both.extend(body);
        out.extend(&both);
        out.extend(crc(&both).to_be_bytes());
    }
    let mut raw = vec![];
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            raw.extend(pixel(x, y));
        }
    }
    let (mut a, mut b) = (1u32, 0u32);
    for v in &raw {
        a = (a + u32::from(*v)) % 65521;
        b = (b + a) % 65521;
    }
    let mut z = vec![0x78, 0x01, 1];
    z.extend((raw.len() as u16).to_le_bytes());
    z.extend((!(raw.len() as u16)).to_le_bytes());
    z.extend(&raw);
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = vec![];
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn slice_layer_color_tables_and_wave_data_extras() {
    let samples: Vec<i16> = (0..4410).map(|i| if i < 2205 { 16384 } else { -8192 }).collect();
    run(
        &[
            ("voice.wav", wav(&samples, 44100)),
            ("pic.tlg", png(2, 5, |_, y| [y as u8 * 10, 0, 0, 255])),
            (
                "startup.tjs",
                br#"
                Plugins.link("PackinOne.dll");
                var entries = Storages.dirlist("file://./");
                if (entries.find("pic.tlg") < 0) throw "PackinOne directory listing";
                Plugins.link("msdfrender.dll");
                Plugins.link("wvdecoder.dll");
                Plugins.link("win32dialog.dll");
                var size = Layer.fetchImageSize("pic.tlg");
                if (size[0] != 2 || size[1] != 5) throw "fetchImageSize " + size[0];
                var w = new Window();
                var base = new Layer(w, null);
                SliceLayer.Config.height = 2;
                SliceLayer.Config.minimal = 1;
                var sl = new SliceLayer(w, base);
                sl.loadImages("pic");
                if (sl.width != 2 || sl.height != 5) throw "slice size";
                var rows = [];
                sl.foreachSlice(function(lay) { this.add(lay.imageHeight); } incontextof rows);
                if (rows.count != 3 || rows[0] != 2 || rows[2] != 1) throw "slices " + rows.count + " " + rows[2];
                var third;
                sl.foreachSlice(function(lay) { global.__last = lay; });
                if (((__last.getMainPixel(0, 0) >> 16) & 0xff) != 40) throw "slice rows " + __last.getMainPixel(0, 0);
                var standalone = new Layer(w, base);
                standalone.setImageSize(2, 5);
                var copySlices = SliceLayer.SliceLoader.loadSlicedImage incontextof global;
                copySlices("pic.tlg", 5, [standalone]);
                if (((standalone.getMainPixel(0, 4) >> 16) & 0xff) != 40) throw "standalone slice rows";
                var assembled = new Layer(w, base);
                assembled.setImageSize(2, 5);
                assembled.holdAlpha = true;
                assembled.operateRect(0, 0, standalone, 0, 0, 2, 5, omAuto);
                if (assembled.getMaskPixel(0, 4) != 255) throw "alpha part over an empty pixel";
                sl.setSliceProp("opacity", 128);
                if (__last.opacity != 128) throw "setSliceProp";
                var table = [];
                table[0] = 0xff000000; table[7] = 0x80112233;
                var ctab = Scripts.makeColorTable(table);
                if (ctab.length != 1028) throw "color table";
                var g = new Layer(w, base);
                g.setImageSize(2, 1);
                g.fillRect(0, 0, 2, 1, 0);
                g.copyGlyphByColorTable(ctab, 0, 0, 2, 1, <% 00 07 %>);
                if ((g.getMainPixel(1, 0) & 0xffffff) != 0x112233 || g.getMaskPixel(1, 0) != 0x80 || g.getMaskPixel(0, 0) != 255) throw "color table copy";
                var d = new WaveSoundData.S16("voice.wav");
                var peaks = [];
                var n = d.getLipSync(function(p, i) { this[i] = p; } incontextof peaks, 2205);
                if (n != 2 || peaks[0] != 16384 * 16384 || peaks[1] != 8192 * 8192) throw "lip sync " + n + " " + peaks[0];
                d.foreach(function(i, v, ch) { return i == 0 ? 100 : void; }, 0, 2);
                if (d.getSample(0) != 100 || d.getSample(1) != 16384) throw "foreach";
                var thumb = new Layer(w, base);
                thumb.setImageSize(4, 8);
                thumb.fillRect(0, 0, 4, 8, 0);
                d.makeThumbnail(thumb, 0xffff0000);
                if (thumb.getMaskPixel(0, 5) != 255 || thumb.getMaskPixel(0, 0) != 0 || thumb.getMaskPixel(3, 3) != 255) throw "thumbnail";
                var r = System.commandExecute("x", "y", 10);
                if (r.status != "failed") throw "commandExecute";
                var dlg = new WIN32Dialog();
                if (dlg.open(w) != 0) throw "dialog open";
                Debug.message("extras passed");
            "#
                .to_vec(),
            ),
        ],
        json!({}),
        "extras passed",
    );
}

fn wav_channels(frames: usize, channels: u16, rate: u32, f: impl Fn(usize, u16) -> i16) -> Vec<u8> {
    let data: Vec<u8> = (0..frames)
        .flat_map(|i| (0..channels).map(move |c| (i, c)))
        .flat_map(|(i, c)| f(i, c).to_le_bytes())
        .collect();
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + data.len() as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(channels.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2 * u32::from(channels)).to_le_bytes());
    out.extend((2 * channels).to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}

#[test]
fn multitrack_descriptions_open_register_and_mask() {
    let quad = wav_channels(8000, 4, 8000, |i, c| ((i % 50) as i16) * 100 * (c as i16 + 1));
    let stereo = wav_channels(8000, 2, 8000, |i, _| (i % 40) as i16 * 50);
    run(
        &[
            ("bgm/quad.wav", quad),
            ("bgm/a.wav", stereo.clone()),
            ("bgm/b.wav", stereo),
            ("bgm/song.mchx", b"# gather\nchannel\t2\nsource\tquad.wav\ntrack\tdrums\t0\t1\ntrack\tbass\t2\t3\nvolume\tbass\t0.5\n".to_vec()),
            (
                "startup.tjs",
                br#"
                Plugins.link("wumultitrack.dll");
                global.opened = [];
                WaveSoundBuffer.multiTrackOpenCallbacks.add(function(id, storage, count, names, aliases) {
                    global.opened.add(id + ":" + count + ":" + names["drums"] + names["bass"] + names["a"] + names["b"]);
                });
                var w = new Window();
                Plugins.link("wfBasicEffect.dll");
                var g = new WaveSoundBuffer(w);
                g.filters.add(new WaveSoundBuffer.DelayEffect(100,0.5,0.8,500));
                g.open("bgm/song.mchx");
                if (g.totalSamples != 12000) throw "filtered stem tail "+g.totalSamples;
                var m = new WaveSoundBuffer(w);
                m.open("bgm/a|b|mix.mtrk");
                if (opened.count != 2 || opened[0] != "quad.wav:2:01" || opened[1] != "mix.mtrk:2:01")
                    throw "open callbacks " + opened[0] + " / " + opened[1];
                if (WaveSoundBuffer.setMultiTrackMask("nothing", void, 0) != -1) throw "missing instance";
                WaveSoundBuffer.setMultiTrackMask("quad.wav", "bass", 1.0, 500);
                WaveSoundBuffer.setMultiTrackMask("mix.mtrk", ["a"], 0.0);
                WaveSoundBuffer.setDelayMultiTrackMask("mix.mtrk", [4000], ["b", 0.25, void, 1.0], 100);
                if (WaveSoundBuffer.rebindMultiTrackID("mix.mtrk", "renamed") != 1) throw "rebind";
                if (WaveSoundBuffer.setMultiTrackMask("mix.mtrk", void, 1) != -1) throw "old id still bound";
                WaveSoundBuffer.setMultiTrackMask("renamed", void, 1);
                g.play();
                m.play();
                var bad = false;
                try { var x = new WaveSoundBuffer(w); x.open("bgm/missing.mchx"); } catch(e) { bad = true; }
                if (!bad) throw "missing description opened";
                Debug.message("multitrack passed");
            "#
                .to_vec(),
            ),
        ],
        json!({}),
        "multitrack passed",
    );
}

#[test]
fn javascript_inherited_tjs_members_override_and_identity() {
    run(&[("startup.tjs",br#"
        Plugins.link("javascript.dll");
        class BridgeParent {
            var value=0;
            function BridgeParent(n) { value=n; }
            function readValue() { return value; }
        }
        class BridgeChild extends BridgeParent {
            function BridgeChild(n) { super.BridgeParent(n); }
            function onChange(n) { return n; }
        }
        var obj=Scripts.execStorageJS("derived.js");
        if(obj.value!=40 || obj.readValue()!=40)throw "base field";
        if(obj.onChange(2)!=42 || obj.extra()!=80)throw "JS override and missing";
        obj.value=12;
        if(!Scripts.execJS("derived.readValue()===12 && derived.extra()===24 && derived.tjsIsValid()"))throw "prototype forwarding";
        if(!Scripts.execJS("o=>o===derived")(obj))throw "receiver identity";
        invalidate obj;
        if(Scripts.execJS("derived.tjsIsValid()"))throw "stale TJS instance";
        Debug.message("derived-ok");
    "#.to_vec()),("derived.js",br#"
        const Base=createTJSClass("BridgeChild","BridgeParent");
        function Derived(n) {
            Base.call(this,n);
            this.tjsOverride("onChange");
        }
        Derived.prototype=Object.create(Base.prototype);
        Derived.prototype.onChange=function(n){return this.readValue()+n};
        Derived.prototype.extra=function(){return 2*this.value};
        const derived=new Derived(40);
        derived
    "#.to_vec())],json!({}),"derived-ok");
}

#[test]
fn javascript_context_returns_values_functions_and_scoped_storage() {
    run(&[("startup.tjs",br#"
        Plugins.link("javascript.dll");
        if (Scripts.enableDebugJS() !== void || Scripts.enableDebugJS(5858, true) !== void)
            throw "debug hook must not wait";
        if (Scripts.processDebugJS() !== void || Scripts.execJS("debugger; 40+2") != 42)
            throw "debug pump changed execution";
        var x=Scripts.execStorageJS("script.js");
        if(x.list[0]!=42||x.list[1]!="ok"||!x.good)throw "JS value";
        jsglobal.base=29;
        if(Scripts.execJS("base+1")!=30||jsglobal.plus(13)!=42)throw "JS global";
        var obj=Scripts.execJS("var o={v:1,inner:[3],inc(n){this.v+=n;return this}};o.self=o;o");
        if(obj.self!==obj||obj.inc(4)!==obj||obj.v!=5)throw "receiver";
        obj.inner[0]=9;obj.more=obj;
        if(!Scripts.execJS("o.inner[0]===9 && o.more===o"))throw "proxy write";
        Scripts.execJS("o.newKey=42");
        if(obj.newKey!=42||obj.inner.count!=1)throw "live read";
        var copied=%[];
        (Dictionary.assign incontextof copied)(obj);
        if(copied.newKey!=42 || copied.self!==obj)throw "JS enumeration";
        delete obj.newKey;
        obj.extra=2;
        delete obj["extra"];
        if(!Scripts.execJS("!('newKey' in o) && !('extra' in o)"))throw "JS deletion";
        var same=Scripts.execJS("(v=>v===o)");
        if(!same(obj))throw "proxy argument";
        var twice=Scripts.execJS("(x=>2*x)");
        if(twice(7)!=14)throw "JS callback";
        var caught=false;try{Scripts.execJS("throw new Error('guest')");}catch(e){caught=true;}
        if(!caught)throw "JS exception";
        var plusOne=function(n){return n+1;};
        var apply=Scripts.execJS("(fn,n)=>fn(n)");
        if(apply(plusOne,41)!=42)throw "TJS callback";
        global.bridgeBox=%[n:39, inc:function(x){this.n+=x;return this;}];
        if(!Scripts.execJS("let b=krkr.bridgeBox; b.inc(3)===b && b.n===42"))throw "bound TJS method";
        Scripts.execJS("b.tag='ok'; b.extra=2; delete b.extra; log(b.tag)");
        if(bridgeBox.tag!="ok"||!Scripts.execJS("Object.keys(b).includes('tag') && !('extra' in b)"))throw "TJS data";
        var recurse=function(n){return Scripts.execJS("21+19")+n;};
        if(apply(recurse,2)!=42)throw "nested JS";
        var raises=function(n){throw "expected";};
        if(!Scripts.execJS("fn=>{try{fn(0)}catch(e){return true}return false}")(raises))throw "TJS exception";
        if(apply(plusOne,9)!=10)throw "bridge did not recover";
        Debug.message("boa-ok");
    "#.to_vec()),("script.js",br#"var base=40;function plus(n){return base+n;}({list:[plus(2),"ok"],good:true})"#.to_vec())],json!({}),"boa-ok");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn squirrel_context_reads_foreign_compiled_storage() {
    let mut vm = crysirror_squirrel::Interpreter::new(|_| Ok(serde_json::Value::Null)).unwrap();
    let bytes = vm.bytecode("local n=vargv[0];return function(delta=2){n+=delta;return n;};", true).unwrap();
    drop(vm);
    run(&[("startup.tjs", br#"
        Plugins.link("squirrel.dll");
        var f=Scripts.execStorageSQ("foreign.cnut",40);
        if(f()!=42 || f(1)!=43)throw "foreign closure";
        Debug.message("foreign-sq-ok");"#.to_vec()), ("foreign.cnut",bytes)], serde_json::json!({}), "foreign-sq-ok");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn squirrel_context_compiles_calls_and_returns_arrays() {
    run(&[("startup.tjs",br#"
        Plugins.link("squirrel.dll");
        Scripts.execStorageSQ("script.nut");
        var answer=Scripts.callSQ("sum",20,22);
        if(answer[0]!=42||answer[1]!="ok")throw "SQ result";
        var f=Scripts.loadSQ("return vargv[0].x * 2;");
        if(f(%[x:3])!=6 || Scripts.execSQ("return 2+3;")!=5)throw "SQ args";
        var done=0;
        Scripts.registerSQ("entry",%[n:2]);
        if(Scripts.execSQ("return entry.n;")!=2||Scripts.compareSQ(3,4)>=0)throw "register";
        Scripts.unregisterSQ("entry");
        Scripts.registerSQ("twice",function(x){return x*2;});
        if(Scripts.execSQ("return twice(21);")!=42)throw "host callback";
        var nest=%[base:20, add:function(n){return this.base+n;}];
        if(Scripts.execSQ("return vargv[0].add(22);",nest)!=42)throw "bound member";
        if(Scripts.execSQ("local f=vargv[0]();return f(21);",function(){return function(x){return x*2;};})!=42)throw "returned callback";
        var stored=new SQFunction("twice");
        Scripts.unregisterSQ("twice");
        if(stored.call(20)!=40)throw "captured callback";
        var guest=Scripts.loadSQ("return vargv[0]+1;");
        if(Scripts.execSQ("return vargv[0](41);",guest)!=42)throw "guest round trip";
        var child=Scripts.forkSQ("return vargv[0](21);",function(x){return x*2;});
        Scripts.driveSQ(0);
        if(child.getExitCode()!=42)throw "child callback";
        Scripts.execSQ("function periodic(t){return t;}");
        var periodic=new SQContinuous("periodic");
        periodic.start();periodic.start();periodic.stop();
        Scripts.compileSQ("return 42;","savedata/compiled.cnut");
        Scripts.compileStorageSQ("script.nut","savedata/script.cnut",2);
        if(Scripts.execStorageSQ("savedata/compiled.cnut")!=42)throw "compiled storage";
        var loaded=Scripts.loadStorageSQ("savedata/compiled.cnut");
        if(loaded()!=42)throw "load compiled";
        Scripts.saveSQ("savedata/state.nut",%[a:[10,"hello"]],true);
        if(Scripts.execStorageSQ("savedata/state.nut").a[1]!="hello")throw "saved table";
        var job=Scripts.forkSQ("local n=vargv[0];wait(2);local s=wait(\"go\");return s==\"go\" ? n+1 : 0;",41);
        if(Scripts.driveSQ(0)!=1||job.getStatus()!=5)throw "initial wait";
        Scripts.driveSQ(3);
        if(Scripts.threadCountSQ!=1||job.getStatus()!=5)throw "trigger wait";
        Scripts.triggerSQ("go");
        Scripts.driveSQ(0,function(t){done=t.getExitCode();});
        if(done!=42||Scripts.getThreadCountSQ()!=0)throw "completion";
        var producer=Scripts.forkSQ("wait(3);return 9;");
        var consumer=Scripts.forkSQ("local t=vargv[0];return wait(t,100)==t ? 7 : 0;",producer);
        Scripts.driveSQ(0);
        if(consumer.getStatus()!=5)throw "thread dependency";
        Scripts.driveSQ(4);
        if(consumer.getExitCode()!=7||Scripts.threadCountSQ)throw "thread wake";
        var blocker=Scripts.forkSQ("wait(100);");
        var queued=Scripts.forkSQ("return 12;");
        queued.wait(blocker);
        Scripts.driveSQ(0);
        blocker.exit();
        Scripts.driveSQ(0);
        if(queued.getExitCode()!=12 || Scripts.threadCountSQ)throw "explicit exit";
        Scripts.execSQ("::signal <- Object();");
        var later=Scripts.forkSQ("wait(1);return wait(signal,50)==signal ? 1 : 0;");
        var first=Scripts.forkSQ("return wait(signal,50)==signal ? 2 : 0;");
        Scripts.driveSQ(0);
        Scripts.driveSQ(2);
        Scripts.execSQ("signal.notify();");
        if(first.getStatus()!=4||later.getStatus()!=5)throw "notify order";
        Scripts.driveSQ(0);
        if(first.getExitCode()!=2)throw "notify identity";
        var both=Scripts.forkSQ("return wait(signal,50)==signal ? 3 : 0;");
        var named=Scripts.forkSQ("return wait(\"ready\");");
        var sender=Scripts.forkSQ("signal.notifyAll();notify(\"ready\");");
        Scripts.driveSQ(0);
        Scripts.driveSQ(0);
        if(later.getExitCode()!=1||both.getExitCode()!=3||named.getExitCode()!="ready"||Scripts.threadCountSQ)throw "broadcast";
        Debug.message("sq-ok");
    "#.to_vec()),("script.nut",br#"function sum(a,b){return [a+b,"ok"];}"#.to_vec())],json!({}),"sq-ok");
}

#[test]
fn clipboard_snapshots_structured_values_and_layer_pixels_without_a_presenter() {
    run(&[("startup.tjs",br#"
        Plugins.link("clipboardEx.dll");
        Plugins.link("clipboardExFixAsText.dll");
        var w=new Window(), root=new Layer(w,null), l=new Layer(w,root);
        l.setImageSize(4,3);l.fillRect(0,0,4,3,0xff112233);
        var v=%[type:"test",body:[42]];
        Clipboard.setMultipleData(%[text:"abc",tjs:v,layer:l]);
        v.body[0]=8;
        if(!Clipboard.hasFormat(cbfText)||Clipboard.asText!="abc"||!Clipboard.hasFormat(cbfTJS)||
           Clipboard.asTJS.body[0]!=42||!Clipboard.hasFormat(cbfBitmap))throw "clipboard formats";
        var l2=new Layer(w,root);
        if(!Clipboard.getAsBitmap(l2)||l2.width!=4||l2.imageHeight!=3||l2.getMainPixel(0,0)!=0x112233)throw "clipboard image";
        Clipboard.asText="new";
        if(Clipboard.hasFormat(cbfBitmap)||Clipboard.asTJS!==void||Clipboard.asText!="new")throw "stale formats";
        Debug.message("clipboard-ok");
    "#.to_vec())],json!({}),"clipboard-ok");
}

#[cfg(all(feature="flash",not(any(target_arch="wasm32",target_os="vita",target_os="horizon"))))]
#[test]
#[ignore = "needs a wgpu offscreen adapter"]
fn flash_player_draws_authored_swf_and_releases_the_session() {
    // FWS v7, 16x16 stage, 24 fps, one frame with an opaque red background.
    let mut swf = vec![70,87,83,7,0,0,0,0,80,0,160,0,10,0,0,24,1,0,67,2,255,0,0];
    // AVM1 frame action: xHeld = Key.isDown(88).
    let action = b"\x96\x16\0\0xHeld\0\x07\x58\0\0\0\x07\x01\0\0\0\0Key\0\x1c\x96\x08\0\0isDown\0\x52\x1d\0";
    swf.extend_from_slice(&((12u16 << 6) | action.len() as u16).to_le_bytes());
    swf.extend_from_slice(action);
    swf.extend_from_slice(&[64,0,0,0]);
    let size = swf.len() as u32;
    swf[4..8].copy_from_slice(&size.to_le_bytes());
    run(&[("startup.tjs",br#"
        Plugins.link("flashPlayer.dll");
        Plugins.link("krflash.dll");
        var overlay=new VideoOverlay(new Window());
        overlay.open("test.swf");overlay.prepare();
        if(overlay.numberOfAudioStream!=0)throw "selectable streams";
        overlay.loop=true;overlay.play();overlay.pause();overlay.rewind();overlay.play();
        var p=new FlashPlayer(16,16);
        var w=new Window(),l=new Layer(w,null);
        l.setImageSize(16,16);
        if(p.doKeyDown(88))throw "key without movie";
        if(p.initMovie("missing.swf"))throw "missing";
        if(!p.initMovie("test.swf") || p.readyState!=4 || p.totalFrames!=1)throw "init";
        p.doKeyDown(88);p.tCallFrame("/",0);
        if(p.getVariable("xHeld")!="true")throw "AVM1 key down "+p.getVariable("xHeld");
        p.doKeyUp(88);p.tCallFrame("/",0);
        if(p.getVariable("xHeld")!="false")throw "AVM1 key up "+p.getVariable("xHeld");
        var keys=[88,90,48,57,96,111,112,135,163,186,222];
        for(var i=0;i<keys.count;i++) {
            if(!p.doKeyDown(keys[i])||!p.doKeyUp(keys[i])) throw "virtual key "+keys[i];
        }
        if(p.doKeyDown(-1)||p.doKeyUp(321))throw "invalid key";
        p.stop();p.draw(l);
        if(p.isPlaying()||l.getMainPixel(2,2)!=0xff0000)throw "frame";
        overlay.stop();overlay.close();
        p.clearMovie();
        if(p.readyState!=0||p.totalFrames!=0)throw "retirement";
        Debug.message("flash-ok");
    "#.to_vec()),("test.swf",swf)],json!({}),"flash-ok");
}

#[cfg(all(feature="flash",not(any(target_arch="wasm32",target_os="vita",target_os="horizon"))))]
#[test]
#[ignore = "needs a wgpu offscreen adapter"]
fn krflash_overlay_delivers_fscommand_as_callback_command() {
    // FWS v7, 16x16, one frame: SetBackgroundColor, DoAction with
    // getURL("FSCommand:Go", "*label"), ShowFrame.
    let mut swf = vec![70,87,83,7,0,0,0,0,80,0,160,0,10,0,0,24,1,0,67,2,255,0,0];
    let mut action = vec![0x83, 0, 0];
    action.extend_from_slice(b"FSCommand:Go\0*label\0");
    let n = (action.len() - 3) as u16;
    action[1..3].copy_from_slice(&n.to_le_bytes());
    action.push(0);
    swf.extend_from_slice(&((12u16 << 6) | action.len() as u16).to_le_bytes());
    swf.extend(action);
    swf.extend_from_slice(&[64,0,0,0]);
    let len = swf.len() as u32;
    swf[4..8].copy_from_slice(&len.to_le_bytes());
    run(&[("startup.tjs",br#"
        Plugins.link("krflash.dll");
        class Movie extends VideoOverlay {
            function Movie(w) { super.VideoOverlay(w); }
            function onCallbackCommand(cmd, arg) { if(cmd=="Go" && arg=="*label") Debug.message("fscommand-ok"); }
        }
        var m=new Movie(new Window());
        m.visible=true;
        m.open("go.swf");m.play();
    "#.to_vec()),("go.swf",swf)],json!({}),"fscommand-ok");
}

/// FWS v6, 16x16 stage at 24 fps, three frames. Frame one places an 8x8
/// green square at the origin over a red stage background.
#[cfg(all(feature="flash",not(any(target_arch="wasm32",target_os="vita",target_os="horizon"))))]
fn square_swf() -> Vec<u8> {
    struct Bits(Vec<u8>, u32);
    impl Bits {
        fn put(&mut self, n: u32, v: i64) {
            for i in (0..n).rev() {
                if self.1 % 8 == 0 { self.0.push(0); }
                if (v >> i) & 1 != 0 { *self.0.last_mut().unwrap() |= 0x80 >> (self.1 % 8); }
                self.1 += 1;
            }
        }
    }
    let mut shape = vec![1, 0]; // character id
    let mut b = Bits(vec![], 0);
    for (n, v) in [(5, 9), (9, 0), (9, 160), (9, 0), (9, 160)] { b.put(n, v); } // bounds
    shape.extend(b.0);
    shape.extend([1, 0x00, 0, 255, 0, 0, 0x10]); // one solid green fill, no lines, 1/0 bits
    let mut b = Bits(vec![], 0);
    b.put(6, 0b000011); // style change: fill style 0 and move to
    b.put(5, 1); b.put(1, 0); b.put(1, 0); b.put(1, 1);
    for (vertical, d) in [(false, 160), (true, 160), (false, -160), (true, -160)] {
        b.put(2, 0b11); b.put(4, 7); b.put(1, 0); b.put(1, vertical as i64); b.put(9, d);
    }
    b.put(6, 0); // end of shape
    shape.extend(b.0);
    let mut swf = vec![70,87,83,6,0,0,0,0,80,0,160,0,10,0,0,24,3,0, 67,2,255,0,0];
    swf.extend_from_slice(&((2u16 << 6) | 63).to_le_bytes());
    swf.extend_from_slice(&(shape.len() as u32).to_le_bytes());
    swf.extend(shape);
    swf.extend_from_slice(&((26u16 << 6) | 5).to_le_bytes());
    swf.extend([0x02, 1, 0, 1, 0]); // PlaceObject2: character 1 at depth 1
    swf.extend([64, 0, 64, 0, 64, 0, 0, 0]); // three ShowFrame, End
    let len = swf.len() as u32;
    swf[4..8].copy_from_slice(&len.to_le_bytes());
    swf
}

#[cfg(all(feature="flash",not(any(target_arch="wasm32",target_os="vita",target_os="horizon"))))]
#[test]
#[ignore = "needs a wgpu offscreen adapter"]
fn gameswf_movie_steps_on_the_script_clock_and_draws_without_background() {
    run_with(&[("startup.tjs",br#"
        Plugins.link("gameswf.dll");
        var m=new SWFMovie();
        if(m.update(100))throw "unloaded update";
        m.load("missing.swf");
        var bad=false;try{m.load("data.xp3>anim.swf");}catch(e){bad=true;}
        if(!bad)throw "archive member";
        m.load("anim.swf");
        if(!m.update(0))throw "first update";
        if(m.update(10))throw "partial frame";
        if(!m.update(40))throw "frame step";
        if(!m.update(1000)||!m.update(1000))throw "one frame per update";
        m.gotoFrame(9);
        if(!m.update(1000)||m.update(1000))throw "goto clamps and stops";
        m.back();
        if(!m.update(0))throw "back";
        m.play();
        if(!m.update(1000))throw "play";
        m.restart();
        m.notifyMouse(4,4,1);m.update(0);m.notifyMouse(4,4,0);m.update(0);
        var w=new Window(),l=new Layer(w,null);
        l.setImageSize(40,32);l.fillRect(0,0,40,32,0xff0000ff);
        l.drawSWF(m);
        if(l.getMainPixel(4,4)!=0x00ff00||l.getMainPixel(20,20)!=0x0000ff||l.getMainPixel(36,4)!=0x0000ff)throw "draw";
        Debug.message("gameswf-ok");
    "#.to_vec()),("anim.swf",square_swf())],json!({}),"gameswf-ok",true);
}

#[test]
fn ole_xml_local_load_navigation_and_retained_nodes() {
    run(&[("startup.tjs",br#"
        Plugins.link("win32ole.dll");
        var dom = new WIN32OLE("Msxml2.DOMDocument.6.0");
        dom.set("async", false);
        if(!dom.load("books.xml") || dom.parseError.errorCode)throw "load";
        var root = dom.documentElement;
        var all = root.getElementsByTagName("book");
        if(all.length!=2 || all.nextNode().text!="A&B")throw "list";
        if(all.item(1).getAttribute("id")!="b" || all.item(2)!=null)throw "attributes";
        if(dom.selectSingleNode("/books/book[2]/@id").nodeValue!="b")throw "attr";
        if(dom.selectNodes("//book[@id='b']").item(0).text!="Title")throw "filter";
        var first=all.item(0), second=all.item(1), attr=first.attributes.getNamedItem("id");
        first.setAttribute("id", "a&b");
        if(attr.nodeValue!="a&b" || first.getAttribute("id")!="a&b")throw "attribute alias";
        attr.nodeValue="revised";
        first.setAttribute("note","a>b");
        first.text="<edited>&";
        if(dom.selectSingleNode("//book[@id='revised']").text!="<edited>&")throw "text write";
        if(dom.selectSingleNode("//book[last()]/..").nodeName!="books")throw "parent";
        if(dom.selectNodes("//book[@note]").length!=1 || second.text!="Title")throw "shifted sibling";
        first.removeAttribute("note");
        if(dom.selectNodes("//book[@note]").length!=0)throw "attribute removal";
        if(dom.loadXML("<a>") || !dom.parseError.errorCode || !dom.parseError.line)throw "bad xml";
        if(dom.loadXML("<!DOCTYPE x><x/>"))throw "DTD";
        if(!dom.invoke("loadXML","<new/>") || dom.documentElement.nodeName!="new")throw "reload";
        all.reset();
        if(all.nextNode().nextSibling.text!="Title" || root.childNodes.length!=2)throw "retention";
        var doc=new WIN32OLE("Microsoft.XMLDOM");
        var r=doc.createElement("root"), a=doc.createElement("a"), b=doc.createElement("b");
        doc.appendChild(r);
        var content=doc.createTextNode("A&B");
        a.appendChild(content);
        r.appendChild(b); r.insertBefore(a,b);
        if(doc.xml!="<root><a>A&amp;B</a><b/></root>" || content.parentNode.nodeName!="a")throw "insert";
        r.appendChild(a);
        if(b.nextSibling.text!="A&B"||a.previousSibling.nodeName!="b")throw "move";
        var copy=a.cloneNode(true);
        var detached=r.replaceChild(copy,b);
        if(detached.parentNode!=null || r.childNodes.length!=2)throw "replace";
        r.removeChild(a);
        content.nodeValue="changed";
        if(a.parentNode!=null || copy.text!="A&B" || a.text!="changed")throw "detach";
        r.appendChild(a);
        var bad=false;try{a.appendChild(r);}catch(e){bad=true;}
        if(!bad || r.lastChild.text!="changed")throw "transaction";
        Debug.message("xml-ok");
    "#.to_vec()),("books.xml",br#"<books> <book id="a">A&amp;B</book><book id="b"><t>Title</t></book></books>"#.to_vec())],json!({}),"xml-ok");
}

#[test]
fn portable_ole_dispatch_handles_objects_streams_and_unknown_ids() {
    run(&[("startup.tjs",br#"
        Plugins.link("win32ole.dll");
        var d = new WIN32OLE("Scripting.Dictionary");
        d.CompareMode=1;
        d.Add("Key", [42]);
        if(d.Count!=1 || d.get("ITEM","key")[0]!=42 || !d.Exists("KEY"))throw "lookup";
        var duplicate=false;
        try{d.invoke("Add","key",6);}catch(e){duplicate=true;}
        if(!duplicate)throw "duplicate";
        d.set("Key","key","next");
        d.set("Item","NEXT",9);
        if(d.Keys()[0]!="next" || d.Items()[0]!=9)throw "replace";
        d.RemoveAll();
        if(d.Count)throw "clear";
        Plugins.link("oleclass.dll");
        var Stream=Scripts.createOleClass("ADODB.Stream");
        var s=new Stream();
        var ad=%[];s.getConstant(ad);
        if(ad.adTypeBinary!=1 || ad.adReadLine!=-2 || ad.adSaveCreateOverWrite!=2)throw "Stream constants";
        var enumDoc=new WIN32OLE("{88D96A05-F192-11D4-A65F-0040963251E5}");
        enumDoc.getConstant();
        if(enumDoc.NODE_DOCUMENT!=9 || enumDoc.NODE_TEXT!=3)throw "DOM constants";
        s.Charset="utf-8";s.Open();s.WriteText("abc");
        if(s.Size!=6||!s.EOS)throw "write";
        s.Position=0;s.Type=1;s.Position=3;
        if(s.Read()!=<% 61 62 63 %>)throw "read";
        s.Position=0;s.Type=2;
        if(s.ReadText()!="abc")throw "charset";
        s.SaveToFile("savedata/stream.dat",2);s.Close();s.Open();
        s.LoadFromFile("savedata/stream.dat");
        if(s.ReadText()!="abc")throw "save";
        s.Position=0;s.SetEOS();s.LineSeparator=10;
        s.WriteText("hello",1);s.WriteText("skip",1);s.WriteText("end");
        s.Position=0;
        if(s.ReadText(2)!="he"||s.Position!=5||s.ReadText(-2)!="llo")throw "text position";
        s.SkipLine();
        var target=new Stream();target.Open();target.WriteText("...!");
        target.Position=0;s.CopyTo(target,3);target.Position=0;
        if(!s.EOS||target.ReadText()!="end!"||s.ReadText()!=null)throw "charset copy";
        target.Close();
        s.Close();
        var fs=new WIN32OLE("Scripting.FileSystemObject");
        fs.getConstant();
        if(fs.ForReading!=1||fs.ForAppending!=8||fs.TristateTrue!=-1)throw "FSO constants";
        var txt="savedata/stream.txt", f=fs.CreateTextFile(txt,true,true);
        f.WriteLine("one");f.WriteBlankLines(1);f.Write("two");f.Close();
        f=fs.OpenTextFile(txt,8,false,-1);f.Write("!");f.Close();
        f=fs.OpenTextFile(txt,1,false,-1);
        if(f.Read(3)!="one"||!f.AtEndOfLine||f.Column!=4)throw "read span";
        f.SkipLine();if(f.ReadLine()!=""||f.Line!=3)throw "blank line";
        f.Skip(1);if(f.ReadAll()!="wo!"||!f.AtEndOfStream)throw "append";
        f.Close();
        var entry=fs.GetFile(txt);
        if(entry.Name!="stream.txt"||entry.Size<=0||entry.ParentFolder.Name!="savedata")throw "file";
        if(!fs.FolderExists("savedata")||fs.GetFolder("savedata").Files.Count<2)throw "folder";
        var opened=entry.OpenAsTextStream(1,-1);
        if(opened.ReadLine()!="one")throw "open by object";
        opened.Close();
        entry.Copy("savedata/renamed.txt");
        var renamed=fs.GetFile("savedata/renamed.txt");renamed.Name="new.txt";
        if(renamed.Name!="new.txt"||!fs.FileExists("savedata/new.txt"))throw "rename";
        renamed.Delete();
        var dst=fs.BuildPath("savedata","copy.bin");
        fs.CopyFile("savedata/stream.dat",dst,false);
        if(!fs.FileExists(dst)||fs.GetBaseName(dst)!="copy")throw "copy";
        fs.DeleteFile(dst);
        if(fs.FileExists(dst))throw "delete";
        var re=new WIN32OLE("VBScript.RegExp");
        re.Pattern="(ab)";re.Global=true;re.IgnoreCase=true;
        var found=re.Execute("xABab");
        if(found.Count!=2||found.Item(1).FirstIndex!=3||found.Item(0).SubMatches.Item(0)!="AB")throw "matches";
        if(re.Replace("abAB","[$1]")!="[ab][AB]")throw "replace";
        var xhr=new WIN32OLE("Msxml2.XMLHTTP.6.0");
        if(xhr.get("readystate")!=0)throw "xmlhttp";
        Debug.message("portable-ole-ok");
    "#.to_vec())],json!({}),"portable-ole-ok");
}

#[test]
fn loopback_server_requires_a_separate_grant_and_dispatches_on_the_vm() {
    use std::net::{TcpListener,TcpStream};
    use std::io::Read;
    use std::time::{Instant,Duration};
    run(&[("startup.tjs",br#"
        Plugins.link("httpserv.dll");
        var s=new SimpleHTTPServer(),denied=false;
        try{s.start();}catch(e){denied=true;}
        if(!denied)throw "unexpected grant";
        Debug.message("listener-denied");
    "#.to_vec())],json!({}),"listener-denied");
    let tmp=tempfile::tempdir().unwrap();
    let assets=tmp.path().join("game");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("startup.tjs"),br#"
        Plugins.link("httpserv.dll");
        var s=new SimpleHTTPServer(0,4,SimpleHTTPServer.cpUTF8);
        s.onRequest=function(r){
            if(r.method!="POST" || r.path!="/test now" || r.form.q!="x y") throw "request";
            return %[text:r.form.name+"!",content_type:"text/plain; charset=UTF-8",status:201];
        };
        var port=s.start();
        if(!port || port!=s.port || s.timeout!=4)throw "port";
        Debug.message("listening="+port);
    "#).unwrap();
    let project=serde_json::from_value(json!({"schema":2,"name":"local",
        "content_revision":"1","assets":"game","canvas":[64,64],
        "clients":[{"name":"game","game":"authored","adapter":"krkr","config":{"canvas":[64,64]}}]})).unwrap();
    let mut registry=AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let mut rt=Runtime::with_asset_root(project,&assets,&tmp.path().join("state"),registry).unwrap();
    rt.host.grant_loopback_http_port(crysirror_core::state::ClientId(1),0).unwrap();
    let end=Instant::now()+Duration::from_secs(10);
    let port=loop{
        rt.tick(1,InputFrame::default()).unwrap();
        let log=rt.inspect()["sessions"][0]["native"]["log_tail"].to_string();
        if let Some((_,s))=log.split_once("listening="){
            break s.split(|c:char|!c.is_ascii_digit()).next().unwrap().parse::<u16>().unwrap();
        }
        assert!(Instant::now()<end,"{log}");
    };
    let task=std::thread::spawn(move||{
        let mut sock=TcpStream::connect(("127.0.0.1",port)).unwrap();
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(sock,"POST /test%20now?q=x+y HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 8\r\n\r\nname=abc").unwrap();
        let mut answer=String::new();sock.read_to_string(&mut answer).unwrap();answer
    });
    while !task.is_finished(){
        rt.tick(1,InputFrame::default()).unwrap();
        assert!(Instant::now()<end);
        std::thread::yield_now();
    }
    let reply=task.join().unwrap();
    assert!(reply.starts_with("HTTP/1.1 201")&&reply.ends_with("abc!"),"{reply} {:?}",rt.inspect()["sessions"][0]["native"]["log_tail"]);
    drop(rt);
    assert!(TcpListener::bind(("127.0.0.1",port)).is_ok());
}

#[test]
fn window_messenger_routes_direct_broadcast_and_deferred_messages() {
    run(&[("startup.tjs",br#"
        Plugins.link("messenger.dll");Plugins.link("msgreceiver.dll");
        var a=new Window(),b=new Window(),calls=0;
        if(!a.HWND||a.HWND==b.HWND)throw "ids";
        b.messageEnable=true;
        b.receive=function(data,w,l){global.calls+=data+w+l;};
        b.registerUserMessageReceiver(0,123,"receive",4);
        a.sendUserMessage(123,1,2);
        if(calls!=7)throw "broadcast";
        b.sendUserMessage(123,1,2);
        if(calls!=7)throw "self";
        b.registerUserMessageReceiver(1,123);
        a.sendUserMessageDirect(b.HWND,123,2,3);
        if(calls!=7)throw "unregister";
        b.onCopyData=function(s){if(s=="value")global.calls++;};
        b.onMessageReceived=function(k,s){if(k=="K"&&s=="value")global.calls++;};
        wmrStart(b);a.sendMessageDirect(b.HWND,"K","value");wmrStop(b);
        a.sendMessage("K","value");
        if(calls!=10)throw "copydata";
        b.registerUserMessageReceiver(0,"test",function(d,w,l){
            if(d+w+l==6 && global.calls==11)Debug.message("messenger-ok");
        },1);
        a.postUserMessageDirect(b.HWND,"test",2,3);
        calls++;
    "#.to_vec())],json!({}),"messenger-ok");
}

#[test]
fn live_wave_filter_replacement_preserves_the_playing_voice() {
    let samples=vec![200i16;44100];
    run(&[("voice.wav",wav(&samples,44100)),("startup.tjs",br#"
        Plugins.link("wfBasicEffect.dll");
        Plugins.link("wfTypicalDSP.dll");
        var w=new WaveSoundBuffer(null);
        var v=new WaveSoundBuffer.StkFreeVerb();
        var f=new WaveSoundBuffer.WaveDSPFilter("LowPass","Butterworth");
        w.filters.add(v);w.filters.add(f);
        w.open("voice.wav");w.looping=true;w.play();
        if(w.totalSamples!=88200)throw "initial tail";
        v.extend=500;f.setParams(void,2,3000);
        var timer=new Timer(function(){
            if(global.w.totalSamples==66150 && global.w.status=="play"){
                global.timer.enabled=false;
                Debug.message("live-parameters");
            }
        },"");
        timer.interval=10;timer.enabled=true;
    "#.to_vec())],json!({}),"live-parameters");
}

#[test]
fn progress_window_runs_across_owner_steps_and_releases_its_widgets(){
    run(&[("startup.tjs",br#"
        Plugins.link("windowExProgress.dll");
        var w=new Window();
        w.startProgress(%[progressBarStyle:Window.PBS_VERTICAL,progressBarHeight:42,cancelButtonEnable:false]);
        var duplicate=false;
        try{w.startProgress(%[]);}catch(e){duplicate=true;}
        if(!duplicate||w.doProgress(25)||w.doProgress(100))throw "progress";
        w.endProgress();
        var stale=false;
        try{w.doProgress(42);}catch(e){stale=true;}
        if(!stale)throw "stale";
        w.startProgress(%[cancelButtonWidth:56,cancelButtonTop:38]);
        w.doProgress(50);
        w.endProgress();
        Debug.message("progress-ok");
    "#.to_vec())],json!({}),"progress-ok");
}

#[test]
fn psd_adjustments_compose_without_a_stored_preview_and_crop(){
    run(&[("art.psd",psd_fixture(true)),("startup.tjs",br#"
        Plugins.link("psd.dll");
        var doc=new PSD();doc.load("art.psd");
        if(!doc.getLayerInfo(1).adjustment_valid)throw "missing adjustment";
        var w=new Window(),root=new Layer(w,null),l=new Layer(w,root);
        if(!doc.getBlend(l,1,0,2,2)||l.imageWidth!=2)throw "crop";
        if(l.getMainPixel(0,0)!=0xf5cda5 || l.getMaskPixel(1,1)!=128)throw "adjustment";
        Debug.message("psd-adjust-ok");
    "#.to_vec())],json!({}),"psd-adjust-ok");
}

#[test]
fn gamepad_port_samples_physical_controllers_and_observes_disconnect(){
    use crysirror_core::service::{ControllerInputSample,InputSourcesFrame};
    let tmp=tempfile::tempdir().unwrap();
    let assets=tmp.path().join("game");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("startup.tjs"),br#"
        Plugins.link("gamepad.dll");
        var p=new GamepadPort();p.initialize(0);
        var pad=p.getController(0);
        if(p.count!=1||pad.id!=7||pad.buttons[0]!=1||pad.axes[0]!=-0.5||p.getController(1)!==null)throw "snapshot";
        var second=p.getController(0);
        pad.update();
        if(!(pad instanceof "Gamepad") || pad.name!="Controller 7" || pad.type!=gpXInput || gpDIButton32!=43)throw "controller";
        if(pad.keyState!=(gpButtonA|gpButtonDpadUp|gpLeftAxisX|gpRightAxisY|gpRightTrigger))throw "keys "+pad.keyState;
        if(pad.leftThumbStickX >= 0 || pad.leftThumbStickX <= -0.5 || pad.rightThumbStickY != 1 || pad.rightTrigger!=0.75)throw "axes";
        if(pad.buttonACount!=gpTouchDown || pad.degitalUpCount!=1 || pad.analogLeftLeftCount!=1 || pad.analogRightUpCount!=1 || pad.buttonRightTriggerCount!=1 || pad.buttonBCount!=-1)throw "press";
        pad.update();
        if(second.buttonACount!=0||pad.buttonACount!=2||pad.buttonBCount!=-2)throw "hold";
        var denied=false;
        try { var readback=pad.leftVibration; } catch(e) { denied=true; }
        if(!denied)throw "vibration must be write-only";
        pad.leftVibration=-1;
        pad.rightVibration=3;
        p.update();
        pad.id=99;
        pad.leftVibration=0.5;
        Debug.message("controller-connected");
        var timer=new Timer(function(){
            global.p.update();
            if(!global.p.count && global.p.getController(0)===null){
                global.timer.enabled=false;
                global.pad.update();
                if(global.pad.keyState!=0 || global.pad.buttonACount!=gpTouchLiftoff || global.pad.analogLeftLeftCount!=0 || global.pad.rightTrigger!=0)throw "release";
                global.pad.update();
                if(global.pad.buttonACount!=-1)throw "idle";
                Debug.message("controller-disconnected");
            }
        },"");
        timer.interval=10;timer.enabled=true;
    "#).unwrap();
    let project=serde_json::from_value(json!({"schema":2,"name":"pad","content_revision":"1","assets":"game","canvas":[64,64],
        "clients":[{"name":"game","game":"authored","adapter":"krkr","config":{"canvas":[64,64]}}]})).unwrap();
    let mut registry=AdapterRegistry::default();
    crysirror_krkr::register(&mut registry).unwrap();
    let mut rt=Runtime::with_asset_root(project,&assets,&tmp.path().join("state"),registry).unwrap();
    let mut sample=ControllerInputSample{id:7,..Default::default()};
    sample.buttons[0]=1.;sample.buttons[13]=1.;sample.axes[0]=-0.5;sample.axes[3]=1.;sample.axes[5]=0.75;
    let mut controllers=vec![sample];
    for _ in 0..100{
        rt.host.publish_input_sources(InputSourcesFrame{controller_backend:true,controllers:controllers.clone(),..Default::default()}).unwrap();
        rt.tick(16,InputFrame::default()).unwrap();
        let log=rt.inspect()["sessions"][0]["native"]["log_tail"].to_string();
        if log.contains("controller-connected") && !controllers.is_empty() {
            assert_eq!(rt.host.controller_rumble().get(&7), Some(&[32767, 65535]));
            controllers.clear();
        } else if controllers.is_empty() {
            assert!(rt.host.controller_rumble().is_empty());
        }
        if log.contains("controller-disconnected"){return;}
    }
    panic!("no disconnect callback");
}

#[test]
fn gles_capture_uses_texture_snapshot_and_clips_in_layer_coordinates() {
    run(
        &[(
            "startup.tjs",
            br#"
        Plugins.link("krkrgles.dll");
        var w=new Window(), root=new Layer(w,null), src=new Layer(w,root), dest=new Layer(w,root);
        var gl=new GLESAdaptor(w), tex=new GLESTexture();
        src.setImageSize(2,1); src.fillRect(0,0,2,1,0xff112233);
        tex.load(src);
        src.fillRect(0,0,2,1,0xffabcdef);
        if(tex.width!=2 || tex.height!=1 || gl.screenWidth!=32) throw "texture";
        gl.setScreenSize(3,1);
        gl.capture(dest,function(width,height,texture) {
            if(width!=3 || height!=1) throw "dimensions";
            gl.setClipRect(2,0,1,1);
            gl.copyLayer(texture,1,0);
            gl.clearClipRect();
        },tex,0xff010203);
        if(dest.width!=3 || dest.getMainPixel(1,0)!=0x010203 ||
           dest.getMainPixel(2,0)!=0x112233) throw "clip or snapshot";
        gl.unpremultiply=true;
        src.fillRect(0,0,1,1,0x80000000);
        var mask=new GLESTexture(); mask.load(src);
        gl.capture(dest,function(width,height,texture) {
            gl.beginMaskClip();
            gl.beginEffect();
            gl.copyLayer(texture,0,0);
            gl.endEffect([%[cmd:"grayscale"]],128);
            gl.endMaskClip(mask,0,0);
            gl.beginStencilClip(mask,1,0,129);
            gl.copyLayer(texture,1,0);
            gl.endStencilClip();
        },tex,0);
        if(dest.getMaskPixel(0,0)!=64 || dest.getMaskPixel(1,0)!=128 ||
           dest.getMaskPixel(2,0)!=255 || dest.getMainPixel(2,0)!=0x112233) throw "effect mask";
        var gray=dest.getMainPixel(1,0);
        if((gray&255)!=((gray>>8)&255))throw "grayscale";
        Debug.message("gles-ok");
    "#
            .to_vec(),
        )],
        json!({}),
        "gles-ok",
    );
}

#[test]
fn threepp_capture_keeps_the_nearer_textured_box_when_a_farther_box_is_drawn_last() {
    run(
        &[(
            "startup.tjs",
            br#"
        Plugins.link("krkrgles.dll");
        Plugins.link("krkrthreepp.dll");
        var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root), src=new Layer(w,root);
        src.setImageSize(2,2);
        src.fillRect(0,0,2,2,0xff3366ee);
        var gl=new GLESAdaptor(w);
        gl.setScreenSize(32,32);
        gl.unpremultiply=true;
        var renderer=new Threepp.GLRenderer(gl,32,32), scene=new Threepp.Scene();
        var cam=new Threepp.PerspectiveCamera(50,1,0.1,100);
        cam.setPosition(0,0,3);
        cam.lookAt(0,0,0);
        var geom=new Threepp.BoxGeometry(1,1,1), group=new Threepp.Group();
        var front=new Threepp.MeshBasicMaterial(), back=new Threepp.MeshBasicMaterial();
        front.setMap(textureFromLayer(src));
        back.color=0xff0000;
        group.add(new Threepp.Mesh(geom,front));
        scene.add(group);
        var farBox=new Threepp.Mesh(geom,back);
        farBox.setPosition(0,0,-2);
        scene.add(farBox);
        var rejected=false;
        try { group.add(scene); } catch(e) { rejected=true; }
        if(!rejected) throw "cycle accepted";
        gl.capture(dest,function(width,height,p) {
            renderer.onBeginScene(width,height);
            renderer.render(scene,cam);
            renderer.onEndScene();
        },null,0);
        if((dest.getMainPixel(16,16)&0xffffff)!=0x3366ee) throw "texture or depth";
        var material=new Threepp.MeshStandardMaterial();
        material.metalness=1;
        material.roughness=0.3;
        material.emissive=0x00cc22;
        var mesh=new Threepp.Mesh(new Threepp.PlaneGeometry(2,2),material);
        scene=new Threepp.Scene();
        scene.add(mesh);
        function drawMaterial(width,height,p) {
            renderer.onBeginScene(width,height);
            renderer.render(scene,cam);
            renderer.onEndScene();
        }
        gl.capture(dest,drawMaterial,null,0);
        if((dest.getMainPixel(13,19)&0xffffff)!=0x00cc22) throw "emissive";
        var phong=new Threepp.MeshPhongMaterial();
        phong.emissive=0xcc4400;
        phong.wireframe=true;
        phong.wireframeLinewidth=2;
        mesh.setMaterial(phong);
        gl.capture(dest,drawMaterial,null,0);
        if(dest.getMaskPixel(13,19)!=0 || (dest.getMainPixel(16,16)&0xffffff)!=0xcc4400) throw "wireframe";
        Debug.message("scene-depth-ok");
    "#
            .to_vec(),
        )],
        json!({}),
        "scene-depth-ok",
    );
}

#[test]
fn visual_plugin_properties_and_livliv_clone_state() {
    let png = crysirror_image::encode_png_pixels(1, 1, &[230, 20, 60, 255]).unwrap();
    let model = br#"{
        "format":"livliv-model","version":4,"name":"red","canvas":[256,256],
        "anchors":{"head":{"cx":128,"cy":80,"rx":40,"ry":48},"face":[88,40,168,130],
            "neck_y":130,"top_y":20,"bottom_y":250,"hair_root_y":40},
        "expressions":[{"id":"happy","label":{"en":"Happy"}}],
        "layers":[
            {"id":"body","name":"body","group":"body","texture":"textures/red.png","x":64,"y":120,"w":128,"h":130},
            {"id":"face","name":"face","group":"head","texture":"textures/red.png","x":88,"y":40,"w":80,"h":90},
            {"id":"smile","name":"smile","group":"head","role":"expr","expression":"happy",
                "texture":"textures/red.png","x":120,"y":100,"w":16,"h":8}]
    }"#;
    run(
        &[
            ("avatar/model.json", model.to_vec()),
            ("avatar/textures/red.png", png),
            (
                "startup.tjs",
                br#"
            Plugins.link("krkrgles.dll");
            Plugins.link("krkrlive2d.dll");
            Plugins.link("krkreffekseer.dll");
            Plugins.link("krkrlivliv.dll");
            var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root), gl=new GLESAdaptor(w);
            var ld=new Live2DDevice(gl), live=new Live2DPlayer(ld);
            if(live.isMosaicModel() || live.isPlaying() || live.getParameterCount()!=0) throw "empty Live2D model";
            var ed=new EffekseerDevice(gl), effect=new EffekseerPlayer(ed);
            effect.setCoord(5,7);
            effect.setRotate(1,2,3);
            if(effect.playing || effect.getCoord().y!=7 || effect.getRotate().z!=3 ||
               effect.getRenderMatrix().m22!=1) throw "particle defaults";
            var p=new LivLivPlayer();
            if(p.loaded || p.actions.count!=32 || p.parameters.count==0) throw "empty player";
            p.load("avatar/model.json");
            if(!p.loaded || p.name!="red" || p.width!=256 || p.storage!="avatar/model.json") throw "load";
            p.setMatrix(1,0,0,0,1,0);
            if(p.hitTest(128,104).find("smile")>=0 || p.hitTest(128,60)[0]!="face") throw "expression off";
            if(!p.setExpression("happy",1,0) || p.setExpression("nope")) throw "set expression";
            p.progress(16);
            if(p.expression!="happy" || p.hitTest(128,104).find("smile")<0) throw "expression on";
            var other=p.clone();
            other.setMatrix(1,0,0,0,1,0);
            other.setLayerVisible("face",false);
            if(other.hitTest(128,60).find("face")>=0 || p.hitTest(128,60).find("face")<0) throw "shared pose";
            if(other.expression!="" || other.layers[1].visible) throw "own face";
            if(!p.setTuning("hair_back",0.5) || p.setTuning("unknown",1) || p.getTuning("hairBack")!=0.5) throw "set tuning";
            p.physicsScale=0.5;
            p.progress(16); p.resetPhysics();
            var third=p.clone();
            if(third.getTuning("hairBack")!=0.5 || third.physicsScale!=1) throw "cloned tuning";
            p.setParameter("angleX",20); p.progress(500);
            if(p.getParameter("angleX")!=20 || p.getShownParameter("angleX")<=0) throw "parameters";
            gl.setScreenSize(64,64);
            gl.capture(dest,function(width,height) { p.fit(0,0,width,height); if(!p.render()) throw "render"; },null,0);
            var lit=0;
            for(var y=0;y<64;y++) for(var x=0;x<64;x++) if(dest.getMainPixel(x,y)&0xff0000) lit++;
            if(lit<100) throw "drawn "+lit;
            Debug.message("visual-state-ok");
        "#
                .to_vec(),
            ),
        ],
        json!({}),
        "visual-state-ok",
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn clip_load_returns_false_on_malformed_input_and_clear_resets_error() {
    run(
        &[(
            "startup.tjs",
            br#"
        Plugins.link("clipfile.dll");
        var doc=new CLIP();
        if(doc.loadOctet(<% 43 53 46 %>) || doc.is_loaded || doc.error=="") throw "bad CLIP";
        doc.clearData();
        if(doc.error!="" || doc.layer_count!=-1) throw "CLIP clear";
        Debug.message("clip-error-ok");
    "#
            .to_vec(),
        )],
        json!({}),
        "clip-error-ok",
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn clip_media_exposes_named_readers_and_masked_layer_pixels() -> anyhow::Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    db.execute_batch(
        "CREATE TABLE Canvas AS SELECT 2 CanvasWidth, 1 CanvasHeight, 1 CanvasRootFolder, 72 CanvasResolution;
         CREATE TABLE Mipmap AS SELECT 4 MainId, 5 BaseMipmapInfo;
         CREATE TABLE MipmapInfo AS SELECT 5 MainId, 6 Offscreen;
         CREATE TABLE Offscreen(MainId, Attribute, BlockData);
         CREATE TABLE Layer(MainId, LayerName, LayerType, LayerFolder, LayerVisibility,
            LayerOpacity, LayerComposite, LayerClip, LayerFirstChildIndex, LayerNextIndex,
            LayerRenderMipmap, LayerLayerMaskMipmap);
         INSERT INTO Layer VALUES(1,'root',0,1,1,256,0,0,2,0,0,0);
         INSERT INTO Layer VALUES(2,'Group',0,1,1,256,0,0,3,0,0,0);
         INSERT INTO Layer VALUES(3,'Color/A',3,0,1,256,0,0,0,0,4,7);
         INSERT INTO Mipmap VALUES(7,8);
         INSERT INTO MipmapInfo VALUES(8,9);"
    )?;
    let mut attr = vec![0u8; 194];
    for (p, name) in [(16, "Parameter"), (118, "InitColor"), (160, "BlockSize")] {
        attr[p..p + 4].copy_from_slice(&9u32.to_be_bytes());
        for (i, ch) in name.encode_utf16().enumerate() {
            attr[p + 4 + 2 * i..p + 6 + 2 * i].copy_from_slice(&ch.to_be_bytes());
        }
    }
    for (p, n) in [
        (38, 2u32),
        (42, 1),
        (46, 1),
        (50, 1),
        (62, 4),
        (94, 256),
        (98, 256),
        (140, 20),
        (144, 1),
        (148, 0x3366eeff),
        (182, 12),
    ] {
        attr[p..p + 4].copy_from_slice(&n.to_be_bytes());
    }
    db.execute("INSERT INTO Offscreen VALUES(6,?1,NULL)", [&attr])?;
    attr[62..66].fill(0);
    attr[151] = 128;
    db.execute("INSERT INTO Offscreen VALUES(9,?1,NULL)", [&attr])?;
    let data = db.serialize(rusqlite::MAIN_DB)?;
    let mut clip = b"CSFCHUNK".to_vec();
    clip.extend_from_slice(&(data.len() as u64 + 56).to_be_bytes());
    clip.extend_from_slice(&24u64.to_be_bytes());
    clip.extend_from_slice(b"CHNKSQLi");
    clip.extend_from_slice(&(data.len() as u64).to_be_bytes());
    clip.extend_from_slice(&data);
    clip.extend_from_slice(b"CHNKFoot");
    clip.extend_from_slice(&0u64.to_be_bytes());
    run(&[
        ("sub/art.clip",clip),
        ("startup.tjs",br#"
            Plugins.link("clipfile.dll");
            Plugins.link("fstat.dll");
            var doc=new CLIP();
            if(!doc.load("sub/art.clip")) throw doc.error;
            var byName="clip://art.clip/root/group/color_a.bmp", byId="clip://ART.CLIP/id/3.bmp";
            if(!Storages.isExistentStorage(byName) || Storages.getPlacedPath(byId)!=byId)
                throw "clip media lookup";
            if(Storages.dirlist("clip://art.clip/id/")[0]!="3.bmp") throw "clip listing";
            var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
            dest.loadImages(byName);
            if((dest.getMainPixel(0,0)&0xffffff)!=0x3366ee || dest.getMaskPixel(0,0)!=128) throw "masked layer";
            Debug.message("clip-media-ok");
        "#.to_vec()),
    ], json!({}), "clip-media-ok");
    Ok(())
}

#[test]
fn resource_rw_close_discards_edits_requiring_section_growth() {
    // Data-only PE32 with an empty 96-byte resource directory. A single
    // numeric entry needs 88 bytes of headers before its payload.
    let mut pe = vec![0u8; 1024];
    pe[..2].copy_from_slice(b"MZ");
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    for (at, value) in [(0x84, 0x14cu16), (0x86, 1), (0x94, 224), (0x98, 0x10b)] {
        pe[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    for (at, value) in [
        (0x3c, 0x80u32), (0xb4, 0x400000), (0xd0, 0x2000), (0xd4, 512),
        (0xf4, 16), (0x108, 0x1000), (0x10c, 96),
        (0x180, 512), (0x184, 0x1000), (0x188, 512), (0x18c, 512),
    ] {
        pe[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    pe[0x178..0x17d].copy_from_slice(b".rsrc");
    run(&[
        ("resources.bin", pe),
        ("startup.tjs", br#"
            Plugins.link("resourceRW.dll");
            var w = new ResourceWriter("resources.bin");
            w.writeFromOctet(10, 1, <% 01 02 03 04 05 06 07 08 09 %>);
            if (w.close() !== void) throw "unexpected close result";
            var closed = false;
            try { w.writeFromOctet(10, 1, <% 01 %>); } catch(e) { closed = true; }
            if (!closed) throw "writer still open";
            w.close();
            var r = new ResourceReader("resources.bin");
            if (r.isExistentResource(10, 1)) throw "partial write";
            Debug.message("resource-no-growth");
        "#.to_vec()),
    ], json!({}), "resource-no-growth");
}

#[test]
fn resource_rw_icon_and_version_helpers_roundtrip() {
    run(&[("startup.tjs",br#"
        Plugins.link("resourceRW.dll");
        var i=new ResourceIconImage(<% 00 00 01 00 01 00 10 10 00 00 01 00 20 00 01 00 00 00 16 00 00 00 44 %>);
        if(i.count!=1||i.isCursor||i.getImage(0)!=<% 44 %>)throw "image";
        i.setID(0,12);i.setHotSpot(0,4,5);
        var group=new ResourceIconGroup(i);
        var j=(new ResourceIconGroup(group.toOctet())).toIcon();
        if(!j.isCursor||j.getID(0)!=12||j.getHotSpot(0)[1]!=5)throw "group";
        j.setImage(0,i.getImage(0));
        if(j.toOctet()!=i.toOctet())throw "cursor";
        var a=new ResourceVersionInfo(0x041104b0);
        if(!a.changeString("Title","Test",0x041104b0)||!a.copyLang(0x041104b0,0x040904b0))throw "translation";
        var b=new ResourceVersionInfo();
        if(!b.fromOctet(a.toOctet())||b.getLangList()[1]!=0x040904b0)throw "version";
        if(!b.removeLang(0x041104b0)||!b.addLang(0x041104b0))throw "language";
        Debug.message("resources-ok");
    "#.to_vec())],json!({}),"resources-ok");
}

#[test]
fn gpu_canvas_draws_fills_textures_offscreens_and_stencil_clips() {
    run(
        &[(
            "startup.tjs",
            br#"
        var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
        dest.setImageSize(8,8);
        var b=new Bitmap(2,2), k=new Bitmap(2,2);
        var px=[0xff0000,0x00ff00,0x0000ff,0xffffff];
        for(var i=0;i<4;i++){
            b.setPixel(i%2,i\2,0xff000000|px[i]); b.setMaskPixel(i%2,i\2,255);
            k.setPixel(i%2,i\2,0xff0000ff); k.setMaskPixel(i%2,i\2,255);
        }
        var t=new Texture(b), blue=new Texture(k), off=new Offscreen(2,2), shot=new Bitmap(2,2);
        if(t.width!=2 || t.memoryWidth!=2 || t.isGray || !t.isPowerOfTwo) throw "texture";
        var m=new Matrix32(); m.setTranslate(4,0); m.scale(2,2);
        if(m.m11!=2 || m.m31!=4) throw "matrix32 "+m.m11+" "+m.m31;
        var m4=new Matrix44(); m4.setTranslate(1,2,3);
        if(m4.m41!=1 || m4.m43!=3) throw "matrix44";
        function checkOutputs(a,b) {
            var x=1,y=2,z=3,w=1;
            a.transform(x,y);
            if(x!=6 || y!=4)throw "transform outputs";
            b["mulVector"](x,y,z,w);
            if(x!=7 || y!=6 || z!=6 || w!=1)throw "mulVector outputs";
            x=0; y=0; z=0;
            var id=new Matrix44();
            Matrix44.project(id,id,new Rect(10,20,110,60),x,y,z);
            if(x!=60 || y!=40 || z!=0.5)throw "project outputs";
        }
        checkOutputs(m,m4);
        var gc=new GLCompositor(w), c=gc.canvas;
        gc.capture(dest,function(width,height){
            if(width!=8 || height!=8 || c.width!=8) throw "size";
            c.fill(2,2,0xff102030);
            c.matrix.setTranslate(4,0);
            c.drawTexture(t);
            c.renderTarget=off;
            c.matrix.reset();
            c.fill(2,2,0xff00ff00);
            c.renderTarget=void;
            c.matrix.setTranslate(0,4);
            c.drawTexture(off);
            c.matrix.setTranslate(2,4);
            c.drawTransition(t,blue,0.5);
            c.matrix.reset();
            c.capture(shot,4,0,2,2);
            c.beginStencilClip(t,6,6);
            c.fill(8,8,0xffaabbcc);
            c.endStencilClip();
        },void,0xff000000);
        var at=function(x,y){return dest.getMainPixel(x,y)&0xffffff;};
        if(at(0,0)!=0x102030 || at(1,1)!=0x102030 || at(2,2)!=0) throw "fill "+at(0,0);
        if(at(4,0)!=0xff0000 || at(5,0)!=0x00ff00 || at(4,1)!=0x0000ff || at(5,1)!=0xffffff) throw "texture "+at(4,0)+" "+at(5,0);
        if(at(0,4)!=0x00ff00 || at(1,5)!=0x00ff00) throw "offscreen "+at(0,4);
        var x=at(2,4);
        // The crossfade program weights the second image b/a/(1-b+b/a): 2/3 at phase 0.5.
        if(((x>>16)&255)<84 || ((x>>16)&255)>86 || (x&255)<169 || (x&255)>171) throw "transition "+x;
        if((shot.getPixel(1,0)&0xffffff)!=0x00ff00 || (shot.getPixel(0,1)&0xffffff)!=0x0000ff) throw "capture";
        if(at(6,6)!=0xaabbcc || at(7,7)!=0xaabbcc || at(5,6)!=0 || at(6,5)!=0) throw "stencil "+at(6,6)+" "+at(5,6);
        Debug.message("gpu-canvas-ok");
    "#
            .to_vec(),
        )],
        json!({}),
        "gpu-canvas-ok",
    );
}

#[test]
fn gpu_canvas_hosts_mesh_plugins_and_effects() {
    let png = crysirror_image::encode_png_pixels(1, 1, &[230, 20, 60, 255]).unwrap();
    let model = br#"{
        "format":"livliv-model","version":4,"name":"red","canvas":[256,256],
        "anchors":{"head":{"cx":128,"cy":80,"rx":40,"ry":48},"face":[88,40,168,130],
            "neck_y":130,"top_y":20,"bottom_y":250,"hair_root_y":40},
        "layers":[{"id":"body","name":"body","group":"body","texture":"textures/red.png","x":64,"y":120,"w":128,"h":130}]
    }"#;
    run(
        &[
            ("avatar/model.json", model.to_vec()),
            ("avatar/textures/red.png", png),
            (
                "startup.tjs",
                br#"
            Plugins.link("krkrlivliv.dll");
            var w=new Window(), root=new Layer(w,null), dest=new Layer(w,root);
            dest.setImageSize(64,64);
            var p=new LivLivPlayer();
            p.load("avatar/model.json");
            p.progress(16);
            var gc=new GLCompositor(w), c=gc.canvas;
            gc.capture(dest,function(width,height) {
                p.fit(0,0,32,64);
                // The plug-in mesh takes the Canvas matrix.
                c.matrix.setTranslate(32,0);
                if(!p.render()) throw "render";
                c.matrix.reset();
                c.beginEffect();
                c.fill(8,8,0xff4080c0);
                c.endEffect([%[cmd:"grayscale"]]);
            },null,0);
            var lit=0, left=0;
            for(var y=0;y<64;y++) for(var x=0;x<64;x++) if(dest.getMainPixel(x,y)&0xff0000) { lit++; if(x<32 && y>=8) left++; }
            if(lit<100 || left!=0) throw "mesh "+lit+" "+left;
            var g=dest.getMainPixel(2,2)&0xffffff;
            if(g==0 || (g&255)!=((g>>8)&255) || (g&255)!=((g>>16)&255)) throw "effect "+g;
            Debug.message("gpu-mesh-ok");
        "#
                .to_vec(),
            ),
        ],
        json!({}),
        "gpu-mesh-ok",
    );
}

#[test]
fn squirrel_nested_receivers_preserve_identity() {
    run(
        &[
            ("startup.tjs", include_bytes!("fixtures/squirrel_nested.tjs").to_vec()),
            ("nested.nut", include_bytes!("fixtures/nested.nut").to_vec()),
        ],
        json!({}),
        "SQ-nested-ok",
    );
}

#[test]
fn squirrel_context_constructs_tjs_class_and_overrides_callback(){
    run(&[("startup.tjs",br#"
        Plugins.link("squirrel.dll");
        class BridgeParent {
            var value=0;
            function BridgeParent(n) { value=n; }
            function readValue() { return value; }
        }
        class BridgeChild extends BridgeParent {
            function BridgeChild(n) { super.BridgeParent(n); }
            function onChange(n) { return n; }
        }
        var obj=Scripts.execStorageSQ("bridge.nut");
        if(obj.readValue()!=40 || obj.onChange(2)!=42)throw "SQ method";
        if(obj.callSQ("extra",2)!=82||obj.extra(3)!=83||obj.step!=2)throw "SQ extension";
        obj.step=3;
        if(obj.extra(2)!=122||!Scripts.execSQ("return vargv[0]==derived;",obj))throw "SQ receiver";
        obj.value=12;
        if(Scripts.execSQ("return derived.readValue();")!=12 || obj.onChange(2)!=14)throw "SQ update";
        if(!Scripts.execSQ("return derived.tjsIsValid();"))throw "SQ valid";
        invalidate obj;
        if(Scripts.execSQ("return derived.tjsIsValid();"))throw "SQ invalid";
        Debug.message("SQ-bridge-ok");
    "#.to_vec()),("bridge.nut",br#"
        local Base=createTJSClass("BridgeChild","BridgeParent");
        class Child extends Base {
            step=2;
            function extra(n){return this.readValue()*this.step+n;}
            constructor(n){base.constructor(n);this.tjsOverride("onChange");}
            function onChange(n){return this.readValue()+n;}
        }
        derived <- Child(39);
        derived.value+=1;
        return derived;
    "#.to_vec())],json!({}),"SQ-bridge-ok");
}

#[cfg(all(feature="flash",not(any(target_arch="wasm32",target_os="vita",target_os="horizon"))))]
#[test]
#[ignore = "needs a wgpu offscreen adapter"]
fn core_flash_avm1_controls(){
    // Authored FWS v7, one labelled frame on a 16x16 stage.
    let swf=vec![70,87,83,7,35,0,0,0,80,0,160,0,10,0,0,24,1,0,67,2,255,0,0,198,10,105,110,116,114,111,0,64,0,0,0];
    run(&[("startup.tjs",include_bytes!("fixtures/flash_behavior.tjs").to_vec()),("test.swf",swf)],json!({}),"classic-ok");
}

#[cfg(all(feature="flash",not(any(target_arch="wasm32",target_os="vita",target_os="horizon"))))]
#[test]
#[ignore = "needs an offscreen Flash renderer"]
fn flash_player_levels_and_nested_labels() {
    fn tag(data: &mut Vec<u8>, id: u16, payload: &[u8]) {
        assert!(payload.len() < 63);
        data.extend(((id << 6) | payload.len() as u16).to_le_bytes());
        data.extend(payload);
    }
    fn finish(mut bytes: Vec<u8>) -> Vec<u8> {
        bytes.extend([64, 0, 0, 0]); // ShowFrame and End
        let size = bytes.len() as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes
    }
    fn overlay(label: &[u8], rgb: [u8; 3]) -> Vec<u8> {
        let mut swf = square_swf();
        swf[16] = 1;
        swf.drain(18..23); // transparent outside the square
        let i = swf.windows(7).position(|p| p == [1, 0, 0, 255, 0, 0, 16]).unwrap();
        swf[i + 2..i + 5].copy_from_slice(&rgb);
        swf.truncate(swf.len() - 8);
        tag(&mut swf, 43, label);
        finish(swf)
    }
    // A two-frame DefineSprite named panel on a labelled red stage.
    let mut root = vec![70,87,83,7,0,0,0,0,80,0,160,0,10,0,0,24,1,0,67,2,255,0,0];
    let mut panel = vec![1,0,2,0];
    for label in [b"idle\0".as_slice(), b"pressed\0"] {
        tag(&mut panel, 43, label);
        tag(&mut panel, 1, &[]);
    }
    tag(&mut panel, 0, &[]);
    tag(&mut root, 39, &panel);
    tag(&mut root, 26, b"\x22\x01\0\x01\0panel\0");
    tag(&mut root, 43, b"base\0");
    run(&[
        ("startup.tjs", include_bytes!("fixtures/flash_levels.tjs").to_vec()),
        ("root.swf", finish(root)),
        ("broken.swf", b"bad".to_vec()),
        ("green.swf", overlay(b"green\0", [0,255,0])),
        ("blue.swf", overlay(b"blue\0", [0,0,255])),
    ], json!({}), "levels-ok");
}
