// Copyright (c) 2026 CrySirror contributors.
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. https://mozilla.org/MPL/2.0/.
//! Authored, VM-independent commands -> shared engine scene -> actual GPU.
use crysirror_core::{service::InputFrame, state::ClientId};
use crysirror_runtime::Runtime;
use crysirror_scene::ServiceBatch;
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::json;
use std::sync::Arc;
fn submit(rt: &mut Runtime, commands: serde_json::Value) {
    let batch: ServiceBatch = serde_json::from_value(json!({"layers":commands})).unwrap();
    rt.host.engine.submit(ClientId(1), &batch).unwrap();
}
fn node(
    id: u32,
    parent: Option<u32>,
    order: i32,
    rect: [u32; 4],
    color: [u8; 4],
    visible: bool,
) -> serde_json::Value {
    json!({"op":"put","layer":{"id":id,"parent":parent,"order":[0,order],"rect":rect,"paint":{"kind":"solid","color":color},"visible":visible}})
}
fn capture(renderer: &mut Renderer, rt: &mut Runtime) -> image::RgbaImage {
    renderer
        .set_engine_frame(rt.host.engine.frame([8, 4]).unwrap())
        .unwrap();
    renderer
        .capture(&rt.host.scene, &mut rt.assets, [8, 4], [0; 4])
        .unwrap()
}
fn begin(rt: &mut Runtime, effect: serde_json::Value, elapsed: u64) {
    submit(
        rt,
        json!([{"op":"begin_crossfade_effect","id":1,"source":10,"duration_ms":1000,"effect":effect}]),
    );
    rt.tick(elapsed, InputFrame::default()).unwrap();
}
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn scroll_preserves_stripes_in_all_directions_and_stay_modes() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    let project = dir.path().join("project.json");
    std::fs::write(&project, serde_json::to_vec(&json!({
        "schema":2,"name":"scroll","content_revision":"1","assets":"assets","canvas":[8,4],
        "clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]
    })).unwrap()).unwrap();
    let mut rt = Runtime::load(&project, &dir.path().join("state")).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    for (edge, horizontal, reverse) in [
        ("left", true, false), ("top", false, false), ("right", true, true), ("bottom", false, true),
    ] {
        let length = if horizontal { 8 } else { 4 };
        let phase = length / 4;
        let mut nodes = vec![
            node(1, None, 0, [0,0,8,4], [0;4], true),
            node(10, None, 1, [0,0,8,4], [0;4], false),
        ];
        for i in 0..length {
            let rect = if horizontal { [i,0,1,4] } else { [0,i,8,1] };
            nodes.push(node(20+i, Some(1), i as i32, rect, [24*(i as u8+1),0,0,255], true));
            nodes.push(node(40+i, Some(10), i as i32, rect, [0,24*(i as u8+1),0,255], true));
        }
        submit(&mut rt, json!(nodes));
        for stationary in [None, Some("outgoing"), Some("incoming")] {
            begin(&mut rt, json!({"kind":"scroll","from":edge,"stationary":stationary}), 250);
            let frame = capture(&mut renderer, &mut rt);
            for i in 0..length {
                let incoming = if reverse { i >= length - phase } else { i < phase };
                let fixed = stationary == Some(if incoming { "incoming" } else { "outgoing" });
                let source = if fixed {
                    i
                } else if reverse {
                    (i + phase) % length
                } else {
                    (i + length - phase) % length
                };
                let value = 24 * (source as u8 + 1);
                let expected = if incoming { [0,value,0,255] } else { [value,0,0,255] };
                let (x, y) = if horizontal { (i,1) } else { (1,i) };
                assert_eq!(frame.get_pixel(x,y).0, expected, "{edge} {stationary:?} pixel {i}");
            }
            submit(&mut rt, json!([{"op":"end_crossfade","id":1}]));
        }
        submit(&mut rt, json!([{"op":"remove","id":1},{"op":"remove","id":10}]));
    }
}

