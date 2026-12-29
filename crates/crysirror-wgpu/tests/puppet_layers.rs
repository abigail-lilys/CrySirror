// SPDX-License-Identifier: MPL-2.0
//! Puppet offscreen layers and Cubism 5.3 shader blends through the scene
//! renderer, against the `crysirror_puppet::cubism_blend` reference. No game
//! data: generated solid textures only.
use crysirror_core::state::ClientId;
use crysirror_puppet::{FramePart, PartBlend, PuppetFrame, cubism_blend};
use crysirror_runtime::Runtime;
use crysirror_scene::ServiceBatch;
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::json;
use std::sync::Arc;

fn png(color: [u8; 4]) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba(color)).write_to(&mut bytes, image::ImageOutputFormat::Png).unwrap();
    bytes.into_inner()
}

fn quad(id: &str, texture: u32, x: [f32; 2], color: [f32; 4], blend: PartBlend) -> FramePart {
    FramePart {
        id: id.into(),
        texture,
        positions: vec![[x[0], 0.], [x[1], 0.], [x[1], 16.], [x[0], 16.]],
        uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
        indices: vec![0, 1, 2, 0, 2, 3],
        colors: vec![color; 4],
        blend,
        masks: vec![],
        screen: Vec::new(),
        alpha_transfer: None,
        invert_mask: false,
        visible: true,
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn nested_layers_composite_with_cubism_blends_at_their_own_pixels() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    std::fs::write(
        root.path().join("project.json"),
        serde_json::to_vec(&json!({"schema":2,"name":"puppet-layers","content_revision":"1","canvas":[16,16],"assets":"assets","clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]})).unwrap(),
    )
    .unwrap();
    let mut rt = Runtime::load(&root.path().join("project.json"), &root.path().join("state")).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let (a, b) = ([200u8, 100, 50, 255], [60u8, 120, 180, 255]);
    rt.assets.register_generated(ClientId(1), "__crysirror/layer-a.png", png(a)).unwrap();
    rt.assets.register_generated(ClientId(1), "__crysirror/layer-b.png", png(b)).unwrap();
    let batch: ServiceBatch = serde_json::from_value(json!({"layers":[{"op":"put","layer":{
        "id":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]}
    }}]}))
    .unwrap();
    rt.host.engine.submit(ClientId(1), &batch).unwrap();
    let textures = vec!["__crysirror/layer-a.png".to_owned(), "__crysirror/layer-b.png".to_owned()];
    let frame_of = |parts, layers| PuppetFrame { stored_rgb: true, coverage_masks: true, size: [16.; 2], parts, textures: textures.clone(), layers };
    let screen = PartBlend::Cubism { color: 10, alpha: 0 };
    let multiply_atop = PartBlend::Cubism { color: 6, alpha: 1 };
    // Depth 2: A at 0.6 on the right, screened onto the cleared layer.
    let inner = frame_of(vec![quad("inner a", 0, [8., 16.], [1., 1., 1., 0.6], screen)], vec![]);
    // Depth 1: B on the left, then the inner layer over the whole canvas.
    let outer = frame_of(
        vec![quad("outer b", 1, [0., 8.], [1.; 4], PartBlend::Normal), quad("inner layer", 2, [-16., 32.], [1.; 4], PartBlend::Normal)],
        vec![inner],
    );
    // The frame: A at 0.8, then the outer layer at half opacity, multiplied atop.
    let frame = frame_of(
        vec![quad("base a", 0, [0., 16.], [1., 1., 1., 0.8], PartBlend::Normal), quad("outer layer", 2, [-16., 32.], [1., 1., 1., 0.5], multiply_atop)],
        vec![outer],
    );
    frame.validate().unwrap();
    rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(frame)).unwrap();
    renderer.set_engine_frame(rt.host.engine.frame([16, 16]).unwrap()).unwrap();
    let image = renderer.capture(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4]).unwrap();

    // Stored channels: texture bytes are the blend values.
    let rgb = |c: [u8; 4]| [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.);
    let dst = { let s = rgb(a); [s[0] * 0.8, s[1] * 0.8, s[2] * 0.8, 0.8] };
    for (x, source, alpha) in [(4, rgb(b), 1.), (12, rgb(a), 0.6)] {
        // The layer holds `source` at `alpha`; it composites at half opacity.
        let out = cubism_blend::composite(6, 1, source, alpha * 0.5, dst);
        // The capture holds sRGB-encoded linear colour premultiplied by alpha.
        let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        let encode = |v: f32| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1. / 2.4) - 0.055 };
        let expected: [u8; 4] = std::array::from_fn(|i| {
            let v = if i < 3 { encode(linear(out[i] / out[3]) * out[3]) } else { out[3] };
            (v * 255.).round() as u8
        });
        let measured = image.get_pixel(x, 8).0;
        for i in 0..4 {
            assert!(measured[i].abs_diff(expected[i]) <= 2, "x={x}: {measured:?}, expected {expected:?}");
        }
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn screen_colours_apply_after_the_multiply_colour() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    std::fs::write(
        root.path().join("project.json"),
        serde_json::to_vec(&json!({"schema":2,"name":"puppet-screen","content_revision":"1","canvas":[16,16],"assets":"assets","clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]})).unwrap(),
    )
    .unwrap();
    let mut rt = Runtime::load(&root.path().join("project.json"), &root.path().join("state")).unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    let mut renderer = Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let a = [200u8, 100, 50, 255];
    rt.assets.register_generated(ClientId(1), "__crysirror/screen-a.png", png(a)).unwrap();
    let batch: ServiceBatch = serde_json::from_value(json!({"layers":[{"op":"put","layer":{
        "id":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]}
    }}]}))
    .unwrap();
    rt.host.engine.submit(ClientId(1), &batch).unwrap();
    let (multiply, screen) = ([0.5, 1., 0.25], [0.2, 0.4, 0.6]);
    let mut part = quad("screened", 0, [0., 16.], [multiply[0], multiply[1], multiply[2], 1.], PartBlend::Normal);
    part.screen = vec![screen; 4];
    let frame = PuppetFrame { stored_rgb: true, coverage_masks: true, size: [16.; 2], parts: vec![part], textures: vec!["__crysirror/screen-a.png".into()], layers: vec![] };
    rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(frame)).unwrap();
    renderer.set_engine_frame(rt.host.engine.frame([16, 16]).unwrap()).unwrap();
    let image = renderer.capture(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4]).unwrap();
    let expected: [u8; 3] = std::array::from_fn(|i| {
        let c = f32::from(a[i]) / 255. * multiply[i];
        ((c + screen[i] - c * screen[i]) * 255.).round() as u8
    });
    let measured = image.get_pixel(8, 8).0;
    for i in 0..3 {
        assert!(measured[i].abs_diff(expected[i]) <= 2, "{measured:?}, expected {expected:?}");
    }
    assert_eq!(measured[3], 255);
}