#[test]
fn transition_shaders_validate_without_a_device() {
    for (source, format) in [
        (
            crysirror_shaders::wgsl::COMPOSITE_FILTER,
            "rgba32float",
        ),
        (
            crysirror_shaders::wgsl::COMPOSITE_FILTER,
            "rgba16float",
        ),
        (crysirror_shaders::wgsl::COMPOSITE, ""),
    ] {
        let source = source.replace("__OUTPUT_FORMAT__", format);
        let module = naga::front::wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap();
    }
}
#[test]
#[ignore = "requires a real GPU; execute explicitly; no display or game data"]
fn gpu_box_byte_quantization_dim_max_radius_and_static_live_inputs() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    std::fs::write(root.path().join("project.json"),serde_json::to_vec(&json!({"schema":2,"name":"shared subtree effects","content_revision":"1","assets":"assets","canvas":[8,4],"clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]})).unwrap()).unwrap();
    let mut rt = Runtime::load(
        &root.path().join("project.json"),
        &root.path().join("state"),
    )
    .unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    eprintln!("shared subtree effect GPU: {:?}", gpu.adapter.get_info());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    submit(
        &mut rt,
        json!([
            node(1, None, 0, [0, 0, 8, 4], [255; 4], true),
            node(2, Some(1), 1, [0, 0, 1, 4], [0, 0, 0, 255], true),
            node(3, Some(1), 2, [1, 0, 1, 4], [128, 128, 128, 255], true),
            node(10, None, 3, [0, 0, 8, 4], [255; 4], false),
            node(11, Some(10), 4, [0, 0, 1, 4], [0, 0, 0, 255], true),
            node(12, Some(10), 5, [1, 0, 1, 4], [128, 128, 128, 255], true)
        ]),
    );
    begin(
        &mut rt,
        json!({"kind":"blur","before":[2,0],"after":[2,0],"dynamic":true}),
        500,
    );
    let filtered = capture(&mut renderer, &mut rt);
    // One 2D normalization, integer truncation, encoded RGB domain. A linear
    // mean of these 0/128/255 samples would be around 171, not 127.
    for channel in 0..3 {
        assert!(
            filtered.get_pixel(1, 1)[channel] == 127,
            "byte mean {:?}",
            filtered.get_pixel(1, 1)
        );
    }
    assert!(
        filtered.get_pixel(0, 1)[0] == 42,
        "replicated edge {:?}",
        filtered.get_pixel(0, 1)
    );
    submit(
        &mut rt,
        json!([{"op":"end_crossfade","id":1},{"op":"remove","id":1},{"op":"remove","id":10},node(1,None,0,[0,0,8,4],[255,0,0,255],true),node(10,None,1,[0,0,8,4],[0,0,0,255],false)]),
    );
    begin(
        &mut rt,
        json!({"kind":"blur","before":[0,0],"after":[0,0],"dynamic":false}),
        250,
    );
    // Headless logical ticks freeze effect inputs without a screenshot.
    renderer.advance_layer_histories(&mut rt.assets, &rt.host.engine.layers, [8,4]).unwrap();
    submit(&mut rt,json!([node(1,None,0,[0,0,8,4],[0,255,0,255],true)]));
    let frozen = capture(&mut renderer, &mut rt);
    assert!(frozen.get_pixel(2,1)[0]>0 && frozen.get_pixel(2,1)[1]==0,"headless input froze only at final capture");
    submit(
        &mut rt,
        json!([node(1, None, 0, [0, 0, 8, 4], [0, 0, 255, 255], true)]),
    );
    assert_eq!(
        capture(&mut renderer, &mut rt),
        frozen,
        "static input was recaptured"
    );
    submit(&mut rt, json!([{"op":"end_crossfade","id":1}]));
    begin(
        &mut rt,
        json!({"kind":"blur","before":[0,0],"after":[0,0],"dynamic":true}),
        250,
    );
    let live = capture(&mut renderer, &mut rt);
    assert_ne!(live, frozen, "new generation reused old snapshots");
    submit(
        &mut rt,
        json!([node(1, None, 0, [0, 0, 8, 4], [0, 255, 0, 255], true)]),
    );
    assert_ne!(
        capture(&mut renderer, &mut rt),
        live,
        "dynamic input was frozen"
    );
    // Coverage remains separate from encoded premultiplied colors.
    submit(
        &mut rt,
        json!([{"op":"end_crossfade","id":1},node(1,None,0,[0,0,8,4],[255,0,0,128],true),node(10,None,1,[0,0,8,4],[0,0,255,64],false)]),
    );
    begin(
        &mut rt,
        json!({"kind":"blur","before":[0,0],"after":[0,0],"dynamic":true}),
        500,
    );
    let alpha = capture(&mut renderer, &mut rt);
    assert!(
        alpha.get_pixel(2, 1)[3] == 96,
        "coverage {:?}",
        alpha.get_pixel(2, 1)
    );
    // Independent scalar u32 rule average at the maximum allowed 257x257
    // kernel: x=0 ->127, x=2 ->128. The one-level wipe distinguishes them.
    let mut rule = image::RgbaImage::from_pixel(8, 4, image::Rgba([255; 4]));
    for y in 0..4 {
        rule.put_pixel(0, y, image::Rgba([0, 0, 0, 255]));
    }
    rule.save(root.path().join("assets/rule.png")).unwrap();
    submit(
        &mut rt,
        json!([{"op":"end_crossfade","id":1},node(1,None,0,[0,0,8,4],[0,0,0,255],true),node(10,None,1,[0,0,8,4],[255;4],false)]),
    );
    let dim = json!({"kind":"dim","rule":{"asset":"rule.png","vague":1},"blur":[128,128],"negative":false,"acceleration":1.});
    begin(&mut rt, dim, 500);
    let mut mask = capture(&mut renderer, &mut rt);
    // Capture's async asset warmup may need another pass, without moving time.
    for _ in 0..100 {
        if mask.get_pixel(0, 1)[0] > 200 {
            break;
        }
        std::thread::yield_now();
        mask = capture(&mut renderer, &mut rt);
    }
    let mean = |x: i32| -> u32 {
        let sum: u32 = (-128..=128)
            .map(|dx| {
                if (x + dx).clamp(0, 7) == 0 {
                    0u32
                } else {
                    255u32
                }
            })
            .sum();
        (sum * 257) / (257 * 257)
    };
    for x in 0..8 {
        let expected = if mean(x as i32) < 128 { 254u8 } else { 0u8 };
        assert!(
            mask.get_pixel(x, 1)[0] == expected,
            "u32 max-radius reference x={x}, level={}, pixel={:?}",
            mean(x as i32),
            mask.get_pixel(x, 1)
        );
    }
    submit(&mut rt, json!([{"op":"end_crossfade","id":1}]));
    begin(
        &mut rt,
        json!({"kind":"dim","rule":{"asset":"rule.png","vague":1},"blur":[128,128],"negative":true,"acceleration":1.}),
        500,
    );
    let neg = capture(&mut renderer, &mut rt);
    for x in 0..8 {
        let expected = if 255 - mean(x as i32) < 128 {
            254u8
        } else {
            0u8
        };
        assert!(
            neg.get_pixel(x, 1)[0] == expected,
            "negative reference x={x}, level={}, pixel={:?}",
            255 - mean(x as i32),
            neg.get_pixel(x, 1)
        );
    }
}
#[test]
#[ignore = "requires a real GPU; execute explicitly; no display or game data"]
fn gpu_glitch_matches_the_cpu_reference_frame() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    std::fs::write(root.path().join("project.json"),serde_json::to_vec(&json!({"schema":2,"name":"shared glitch","content_revision":"1","assets":"assets","canvas":[8,4],"clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]})).unwrap()).unwrap();
    let mut rt = Runtime::load(&root.path().join("project.json"), &root.path().join("state")).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut nodes = vec![
        node(1, None, 0, [0, 0, 8, 4], [255; 4], true),
        node(10, None, 20, [0, 0, 8, 4], [0, 0, 0, 255], false),
    ];
    for x in 0..8u32 {
        let v = x as u8 * 30;
        nodes.push(node(2 + x, Some(1), 1 + x as i32, [x, 0, 1, 4 - x % 2], [v, 255 - v, 40 + v / 2, 255], true));
        nodes.push(node(11 + x, Some(10), 21 + x as i32, [x, x % 3, 1, 2], [200, v, 255 - v, 255], true));
    }
    submit(&mut rt, json!(nodes));
    let old = capture(&mut renderer, &mut rt);
    submit(&mut rt, json!([{"op":"put","layer":{"id":10,"order":[0,20],"rect":[0,0,8,4],"paint":{"kind":"solid","color":[0,0,0,255]},"visible":true}}]));
    let new = capture(&mut renderer, &mut rt);
    submit(&mut rt, json!([{"op":"put","layer":{"id":10,"order":[0,20],"rect":[0,0,8,4],"paint":{"kind":"solid","color":[0,0,0,255]},"visible":false}}]));
    let surface = |i: &image::RgbaImage| crysirror_image::ImageSurface { width: 8, height: 4, rgba: i.as_raw().clone() };
    for effect in [
        json!({"kind":"glitch","params":{"noise":3.,"shift":[6.,2.,1.],"probability":[0.9,0.6,0.7],"reset":0.05,"block":2},"mode":{"kind":"exchange","gamma_in":1.,"gamma_out":1.},"seed":9}),
        json!({"kind":"glitch","params":{"noise":2.,"shift":[5.,3.,2.],"probability":[0.8,0.5,0.9],"reset":0.0,"block":3},"mode":{"kind":"fade","fade_in":true,"gamma":0.5,"color":[255,0,64]},"seed":4}),
    ] {
        begin(&mut rt, effect.clone(), 500);
        let gpu_frame = capture(&mut renderer, &mut rt);
        let parsed: crysirror_scene::layer::SubtreeTransitionEffect = serde_json::from_value(effect).unwrap();
        let frame = parsed.glitch_frame(500, 1000, [8, 4]).unwrap();
        let cpu = frame.render(&surface(&old), &surface(&new)).unwrap();
        for (i, (g, c)) in gpu_frame.as_raw().iter().zip(&cpu.rgba).enumerate() {
            assert!((*g as i32 - *c as i32).abs() <= 1, "byte {i}: gpu {g} cpu {c}\ngpu {:?}\ncpu {:?}", gpu_frame.as_raw(), cpu.rgba);
        }
        submit(&mut rt, json!([{"op":"end_crossfade","id":1}]));
    }
}
