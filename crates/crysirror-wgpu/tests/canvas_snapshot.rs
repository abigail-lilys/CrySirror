// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. https://mozilla.org/MPL/2.0/.
//! Public engine-only frozen Canvas snapshots; no native VM or game data.
use crysirror_core::state::ClientId;
use crysirror_runtime::Runtime;
use crysirror_scene::{
    Primitive, ServiceBatch,
    layer::{Paint, rectangle},
};
use crysirror_wgpu::{Gpu, Renderer};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn stored_alpha_over_composites_colour_and_coverage_on_the_scene_target() {
    let (_root, mut rt, mut renderer) = fixture();
    submit(&mut rt, json!({"layers":[{"op":"put","layer":{
        "id":1, "rect":[2,2,4,4], "paint":{"kind":"solid","color":[114,30,54,94]},
        "blend":{"stored_byte":{"mode":"alpha_over255"}}
    }}]}));
    renderer.set_engine_frame(rt.host.engine.frame([16,16]).unwrap()).unwrap();
    for (clear, expected) in [
        ([0,0,0,0], [42,11,20,94]),
        ([0,0,0,255], [42,11,20,255]),
        ([255;4], [203,172,181,255]),
        ([48,96,160,255], [72,72,121,255]),
        ([90,51,16,128], [99,43,30,175]),
    ] {
        let img = renderer.capture(&rt.host.scene, &mut rt.assets, [16,16], clear).unwrap();
        assert_eq!(img.get_pixel(3,3).0, expected, "background {clear:?}");
        assert_eq!(img.get_pixel(1,1).0, clear);
    }
}

fn fixture() -> (tempfile::TempDir, Runtime, Renderer) {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("assets")).unwrap();
    std::fs::write(root.path().join("project.json"),serde_json::to_vec(&json!({"schema":2,"name":"immutable-snapshot","content_revision":"1","canvas":[16,16],"assets":"assets","clients":[{"name":"app","adapter":"crysirror-script-v1","game":"fixture"}]})).unwrap()).unwrap();
    let rt = Runtime::load(
        &root.path().join("project.json"),
        &root.path().join("state"),
    )
    .unwrap();
    let gpu = Arc::new(pollster::block_on(Gpu::request(&wgpu::Instance::default(), None)).unwrap());
    eprintln!("Canvas snapshot GPU: {:?}", gpu.adapter.get_info());
    (
        root,
        rt,
        Renderer::new(gpu, wgpu::TextureFormat::Rgba8UnormSrgb),
    )
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn rule_wipe_subtracts_the_stored_mask_byte_before_compositing_the_surface() {
    let (root, mut rt, mut renderer) = fixture();
    let assets = root.path().join("assets");
    image::RgbaImage::from_pixel(16, 16, image::Rgba([255u8; 4])).save(assets.join("incoming.png")).unwrap();
    let rule = image::RgbaImage::from_fn(16, 16, |x, _| {
        let mask = [0u8, 64, 128, 255][(x / 4) as usize];
        image::Rgba([mask, mask, mask, 255])
    });
    rule.save(assets.join("rule.png")).unwrap();
    for phase in [34i32, 238, 273, 512] {
        submit(&mut rt, json!({"layers":[
            {"op":"put","layer":{"id":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,255]}}},
            {"op":"put","layer":{"id":2,"order":[2,0],"rect":[0,0,16,16],"paint":{"kind":"image","asset":"incoming.png"},
             "filter":{"mask":{"asset":"rule.png","channel":"red","scale":-1,"offset":phase}},
             "blend":{"stored_byte":{"mode":"alpha_over255"}}}}
        ]}));
        let frame = capture(&mut rt, &mut renderer);
        for (x, mask) in [(1,0), (5,64), (9,128), (13,255)] {
            let gray = (phase - mask).clamp(0, 255) as u8;
            assert_eq!(frame.get_pixel(x, 8).0, [gray,gray,gray,255], "phase {phase}, rule {mask}");
        }
    }
}
fn submit(rt: &mut Runtime, value: serde_json::Value) {
    let batch: ServiceBatch = serde_json::from_value(value).unwrap();
    rt.host.engine.submit(ClientId(1), &batch).unwrap();
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn a_rule_limits_or_removes_existing_alpha_before_sampling() {
    let (dir, mut rt, mut renderer) = fixture();
    let assets = dir.path().join("assets");
    let source = image::RgbaImage::from_fn(16, 16, |_, y| {
        image::Rgba([255, 0, 0, [0, 40, 128, 255][y as usize / 4]])
    });
    source.save(assets.join("partial.png")).unwrap();
    image::RgbaImage::from_fn(16, 16, |x, _| {
        image::Rgba([[0, 64, 128, 255][x as usize / 4], 0, 0, 255])
    }).save(assets.join("rule.png")).unwrap();
    for phase in [0, 102, 204, 307, 409, 512] {
        for operation in ["limit", "subtract"] {
            submit(&mut rt, json!({"layers":[{"op":"put","layer":{
                "id":1,"rect":[0,0,16,16],"paint":{"kind":"image","asset":"partial.png"},
                "filter":{"mask":{"asset":"rule.png","channel":"red","scale":-1.0,
                    "offset":phase,"alpha_operation":operation}},
                "blend":{"stored_byte":{"mode":"alpha_over255"}}
            }}]}));
            let image = capture(&mut rt, &mut renderer);
            for (x, rule) in [(1,0), (5,64), (9,128), (13,255)] {
                let mask = (phase - rule).clamp(0i32, 255) as u8;
                for (y, alpha) in [(1,0u8), (5,40), (9,128), (13,255)] {
                    let expected = if operation == "limit" { alpha.min(mask) } else { alpha.saturating_sub(mask) };
                    assert_eq!(image.get_pixel(x,y).0, [expected, 0, 0, expected], "{operation} at phase {phase}");
                }
            }
        }
    }
}
fn capture(rt: &mut Runtime, r: &mut Renderer) -> image::RgbaImage {
    r.set_engine_frame(rt.host.engine.frame([16, 16]).unwrap())
        .unwrap();
    r.capture(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4])
        .unwrap()
}
fn bakes(r: &mut Renderer) -> u64 {
    r.profile_report().unwrap()["snapshot_rasterizations"]
        .as_u64()
        .unwrap()
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn timed_sprites_use_sampled_alpha_and_release_the_previous_generation() {
    use crysirror_vfx::{screen::ScreenSpriteOptions, sprite_reveal::{RevealSprite, pack}};
    let (dir, mut rt, mut renderer) = fixture();
    let opts = ScreenSpriteOptions { canvas: [16, 16], anchor: [0.5, 0.5] };
    let sprite = RevealSprite { position: [5., 4.], scale: [1.; 2], radians: 0.,
        start_tick: 0, fade_ticks: 4 };
    let sprites = [sprite, RevealSprite { position: [11., 8.], radians: std::f32::consts::FRAC_PI_2,
        scale: [2., 1.], start_tick: 2, ..sprite }];
    for color in [[220u8, 19, 52, 128], [28, 109, 231, 128]] {
        let name = format!("reveal-{}.png", color[0]);
        image::RgbaImage::from_pixel(4, 2, image::Rgba(color))
            .save(dir.path().join("assets").join(&name)).unwrap();
        for tick in [0, 2, 4, 6, 6] {
            let frame = pack(&name, [4, 2], &opts, &sprites, tick).unwrap();
            submit(&mut rt, json!({"layers":[{"op":"put","layer":{
                "id":1,"rect":[0,0,16,16],"paint":{"kind":"mesh","frame":frame},
                "blend":{"stored_byte":{"mode":"alpha_over255"}}
            }}]}));
            renderer.set_engine_frame(rt.host.engine.frame([16, 16]).unwrap()).unwrap();
            for clear in [[0u8; 4], [255; 4]] {
                let image = renderer.capture(&rt.host.scene, &mut rt.assets, [16, 16], clear).unwrap();
                for (index, x, y) in [(0, 4, 4), (1, 11, 10)] {
                    let pixel = image.get_pixel(x, y).0;
                    let alpha = (u32::from(sprites[index].opacity(tick)) * 128 + 127) / 255;
                    let over = |src: u8, dst: u8| {
                        ((u32::from(src) * alpha + u32::from(dst) * (255 - alpha) + 127) / 255) as u8
                    };
                    let expected = [over(color[0], clear[0]), over(color[1], clear[1]),
                        over(color[2], clear[2]), over(255, clear[3])];
                    assert!(pixel.iter().zip(expected).all(|(a,b)| a.abs_diff(b) <= 1),
                        "tick {tick}, sprite {index}, clear {clear:?}: got {pixel:?}, expected {expected:?}");
                }
                assert_eq!(image.get_pixel(14, 8).0, clear);
            }
        }
        submit(&mut rt, json!({"layers":[{"op":"remove","id":1}]}));
        assert!(capture(&mut rt, &mut renderer).pixels().all(|p| p.0 == [0; 4]));
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn displaced_rows_sample_the_source_on_restart_and_leave_clipped_edges_clear() {
    let (dir, mut rt, mut renderer) = fixture();
    let offsets = [0, -2, -1, 0, 3, 3, -20, 20, -8, 4, -5, 2, -3, 1, 1, 0];
    for generation in [0u8, 73] {
        let name = format!("rows-{generation}.png");
        let source = image::RgbaImage::from_fn(16, 16, |x, y| {
            image::Rgba([generation + x as u8 * 8, 200 - y as u8 * 5, (x * y) as u8, 255])
        });
        source.save(dir.path().join("assets").join(&name)).unwrap();
        let frame = crysirror_vfx::scanline_copy::pack_rows(&name, [16, 16], &offsets).unwrap();
        submit(&mut rt, json!({"layers":[{"op":"put","layer":{
            "id":1,"rect":[0,0,16,16],"paint":{"kind":"mesh","frame":frame},
            "blend":{"stored_byte":{"mode":"alpha_over255"}}
        }}]}));
        let result = capture(&mut rt, &mut renderer);
        for (x, y, pixel) in result.enumerate_pixels() {
            let sx = x as i32 - offsets[y as usize];
            let expected = if (0..16).contains(&sx) {
                source.get_pixel(sx as u32, y).0
            } else {
                [0; 4]
            };
            assert_eq!(pixel.0, expected, "generation {generation}, pixel {x},{y}");
        }
        // The logical canvas stays 16x16 when the presentation target doubles.
        // Two whole clipped rows and the uncovered left of the +3 band must
        // remain transparent away from the resampled band boundaries.
        let scaled = renderer.capture_scaled(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4], 2).unwrap();
        assert_eq!(scaled.dimensions(), (32, 32));
        assert_eq!(scaled.get_pixel(15, 13).0, [0; 4]);
        assert_eq!(scaled.get_pixel(1, 9).0, [0; 4]);
        assert_eq!(scaled.get_pixel(15, 9).0[3], 255);
        submit(&mut rt, json!({"layers":[{"op":"remove","id":1}]}));
        assert!(capture(&mut rt, &mut renderer).pixels().all(|p| p.0 == [0; 4]));
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn rotated_bitmap_samples_the_clipped_source_before_transforming() {
    let (_dir, mut rt, mut renderer) = fixture();
    let matrix = [0.8660254, 0.5, -0.5, 0.8660254, 6.0, 0.0];
    submit(&mut rt, json!({"canvases":[
        {"op":"create","id":1,"width":12,"height":12},
        {"op":"fill","id":1,"rect":[0,0,12,12],"color":[30,240,80,255],"replace":true},
        {"op":"create","id":2,"width":12,"height":12},
        {"op":"clear","id":2,"color":[0,0,0,0]},
        {"op":"copy","source":1,"destination":2,"rect":[3,0,3,12],"position":[3,0],"opacity":255,"replace":true},
        {"op":"create","id":3,"width":16,"height":16},
        {"op":"clear","id":3,"color":[0,0,0,0]},
        {"op":"transform_copy","source":2,"destination":3,"rect":[0,0,12,12],"matrix":matrix},
        {"op":"present","id":3,"layer":10,"order":0}
    ]}));
    let sliced = capture(&mut rt, &mut renderer);
    submit(&mut rt, json!({"canvases":[
        {"op":"clear","id":2,"color":[0,0,0,0]},
        {"op":"fill","id":2,"rect":[3,0,3,12],"color":[30,240,80,255],"replace":true},
        {"op":"clear","id":3,"color":[0,0,0,0]},
        {"op":"transform_copy","source":2,"destination":3,"rect":[0,0,12,12],"matrix":matrix}
    ]}));
    let reference = capture(&mut rt, &mut renderer);
    assert!(reference.pixels().any(|p| p[1] > 180));
    assert_eq!(sliced, reference);
}
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn text_cell_save_restore_keeps_translucent_background_outside_the_cell() {
    let (_root, mut rt, mut renderer) = fixture();
    submit(&mut rt, json!({"canvases":[
        {"op":"create","id":1,"width":16,"height":16},
        {"op":"clear","id":1,"color":[0,0,0,0]},
        {"op":"create","id":2,"width":16,"height":16},
        {"op":"present","id":1,"layer":10,"order":0}
    ]}));
    for y in 0..16 {
        submit(&mut rt, json!({"canvases":[{"op":"fill","id":1,
            "rect":[0,y,16,1],"color":[128,128,128,y*12],"replace":true}]}));
    }
    let before = capture(&mut rt, &mut renderer);
    for (x,y,w,h) in [(0,4,13,4),(3,5,8,2),(0,0,15,8),(2,10,7,4)] {
        submit(&mut rt,json!({"canvases":[
            {"op":"clear","id":2,"color":[255,255,255,0]},
            {"op":"copy","source":1,"destination":2,"rect":[x,y,w,h],"position":[0,0],"opacity":255},
            {"op":"copy","source":2,"destination":1,"rect":[0,0,w,h],"position":[x,y],"replace":true,"opacity":255}
        ]}));
        let after=capture(&mut rt,&mut renderer);
        for (a,b) in before.pixels().zip(after.pixels()) {
            assert!(a.0.iter().zip(b.0).all(|(a,b)|a.abs_diff(b)<=1),"saved region changed background: {a:?} -> {b:?}");
        }
    }
}
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn canvas_image_job_uses_engine_compositor_and_freezes_its_admitted_generation() {
    use crysirror_core::{image_processing::ImageProcessState,service::HostServices};
    let (_root,mut rt,mut renderer)=fixture();
    rt.set_canvas_image_presenter(true);
    submit(&mut rt,json!({"layers":[
        {"op":"put","layer":{"id":1,"rect":[0,0,4,4],"paint":{"kind":"solid","color":[0,0,0,0]}}},
        {"op":"put","layer":{"id":2,"parent":1,"rect":[0,0,4,4],"clip":[0,0,4,4],"opacity":128,"paint":{"kind":"solid","color":[0,0,0,0]}}},
        {"op":"put","layer":{"id":3,"parent":2,"rect":[0,0,3,4],"paint":{"kind":"solid","color":[255,0,0,255]}}},
        {"op":"put","layer":{"id":4,"parent":2,"rect":[1,0,3,4],"order":[0,2],"paint":{"kind":"solid","color":[255,0,0,255]}}}
    ]}));
    submit(&mut rt,json!({"canvases":[
        {"op":"create","id":10,"width":4,"height":4},
        {"op":"copy_subtree","source":1,"destination":10,"rect":[0,0,4,4],"position":[0,0]}
    ]}));
    let mut job=rt.host.begin_canvas_image(ClientId(1),10).unwrap();
    submit(&mut rt,json!({"canvases":[{"op":"clear","id":10,"color":[0,0,255,255]}],"layers":[{"op":"remove","id":1}]}));
    let until=Instant::now()+Duration::from_secs(30);
    let image=loop {
        rt.tick(0,Default::default()).unwrap();
        rt.prepare_canvas_images(|request,assets|renderer.snapshot_readback(assets,request.client,request.size,&request.layers)).unwrap();
        match job.poll().unwrap() {
            ImageProcessState::Ready(image)=>break image,
            ImageProcessState::Failed(reason)=>panic!("{reason}"),
            ImageProcessState::Pending=>{assert!(Instant::now()<until);std::thread::sleep(Duration::from_millis(1));},
        }
    };
    assert_eq!(image.size(),[4,4]);assert_eq!(image.client(),ClientId(1));assert!(!image.opaque());
    let rgba=image.rgba();
    for pixel in rgba.chunks_exact(4) {
        assert_eq!(pixel[3],128,"group alpha flattened per child: {pixel:?}");
        // ImageResources contain straight RGBA; unlike the final framebuffer,
        // the stored RGB has not yet been blended into a destination.
        assert_eq!(pixel,&[255,0,0,128],"frozen straight-alpha red");
    }
}
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn layer_prefix_freezes_the_current_backdrop_but_refuses_history() {
    use crysirror_core::{image_processing::ImageProcessState, service::HostServices};
    use crysirror_scene::layer::filters::LumaTone;
    let (_root, mut rt, mut renderer) = fixture();
    rt.set_canvas_image_presenter(true);
    let program = LumaTone {
        weights: [0.299, 0.587, 0.114],
        gain: [1.; 3],
        offset: [0.; 3],
        exponent: [1.; 3],
    }.layer_program(1.).unwrap();
    submit(&mut rt, json!({"layers":[
        {"op":"put","layer":{"id":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[255,0,0,255]}}},
        {"op":"put","layer":{"id":2,"rect":[0,0,16,16],"order":[1,0],"paint":{"kind":"backdrop"},"filter":{"program":program}}},
        {"op":"put","layer":{"id":3,"rect":[0,0,16,16],"order":[2,0],"paint":{"kind":"backdrop","history":true}}}
    ]}));
    assert!(matches!(
        rt.host.begin_layer_prefix_image(ClientId(1), [16, 16], [3, 0]),
        Err(crysirror_core::Error::Unsupported(_))
    ));
    let mut job = rt.host.begin_layer_prefix_image(ClientId(1), [16, 16], [2, 0]).unwrap();
    submit(&mut rt, json!({"layers":[{"op":"remove","id":1},{"op":"remove","id":2},{"op":"remove","id":3}]}));
    let deadline = Instant::now() + Duration::from_secs(30);
    let image = loop {
        rt.tick(0, Default::default()).unwrap();
        rt.prepare_canvas_images(|request, assets| {
            renderer.snapshot_readback(assets, request.client, request.size, &request.layers)
        }).unwrap();
        match job.poll().unwrap() {
            ImageProcessState::Ready(image) => break image,
            ImageProcessState::Failed(reason) => panic!("{reason}"),
            ImageProcessState::Pending => {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    };
    for pixel in image.rgba().chunks_exact(4) {
        assert_eq!(pixel[3], 255);
        assert!(pixel[..3].iter().all(|v| v.abs_diff(76) <= 1), "{pixel:?}");
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn frozen_canvas_composes_overlapping_children_before_group_opacity() {
    let (_root, mut rt, mut r) = fixture();
    submit(&mut rt,json!({"layers":[
        {"op":"put","layer":{"id":1,"rect":[0,0,4,4],"paint":{"kind":"solid","color":[0,0,0,0]}}},
        {"op":"put","layer":{"id":2,"parent":1,"rect":[0,0,4,4],"clip":[0,0,4,4],"opacity":128,"paint":{"kind":"solid","color":[0,0,0,0]}}},
        {"op":"put","layer":{"id":3,"parent":2,"rect":[0,0,3,4],"order":[0,1],"paint":{"kind":"solid","color":[255,0,0,255]}}},
        {"op":"put","layer":{"id":4,"parent":2,"rect":[1,0,3,4],"order":[0,2],"paint":{"kind":"solid","color":[255,0,0,255]}}}
    ]}));
    submit(&mut rt,json!({"canvases":[
        {"op":"create","id":10,"width":4,"height":4},
        {"op":"copy_subtree","source":1,"destination":10,"rect":[0,0,4,4],"position":[0,0]},
        {"op":"present","id":10,"layer":10,"order":10}
    ],"layers":[{"op":"set_visible","id":1,"visible":false}]}));
    let image=capture(&mut rt,&mut r);
    for x in 0..4 {
        let p=image.get_pixel(x,2).0;
        assert_eq!(p[3],128,"group alpha was applied independently to overlapping children at x={x}: {p:?}");
        assert!(p[0].abs_diff(188)<=2&&p[1]<=1&&p[2]<=1,"isolated red: {p:?}");
    }
    assert_eq!(image.get_pixel(5,5).0,[0,0,0,0]);
    submit(&mut rt,json!({"layers":[{"op":"put","layer":{"id":4,"parent":2,"rect":[1,0,3,4],"order":[0,2],"paint":{"kind":"solid","color":[0,255,0,255]}}}]}));
    assert_eq!(capture(&mut rt,&mut r),image,"frozen group changed with the live source");
}
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn native_canvas_colour_copy_ignores_source_alpha_and_keeps_destination_alpha_and_clip() {
    let (_root, mut rt, mut r) = fixture();
    submit(&mut rt,json!({"canvases":[
        {"op":"create","id":1,"width":8,"height":8},
        {"op":"clear","id":1,"color":[255,0,0,0]},
        {"op":"create","id":2,"width":8,"height":8},
        {"op":"clear","id":2,"color":[0,0,255,128]},
        {"op":"copy","source":1,"destination":2,"rect":[0,0,8,8],
            "position":[0,0],"opacity":255,"clip":[2,2,4,4],"atop":"copy"},
        {"op":"present","id":2,"layer":10,"order":0,"position":[0,0]}
    ]}));
    let image=capture(&mut rt,&mut r);
    let copied=image.get_pixel(3,3).0;
    assert_eq!(copied[3],128,"copy changed destination alpha: {copied:?}");
    assert!(copied[0].abs_diff(188)<=2 && copied[1]<=1 && copied[2]<=1,
        "source alpha incorrectly masked the RGB copy: {copied:?}");
    let outside=image.get_pixel(1,1).0;
    assert_eq!(outside[3],128);
    assert!(outside[0]<=1 && outside[1]<=1 && outside[2].abs_diff(188)<=2,
        "copy escaped its destination clip: {outside:?}");
    submit(&mut rt,json!({"canvases":[
        {"op":"clear","id":2,"color":[0,0,255,128]},
        {"op":"draw","id":2,"atop":"copy","layer":{
            "id":0,"rect":[2,2,4,4],"paint":{"kind":"solid","color":[255,0,0,0]}
        }}
    ]}));
    assert_eq!(capture(&mut rt,&mut r).get_pixel(3,3).0,copied,
        "direct colour-only draws must also preserve zero-alpha source RGB");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn repeated_clipped_thumbnail_updates_keep_last_rgb_and_destination_alpha() {
    let (_root, mut rt, mut r) = fixture();
    submit(&mut rt, json!({"canvases":[
        {"op":"create","id":1,"width":8,"height":8},
        {"op":"create","id":2,"width":8,"height":8},
        {"op":"clear","id":2,"color":[0,0,255,128]}
    ]}));
    for i in 0..90 {
        let color = if i % 2 == 0 { [255,0,0,0] } else { [0,255,0,0] };
        submit(&mut rt, json!({"canvases":[
            {"op":"clear","id":1,"color":color},
            {"op":"copy","source":1,"destination":2,"rect":[0,0,8,8],
             "position":[0,0],"opacity":255,"clip":[2,2,4,4],"atop":"copy"}
        ]}));
    }
    submit(&mut rt,json!({"canvases":[{"op":"present","id":2,"layer":10,"order":0}]}));
    let image = capture(&mut rt, &mut r);
    let center = image.get_pixel(3,3).0;
    let outside = image.get_pixel(1,1).0;
    assert!(center[0] <= 1 && center[1].abs_diff(188) <= 2 && center[2] <= 1 && center[3] == 128, "{center:?}");
    assert!(outside[0] <= 1 && outside[1] <= 1 && outside[2].abs_diff(188) <= 2 && outside[3] == 128, "{outside:?}");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn closing_a_scrolled_panel_freezes_the_visible_thumbnail() {
    let (_root, mut rt, mut renderer) = fixture();
    // The scroller has already frozen the thumbnail several times. Each
    // update replaces only RGB in its own target, retaining the old alpha.
    let mut tile = json!({"kind":"solid","color":[30,50,180,128]});
    for (x, color) in [(0,[255,0,0,255]), (2,[0,255,0,255]), (4,[255,240,0,255])] {
        tile = json!({"kind":"snapshot","size":[8,8],"layers":[
            {"id":1,"rect":[0,0,8,8],"paint":{"kind":"solid","color":[0,0,0,0]}},
            {"id":2,"parent":1,"order":[0,1],"rect":[0,0,8,8],"paint":tile},
            {"id":3,"parent":1,"order":[0,2],"rect":[x,2,4,4],"blend":"atop_copy",
             "paint":{"kind":"solid","color":color}}
        ]});
    }
    submit(&mut rt, json!({"layers":[
        {"op":"put","layer":{"id":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]}}},
        {"op":"put","layer":{"id":2,"parent":1,"rect":[2,1,8,8],"clip":[1,0,6,8],
         "opacity":150,"paint":tile}}
    ]}));
    let visible = capture(&mut rt, &mut renderer);
    assert!(visible.get_pixel(8,4)[3] > 30);
    assert_eq!(visible.get_pixel(2,4)[3], 0);
    submit(&mut rt, json!({"canvases":[
        {"op":"create","id":3,"width":16,"height":16},
        {"op":"copy_subtree","source":1,"destination":3,"rect":[0,0,16,16],"position":[0,0]},
        {"op":"present","id":3,"layer":10,"order":1}
    ],"layers":[{"op":"remove","id":1}]}));
    assert_eq!(capture(&mut rt, &mut renderer), visible);
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn native_canvas_compaction_materialization_preserves_pixels() {
    let (_root, mut rt, mut r) = fixture();
    submit(&mut rt,json!({"canvases":[
        {"op":"create","id":1,"width":8,"height":8},
        {"op":"present","id":1,"layer":10,"order":0,"position":[0,0]}
    ]}));
    let draws=vec![json!({"op":"draw","id":1,"layer":{
        "id":0,"rect":[0,0,8,8],"paint":{"kind":"solid","color":[200,40,10,1]}
    }});crysirror_scene::canvas::COMPACT_NODES+1];
    submit(&mut rt,json!({"canvases":draws}));
    let request=rt.host.engine.canvases.materialize_requests().pop().unwrap();
    let before=capture(&mut rt,&mut r);
    let image=r.materialize_snapshot(&mut rt.assets,request.client,request.size,&request.layers)
        .unwrap().expect("immutable solid dependencies are ready");
    let mut bytes=std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes,image::ImageOutputFormat::Png).unwrap();
    let name="__crysirror/materialized.png";
    rt.assets.register_generated(ClientId(1),name,bytes.into_inner()).unwrap();
    let engine=&mut rt.host.engine;
    engine.canvases.resolve_materialized(&request,name,&mut engine.layers).unwrap();
    let after=capture(&mut rt,&mut r);
    for (old,new) in before.as_raw().iter().zip(after.as_raw()) {
        assert!(old.abs_diff(*new)<=1,"materialization changed a pixel: {old} -> {new}");
    }
    assert!(rt.host.engine.canvases.materialize_requests().is_empty());
}
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn native_canvas_resize_does_not_resurrect_cropped_pixels() {
    let (_root,mut rt,mut r)=fixture();
    submit(&mut rt,json!({"canvases":[
        {"op":"create","id":1,"width":8,"height":8},
        {"op":"clear","id":1,"color":[255,0,0,255]},
        {"op":"resize","id":1,"width":4,"height":4},
        {"op":"resize","id":1,"width":8,"height":8},
        {"op":"present","id":1,"layer":10,"order":0,"position":[0,0]}
    ]}));
    let image=capture(&mut rt,&mut r);
    assert_eq!(image.get_pixel(1,1).0,[255,0,0,255]);
    assert_eq!(image.get_pixel(6,6).0,[0;4]);
}
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn copied_subtree_is_one_frozen_original_resolution_texture_under_opacity_and_scale() {
    let (_root, mut rt, mut r) = fixture();
    submit(
        &mut rt,
        json!({"layers":[
            {"op":"put","layer":{"id":1,"rect":[0,0,8,8],"order":[0,0],"paint":{"kind":"solid","color":[255,0,0,255]}}},
            {"op":"put","layer":{"id":2,"parent":1,"rect":[2,2,4,4],"order":[0,1],"paint":{"kind":"solid","color":[0,255,0,255]}}},
            {"op":"put","layer":{"id":100,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]}}}
        ]}),
    );
    submit(
        &mut rt,
        json!({"canvases":[
            {"op":"create","id":10,"width":8,"height":8},
            {"op":"clear","id":10,"color":[0,0,0,0]},
            {"op":"present","id":10,"layer":10,"parent":100,"order":10},
            {"op":"copy_subtree","source":1,"destination":10,"rect":[0,0,8,8],"position":[0,0]}
        ]}),
    );
    submit(
        &mut rt,
        json!({"layers":[{"op":"set_visible","id":1,"visible":false},{"op":"set_opacity","id":10,"opacity":128}]}),
    );
    let half = capture(&mut rt, &mut r);
    let overlap = half.get_pixel(3, 3).0;
    assert!(
        overlap[0] <= 1 && overlap[1].abs_diff(188) <= 2 && overlap[2] <= 1 && overlap[3] == 128,
        "per-child alpha leaked color: {overlap:?}"
    );
    assert_eq!(bakes(&mut r), 1);
    let frozen = rt
        .host
        .engine
        .frame([16, 16])
        .unwrap()
        .into_iter()
        .find(|p| matches!(p.paint, Paint::Snapshot { .. }))
        .unwrap()
        .paint;
    if let Paint::Snapshot { size, .. } = &frozen {
        assert_eq!(*size, [8, 8]);
    } else {
        panic!()
    }
    // Changing source state cannot change the captured graph or its GPU cache.
    submit(
        &mut rt,
        json!({"layers":[{"op":"put","layer":{"id":2,"parent":1,"rect":[2,2,4,4],"order":[0,1],"paint":{"kind":"solid","color":[0,0,255,255]}}}]}),
    );
    assert_eq!(capture(&mut rt, &mut r), half);
    assert_eq!(bakes(&mut r), 1);
    submit(
        &mut rt,
        json!({"layers":[{"op":"set_transform","id":10,"transform":{"scale_x":2,"scale_y":2}}]}),
    );
    let scaled = capture(&mut rt, &mut r);
    assert_eq!(scaled.get_pixel(7, 7).0, overlap);
    assert_eq!(bakes(&mut r), 1, "outer scaling rebaked snapshot");
    submit(
        &mut rt,
        json!({"layers":[{"op":"set_opacity","id":100,"opacity":128}]}),
    );
    let quarter = capture(&mut rt, &mut r);
    let p = quarter.get_pixel(7, 7).0;
    assert!(
        p[0] <= 1 && p[1].abs_diff(137) <= 2 && p[2] <= 1 && p[3] == 64,
        "ancestor opacity leaked: {p:?}"
    );
    assert_eq!(bakes(&mut r), 1);
    let now = rt
        .host
        .engine
        .frame([16, 16])
        .unwrap()
        .into_iter()
        .find(|p| matches!(p.paint, Paint::Snapshot { .. }))
        .unwrap()
        .paint;
    assert_eq!(
        serde_json::to_value(frozen).unwrap(),
        serde_json::to_value(now).unwrap()
    );
}
fn snapshot_image(name: &str) -> Primitive {
    let layer=serde_json::from_value(json!({"id":1,"rect":[0,0,4,4],"paint":{"kind":"image","asset":name,"tint":[255,255,255,255]}})).unwrap();
    rectangle(
        1,
        50,
        0,
        [0., 0., 4., 4.],
        Paint::Snapshot {
            size: [4, 4],
            layers: vec![layer].into(),
        },
        None,
        [0, 0],
    )
}
fn png(color: [u8; 4]) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba(color))
        .write_to(&mut bytes, image::ImageOutputFormat::Png)
        .unwrap();
    bytes.into_inner()
}
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn only_registered_immutable_images_can_publish_and_pending_is_not_cached_blank() {
    let (root, mut rt, mut r) = fixture();
    let name = "__crysirror/snapshot-blue.png";
    rt.assets
        .register_generated(ClientId(1), name, png([0, 0, 255, 255]))
        .unwrap();
    rt.assets.set_nonblocking(true);
    // Occupy the engine IO pool until one frame has observed Loading. This
    // proves the pending branch without relying on decoder/thread timing.
    let pool = rt.assets.io_tasks();
    let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let (started, arrivals) = std::sync::mpsc::channel();
    let mut blockers = Vec::new();
    for _ in 0..pool.stats().workers {
        let gate = gate.clone();
        let started = started.clone();
        blockers.push(
            pool.spawn(move |_| {
                started.send(()).unwrap();
                let (lock, wake) = &*gate;
                let _held = wake
                    .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(30), |released| {
                        !*released
                    })
                    .unwrap();
                Ok(())
            })
            .unwrap(),
        );
    }
    for _ in 0..blockers.len() {
        arrivals.recv_timeout(Duration::from_secs(5)).unwrap();
    }
    r.set_engine_frame(vec![snapshot_image(name)]).unwrap();
    let pending = r.capture(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4]);
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    for task in blockers {
        task.wait().unwrap();
    }
    assert_eq!(pending.unwrap().get_pixel(1, 1).0, [0; 4]);
    assert_eq!(
        bakes(&mut r),
        0,
        "Loading was published as a completed blank snapshot"
    );
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        r.set_engine_frame(vec![snapshot_image(name)]).unwrap();
        let shot = r
            .capture(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4])
            .unwrap();
        if shot.get_pixel(1, 1).0 == [0, 0, 255, 255] {
            assert_eq!(bakes(&mut r), 1);
            break;
        }
        assert_eq!(bakes(&mut r), 0, "pending frame published a blank product");
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert!(
        rt.assets
            .register_generated(ClientId(1), name, png([255, 0, 0, 255]))
            .is_err()
    );
    let dynamic = rt
        .assets
        .put_surface(ClientId(1), 1, 4, 4, vec![255; 64])
        .unwrap();
    std::fs::create_dir_all(root.path().join("assets/__crysirror")).unwrap();
    std::fs::write(
        root.path().join("assets/__crysirror/not-published.png"),
        png([255; 4]),
    )
    .unwrap();
    std::fs::write(root.path().join("assets/plain.png"), png([255; 4])).unwrap();
    // A plain project PNG is self-contained and pinned by content, so it may
    // enter a snapshot; unpublished engine names and dynamic surfaces may not.
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        r.set_engine_frame(vec![snapshot_image("plain.png")]).unwrap();
        let shot = r
            .capture(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4])
            .unwrap();
        if shot.get_pixel(1, 1).0 == [255; 4] {
            assert_eq!(bakes(&mut r), 2);
            break;
        }
        assert_eq!(bakes(&mut r), 1, "pending project image published a blank product");
        assert!(Instant::now() < end, "project image never finished loading");
        std::thread::yield_now();
    }
    for forbidden in ["__crysirror/not-published.png", &dynamic] {
        r.set_engine_frame(vec![snapshot_image(forbidden)]).unwrap();
        assert!(
            r.capture(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4])
                .is_err(),
            "unproved resource {forbidden}"
        );
    }
    r.set_engine_frame(vec![snapshot_image(name)]).unwrap();
    assert_eq!(
        r.capture(&rt.host.scene, &mut rt.assets, [16, 16], [0; 4])
            .unwrap()
            .get_pixel(1, 1)
            .0,
        [0, 0, 255, 255]
    );
    // The plain PNG snapshot and this one.
    assert_eq!(bakes(&mut r), 2);
}

#[test]
#[ignore = "requires a real wgpu adapter and a system font; execute explicitly"]
fn frozen_canvas_text_rasterizes_from_the_shared_font() {
    let font = test_font();
    let (_root, mut rt, mut r) = fixture();
    rt.assets.text.add_font("ui", font).unwrap();
    submit(
        &mut rt,
        json!({"layers":[{"op":"put","layer":{"id":100,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]}}}]}),
    );
    submit(
        &mut rt,
        json!({"canvases":[
            {"op":"create","id":10,"width":16,"height":16},
            {"op":"clear","id":10,"color":[0,0,0,255]},
            {"op":"draw","id":10,"layer":{"id":0,"rect":[0,0,16,16],"paint":{"kind":"text","text":"M","font":"ui","size":14,"color":[255,255,255,255],"layout":"simple-horizontal-v1"}}},
            {"op":"fade","id":10,"rect":[0,0,16,16],"opacity":200},
            {"op":"present","id":10,"layer":10,"parent":100,"order":10}
        ]}),
    );
    let frame = capture(&mut rt, &mut r);
    assert!(frame.pixels().any(|p| p.0[0] > 64), "frozen text is missing");
    assert_eq!(bakes(&mut r), 1);
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn bgra_presenter_materializes_rgba_snapshot_without_swapping_red_and_blue() {
    let (_root,mut rt,r)=fixture();
    let mut renderer=Renderer::new(r.gpu.clone(),wgpu::TextureFormat::Bgra8UnormSrgb);
    let layers=serde_json::from_value::<Vec<crysirror_scene::layer::LayerSpec>>(json!([
        {"id":1,"rect":[0,0,2,2],"paint":{"kind":"solid","color":[255,0,0,255]}}
    ])).unwrap();
    let layers=Arc::new(layers);
    let image=renderer.materialize_snapshot(&mut rt.assets,1,[2,2],&layers).unwrap().unwrap();
    assert!(image.pixels().all(|pixel|pixel.0==[255,0,0,255]));
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn same_size_snapshots_keep_independent_pixels_when_reusing_scratch() {
    let (_root, mut rt, mut renderer) = fixture();
    let mut commands = Vec::new();
    for (id, x, color) in [(1, 0, [255, 0, 0, 255]), (2, 8, [0, 0, 255, 255])] {
        commands.push(json!({"op":"put","layer":{
            "id":id,"rect":[x,0,8,8],"paint":{"kind":"snapshot","size":[8,8],
            "layers":[{"id":1,"rect":[0,0,8,8],"paint":{"kind":"solid","color":color}}]}
        }}));
    }
    submit(&mut rt, json!({"layers":commands.clone()}));
    let frame = capture(&mut rt, &mut renderer);
    assert_eq!(frame.get_pixel(4, 4).0, [255, 0, 0, 255]);
    assert_eq!(frame.get_pixel(12, 4).0, [0, 0, 255, 255]);
    assert_eq!(bakes(&mut renderer), 2);

    submit(&mut rt, json!({"layers":[{"op":"remove","id":1},{"op":"remove","id":2}]}));
    assert!(capture(&mut rt, &mut renderer).pixels().all(|p| p.0 == [0; 4]));
    submit(&mut rt, json!({"layers":commands}));
    assert_eq!(capture(&mut rt, &mut renderer), frame);
    assert_eq!(bakes(&mut renderer), 2, "retained cells should not rasterize again");
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn repeated_portrait_pages_render_each_placement_beyond_the_old_expansion_limit() {
    use crysirror_scene::layer::LayerSpec;
    let (_root, mut runtime, mut renderer) = fixture();
    let root: LayerSpec = serde_json::from_value(json!({
        "id":1,"rect":[0,0,1,1],"paint":{"kind":"solid","color":[0,0,0,0]}
    })).unwrap();
    let mut parts = vec![root.clone()];
    for id in 2..=2100 {
        let mut part = root.clone();
        part.id = id;
        part.parent = Some(1);
        part.visible = id == 2100;
        part.paint = Paint::Solid { color:[255,0,0,255] };
        parts.push(part);
    }
    let frozen = Paint::Snapshot { size:[1,1], layers:Arc::new(parts) };
    let mut scene_root = root.clone();
    scene_root.rect[2] = 9.;
    let mut scene = vec![scene_root];
    for x in 0..8 {
        let mut placement = root.clone();
        placement.id = 2+x;
        placement.parent = Some(1);
        placement.rect[0] = x as f32;
        placement.paint = frozen.clone();
        scene.push(placement);
    }
    let image = renderer.materialize_snapshot(&mut runtime.assets, 1, [9,1], &Arc::new(scene))
        .unwrap().unwrap();
    for x in 0..8 { assert_eq!(image.get_pixel(x,0).0, [255,0,0,255]); }
    assert_eq!(image.get_pixel(8,0).0[3], 0);
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn mesh_coverage_preserves_fractional_edges_and_clears_between_mask_sets() {
    use crysirror_puppet::{FramePart, PartBlend, PuppetFrame};

    let (_dir, mut rt, mut renderer) = fixture();
    let asset = "__crysirror/coverage-white.png";
    rt.assets.register_generated(ClientId(1), asset, png([255; 4])).unwrap();
    submit(&mut rt, json!({"layers":[{"op":"put","layer":{
        "id":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]}
    }}]}));
    let quad = |id: &str, range: [f32; 2], alpha, masks, invert_mask, visible| FramePart {
        id: id.into(), texture: 0,
        positions: vec![[range[0],0.], [range[1],0.], [range[1],16.], [range[0],16.]],
        uvs: vec![[0.,0.], [1.,0.], [1.,1.], [0.,1.]],
        indices: vec![0,1,2,0,2,3], colors: vec![[1.,1.,1.,alpha]; 4],
        blend: PartBlend::Normal, masks, screen: Vec::new(), alpha_transfer: None, invert_mask, visible,
    };
    let mut frame = PuppetFrame {
        layers: Vec::new(),
        stored_rgb: false, coverage_masks: true, size: [16.; 2], textures: vec![asset.into()],
        parts: vec![
            quad("quarter", [0.,16.], 0.25, vec![], false, false),
            quad("half", [0.,16.], 0.5, vec![], false, false),
            quad("inside", [0.,4.], 1., vec![0], false, true),
            quad("outside", [4.,8.], 1., vec![0], true, true),
            quad("union", [8.,12.], 1., vec![0,1], false, true),
            quad("fresh", [12.,16.], 1., vec![0], false, true),
        ],
    };
    for (continuous, expected) in [(true, [64u8,191,160,64]), (false, [0,255,255,0])] {
        frame.coverage_masks = continuous;
        let published = if continuous {
            frame.clone()
        } else {
            // Previous producers serialized neither field. Check both defaults through
            // the actual mask, texture resolve and final scene compositor.
            let mut old = frame.clone();
            for part in &mut old.parts {
                for color in &mut part.colors {
                    color[0] = 0.25;
                }
            }
            let wire = serde_json::to_value(old).unwrap();
            assert!(wire.get("coverage_masks").is_none() && wire.get("stored_rgb").is_none());
            serde_json::from_value(wire).unwrap()
        };
        rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(published)).unwrap();
        let image = capture(&mut rt, &mut renderer);
        if !continuous {
            // Linear 0.25 is approximately sRGB byte 137; the inverse stencil covers this pixel.
            assert!(image.get_pixel(6, 8)[0].abs_diff(137) <= 1);
        }
        for (x, alpha) in [2,6,10,14].into_iter().zip(expected) {
            let measured = image.get_pixel(x, 8)[3];
            assert!(measured.abs_diff(alpha) <= 1, "coverage={continuous} at {x}: {measured}, expected {alpha}");
        }
    }
    let mut empty = quad("empty stencil", [0.,16.], 1., vec![], false, false);
    empty.indices.clear();
    empty.positions.clear();
    empty.uvs.clear();
    empty.colors.clear();
    frame.parts = vec![
        empty,
        quad("inside an empty stencil", [0.,8.], 1., vec![0], false, true),
        quad("outside an empty stencil", [8.,16.], 1., vec![0], true, true),
    ];
    for fractional in [false, true] {
        frame.coverage_masks = fractional;
        rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(frame.clone())).unwrap();
        let image = capture(&mut rt, &mut renderer);
        assert_eq!(image.get_pixel(4,8)[3], 0);
        assert_eq!(image.get_pixel(12,8)[3], 255);
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn native_stored_grid_selects_the_adjacent_texel_at_a_normalized_boundary() {
    use crysirror_puppet::{FramePart, PartBlend, PuppetFrame};
    let (_root, mut rt, mut renderer) = fixture();
    let canvas = [300, 250];
    let asset = "__crysirror/grid-white.png";
    rt.assets.register_generated(ClientId(1), asset, png([255; 4])).unwrap();
    submit(&mut rt, json!({"layers":[{"op":"put","layer":{
        "id":1,"rect":[0,0,300,250],"paint":{"kind":"solid","color":[0,0,0,0]}
    }}]}));
    let quad = |id: &str, left, right, color, blend| FramePart {
        id: id.into(), texture: 0,
        positions: vec![[left, 0.], [right, 0.], [right, 250.], [left, 250.]],
        uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
        indices: vec![0, 1, 2, 0, 2, 3], colors: vec![color; 4],
        blend, masks: vec![], screen: Vec::new(), alpha_transfer: None, invert_mask: false, visible: true,
    };
    let frame = PuppetFrame {
        size: [300., 250.], stored_rgb: true, textures: vec![asset.into()],
        parts: vec![
            quad("background", 0., 300., [0., 0., 1., 1.], PartBlend::Normal),
            quad("coordinate stripe", 213., 214., [1., 0., 0., 1.], PartBlend::Normal),
            quad("grid", 0., 300., [1.; 4], PartBlend::Pixelate { columns: 12.try_into().unwrap() }),
        ], ..Default::default()
    };
    rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(frame)).unwrap();
    renderer.set_engine_frame(rt.host.engine.frame(canvas).unwrap()).unwrap();
    let image = renderer.capture(&rt.host.scene, &mut rt.assets, canvas, [0; 4]).unwrap();
    for (x, expected) in [(199, [0,0,255,255]), (200, [255,0,0,255]), (224, [255,0,0,255]), (225, [0,0,255,255])] {
        assert_eq!(image.get_pixel(x, 155).0, expected, "grid column at x={x}");
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn darken_mesh_reads_previous_parts_at_the_clipped_masked_destination() {
    use crysirror_puppet::{FramePart, PartBlend, PuppetFrame};
    let (_root, mut rt, mut renderer) = fixture();
    renderer.set_intermediate_gpu_profiling(true);
    let asset = "__crysirror/darken-white.png";
    rt.assets.register_generated(ClientId(1), asset, png([255; 4])).unwrap();
    submit(&mut rt, json!({"layers":[{"op":"put","layer":{
        "id":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]}
    }}]}));
    let quad = |id: &str, left, right, color, blend| FramePart {
        id: id.into(), texture: 0,
        positions: vec![[left, 2.], [right, 2.], [right, 12.], [left, 12.]],
        uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
        indices: vec![0, 1, 2, 0, 2, 3], colors: vec![color; 4],
        blend, masks: vec![], screen: Vec::new(), alpha_transfer: None, invert_mask: false, visible: true,
    };
    // Bright MODULATE2X over opaque black. Preserve the same pre-alpha
    // saturation when this colour pass also samples a half-coverage mask.
    for (covered, expected) in [(false, 128u8), (true, 64u8)] {
        let mut paint = quad("bright", 0., 15., [2.,1.,0.,0.5], PartBlend::Normal);
        let mut coverage = quad("coverage", 0., 15., [1.,1.,1.,0.5], PartBlend::Normal);
        coverage.visible = false;
        if covered { paint.masks.push(1); }
        let frame = PuppetFrame {
            layers: Vec::new(),
            stored_rgb: true, coverage_masks: true, size: [16.;2], textures: vec![asset.into()],
            parts: vec![quad("black", 0., 15., [0.,0.,0.,1.], PartBlend::Normal), coverage, paint],
        };
        rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(frame)).unwrap();
        renderer.set_engine_frame(rt.host.engine.frame([16;2]).unwrap()).unwrap();
        let shot = renderer.capture(&rt.host.scene, &mut rt.assets, [16;2], [0;4]).unwrap();
        let [r,g,b,a] = shot.get_pixel(7,7).0;
        assert!(r.abs_diff(expected) <= 1 && g.abs_diff(expected) <= 1 && b == 0 && a == 255,
                "stored source saturation, covered={covered}: {r},{g},{b},{a}");
    }
    let mut mask = quad("mask", 5., 10., [1.; 4], PartBlend::Normal);
    mask.visible = false;
    let mut shade = quad("shade", 3., 14., [0.25, 1., 0.5, 0.5], PartBlend::Darken);
    shade.masks.push(2);
    let frame = PuppetFrame {
        layers: Vec::new(),
        stored_rgb: false,
        coverage_masks: false,
        size: [16., 16.], textures: vec![asset.into()],
        parts: vec![
            quad("initial", -4., 3., [1.; 4], PartBlend::Darken),
            quad("base", 2., 15., [0.5, 0.25, 0.75, 1.], PartBlend::Normal),
            mask, shade,
            quad("second shade", 8., 12., [0., 0.125, 1., 1.], PartBlend::Darken),
        ],
    };
    for (profile, coverage, expected) in [
        ("default", false, [[188u8, 137, 225], [165, 137, 207], [0, 99, 207], [0, 99, 225]]),
        ("stored RGB", false, [[128, 64, 191], [96, 64, 159], [0, 32, 159], [0, 32, 191]]),
        ("stored RGB", true, [[128, 64, 191], [112, 64, 175], [0, 32, 175], [0, 32, 191]]),
    ] {
        let mut test_frame = frame.clone();
        test_frame.stored_rgb = profile == "stored RGB";
        test_frame.coverage_masks = coverage;
        if coverage {
            for color in &mut test_frame.parts[2].colors {
                color[3] = 0.5;
            }
        }
        rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(test_frame)).unwrap();
        let image = capture(&mut rt, &mut renderer);
        assert_eq!(image.get_pixel(1, 5).0[3], 0);
        for (x, channels) in [4, 6, 9, 11].into_iter().zip(expected) {
            let pixel = image.get_pixel(x, 5).0;
            assert_eq!(pixel[3], 255);
            assert!(channels.iter().zip(pixel).all(|(a, b)| a.abs_diff(b) <= 2),
                    "{profile} x={x}: {pixel:?} expected {channels:?}");
        }
    }

    // The D3D9 destination-reading dodge writes RGB once and retains alpha.
    // The second overlapping part must observe the first part's masked output.
    let mut dodge_frame = frame.clone();
    dodge_frame.stored_rgb = true;
    dodge_frame.coverage_masks = true;
    for (index, color, blend) in [
        (0, [1.; 4], PartBlend::ColorDodge),
        (1, [0.4, 0.4, 0.4, 1.], PartBlend::Normal),
        (2, [1., 1., 1., 0.5], PartBlend::Normal),
        (3, [0., 0.2, 0.8, 0.5], PartBlend::ColorDodge),
        (4, [0.5, 0., 0., 1.], PartBlend::ColorDodge),
    ] {
        let part = &mut dodge_frame.parts[index];
        part.colors.fill(color);
        part.blend = blend;
    }
    rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(dodge_frame)).unwrap();
    let gpu = capture(&mut rt, &mut renderer);
    assert_eq!(gpu.get_pixel(1, 5).0, [0; 4]);
    for (x, expected) in [(4, [102u8, 102, 102]), (6, [102, 108, 140]),
                          (9, [204, 108, 140]), (11, [204, 102, 102])] {
        let actual = gpu.get_pixel(x, 5).0;
        assert_eq!(actual[3], 255);
        assert!(expected.into_iter().zip(actual).all(|(e, a)| e.abs_diff(a) <= 2),
                "color dodge x={x}: {actual:?}, expected {expected:?}");
    }
    // The native dodge shader reads an 8-bit destination copy. An HDR
    // accumulator can hold values that disappear when sampled in byte space.
    let sub_byte = PuppetFrame {
        size: [16., 16.], stored_rgb: true, textures: vec![asset.into()],
        parts: vec![
            quad("sub-byte base", 0., 16., [0.25 / 255., 0.75 / 255., 0., 1.], PartBlend::Normal),
            quad("dodge white", 0., 16., [1.; 4], PartBlend::ColorDodge),
        ], ..Default::default()
    };
    let cpu = crysirror_puppet::cpu_snapshot::MeshSnapshot::new(sub_byte.clone(),
        vec![crysirror_puppet::cpu_snapshot::SnapshotTexture {
            size: [1, 1], rgba: vec![255; 4].into(),
        }]).unwrap().render([16, 16], &|| Ok(())).unwrap();
    rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(sub_byte)).unwrap();
    let gpu = capture(&mut rt, &mut renderer);
    let i = 4 * (5 * 16 + 4);
    assert_eq!((&cpu.rgba[i..i+4], gpu.get_pixel(4, 5).0), (&[0, 255, 0, 255][..], [0, 255, 0, 255]));
    // A three-pixel cell starting at x=15 reaches past the 16-pixel
    // canvas. The native repeat sampler wraps within the copy [9,16).
    let mut clipped_grid = PuppetFrame {
        size: [16., 16.], textures: vec![asset.into()],
        parts: vec![
            quad("blue base", 0., 16., [0., 0., 1., 1.], PartBlend::Normal),
            quad("crop origin", 9., 10., [1., 0., 0., 1.], PartBlend::Normal),
            quad("clipped grid", 11., 18., [1.; 4], PartBlend::Pixelate { columns: 7.try_into().unwrap() }),
        ], ..Default::default()
    };
    for (stored, expected) in [(false, [0, 0, 255, 255]), (true, [255, 0, 0, 255])] {
        clipped_grid.stored_rgb = stored;
        let cpu = crysirror_puppet::cpu_snapshot::MeshSnapshot::new(clipped_grid.clone(),
            vec![crysirror_puppet::cpu_snapshot::SnapshotTexture {
                size: [1, 1], rgba: vec![255; 4].into(),
            }]).unwrap().render([16, 16], &|| Ok(())).unwrap();
        rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(clipped_grid.clone())).unwrap();
        let gpu = capture(&mut rt, &mut renderer);
        let i = 4 * (5 * 16 + 15);
        assert_eq!((&cpu.rgba[i..i+4], gpu.get_pixel(15, 5).0), (&expected[..], expected));
    }
    for (mode, rgb) in [(PartBlend::Overlay, [66u8, 189, 128]),
                        (PartBlend::HardLight, [112u8, 143, 128])] {
        let probe = PuppetFrame {
            size: [16., 16.], stored_rgb: true, textures: vec![asset.into()],
            parts: vec![quad("base", 1., 14., [0.2, 0.8, 0.5, 1.], PartBlend::Normal),
                        quad("effect", 2., 12., [0.8, 0.2, 0.5, 0.5], mode)],
            ..Default::default()
        };
        rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(probe)).unwrap();
        let pixel = capture(&mut rt, &mut renderer).get_pixel(6, 5).0;
        assert_eq!(pixel[3], 255);
        assert!(rgb.into_iter().zip(pixel).all(|(e, a)| e.abs_diff(a) <= 2), "{mode:?}: {pixel:?}");
    }

    // Only two columns of the effect mesh are visible. Its cell centers
    // can lie outside the mesh and still read the earlier gradient.
    let mut gradient = quad("gradient", 0., 16., [0., 0., 0., 1.], PartBlend::Normal);
    gradient.colors[1][0] = 1.;
    gradient.colors[2][0] = 1.;
    let plain = PuppetFrame {
        size: [16., 16.], stored_rgb: true, textures: vec![asset.into()],
        parts: vec![gradient], ..Default::default()
    };
    rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(plain.clone())).unwrap();
    let original = capture(&mut rt, &mut renderer);
    let mut pixelated = plain;
    pixelated.parts.push(quad("grid", 7., 9., [0., 1., 0., 1.],
        PartBlend::Pixelate { columns: 4.try_into().unwrap() }));
    let cpu = crysirror_puppet::cpu_snapshot::MeshSnapshot::new(pixelated.clone(),
        vec![crysirror_puppet::cpu_snapshot::SnapshotTexture {
            size: [1, 1], rgba: vec![255; 4].into(),
        }]).unwrap().render([16, 16], &|| Ok(())).unwrap();
    rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(pixelated)).unwrap();
    let gpu = capture(&mut rt, &mut renderer);
    for (x, source_x) in [(6, 6), (7, 6), (8, 10), (9, 9)] {
        let expected = original.get_pixel(source_x, 5).0;
        let got = gpu.get_pixel(x, 5).0;
        let at = (5 * 16 + x as usize) * 4;
        assert!(expected.iter().zip(got).all(|(e, a)| e.abs_diff(a) <= 2));
        assert!(expected.iter().zip(&cpu.rgba[at..at+4]).all(|(e, a)| e.abs_diff(*a) <= 2));
    }

    // The CPU snapshot supports unmasked meshes. Feed both implementations the
    // same texture and frame, including vertex modulation and a Darken overlap.
    use crysirror_puppet::cpu_snapshot::{MeshSnapshot, SnapshotTexture};
    let texture = [104, 180, 216, 255];
    let asset = "__crysirror/darken-modulation.png";
    rt.assets.register_generated(ClientId(1), asset, png(texture)).unwrap();
    for stored_rgb in [false, true] {
        let probe = PuppetFrame {
            size: [16., 16.],
            stored_rgb,
            textures: vec![asset.into()],
            parts: vec![
                quad("base", 1., 14., [1.5, 0.5, 0.75, 1.], PartBlend::Normal),
                quad("shade", 5., 10., [0.25, 0.75, 1.25, 0.5], PartBlend::Darken),
            ],
            ..Default::default()
        };
        let cpu = MeshSnapshot::new(probe.clone(), vec![SnapshotTexture {
            size: [4, 4],
            rgba: texture.repeat(16).into(),
        }]).unwrap().render([16, 16], &|| Ok(())).unwrap();
        rt.host.engine.layers.set_dynamic_puppet(1, 1, Arc::new(probe)).unwrap();
        let gpu = capture(&mut rt, &mut renderer);
        assert_eq!(cpu.rgba.len(), gpu.as_raw().len());
        let mut max_delta = [0u8; 4];
        for (expected, actual) in cpu.rgba.chunks_exact(4).zip(gpu.pixels()) {
            for channel in 0..4 {
                max_delta[channel] = max_delta[channel].max(expected[channel].abs_diff(actual[channel]));
            }
        }
        eprintln!("CPU/GPU puppet stored_rgb={stored_rgb} max channel delta {max_delta:?}");
        assert!(max_delta[..3].iter().all(|delta| *delta <= 2) && max_delta[3] == 0);
    }
    let active = renderer.profile_report().unwrap()["puppets"].clone();
    for key in ["referenced_sources", "output_textures", "layer_color_targets", "layer_stencil_targets",
                "coverage_targets", "destination_copies"] {
        assert_eq!(active[key], 1, "{key}: {active}");
    }
    let timing = renderer.profile_report_offline().unwrap();
    if timing["gpu_timestamps_enabled"] == true {
        let stages = timing["timings"]["stages"].as_array().unwrap();
        for name in ["gpu:puppet", "gpu:frame"] {
            assert!(stages.iter().any(|s| s["name"] == name && s["mean_us"].as_f64().unwrap_or(0.) > 0.), "{name}");
        }
    }
    submit(&mut rt, json!({"layers":[{"op":"remove","id":1}]}));
    // The next frame traverses the same empty layer set. Retiring the last
    // mask and destination copy must be idempotent across both submissions.
    for _ in 0..2 {
        capture(&mut rt, &mut renderer);
        let removed = renderer.profile_report().unwrap()["puppets"].clone();
        assert!(removed.as_object().unwrap().values().all(|n| n.as_u64() == Some(0)), "{removed}");
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn completed_dynamic_mesh_freezes_geometry_and_uses_shared_renderer_after_source_removal() {
    let (_root, mut rt, mut r)=fixture();
    let asset="__crysirror/frozen-mesh-white.png";
    rt.assets.register_generated(ClientId(1),asset,png([255;4])).unwrap();
    submit(&mut rt,json!({"layers":[
        {"op":"put","layer":{"id":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]}}},
        {"op":"put","layer":{"id":2,"parent":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]},"order":[0,1]}}
    ]}));
    let frame=crysirror_puppet::PuppetFrame {
        layers: Vec::new(),
        stored_rgb: false,
        coverage_masks: false,
        size:[16.,16.],textures:vec![asset.into()],parts:vec![crysirror_puppet::FramePart{
            id:"quad".into(),texture:0,positions:vec![[2.,2.],[10.,2.],[10.,10.],[2.,10.]],
            uvs:vec![[0.,0.],[1.,0.],[1.,1.],[0.,1.]],indices:vec![0,1,2,0,2,3],
            colors:vec![[1.,0.,0.,1.];4],screen:Vec::new(),blend:crysirror_puppet::PartBlend::Normal,
            masks:vec![],alpha_transfer: None, invert_mask:false,visible:true,
        }],
    };
    rt.host.engine.layers.set_dynamic_puppet(1,2,Arc::new(frame.clone())).unwrap();
    let before=capture(&mut rt,&mut r);
    assert!(before.get_pixel(5,5).0[0]>=250);
    submit(&mut rt,json!({"canvases":[
        {"op":"create","id":10,"width":16,"height":16},
        {"op":"clear","id":10,"color":[0,0,0,0]},
        {"op":"copy_subtree","source":1,"destination":10,"rect":[0,0,16,16],"position":[0,0]},
        {"op":"present","id":10,"layer":10,"order":10}
    ],"layers":[{"op":"remove","id":1}]}));
    let frozen=capture(&mut rt,&mut r);
    assert_eq!(before,frozen,"mesh geometry/blend changed during engine snapshot capture");
    assert_eq!(bakes(&mut r),1);
    submit(&mut rt,json!({"layers":[{"op":"set_opacity","id":10,"opacity":128}]}));
    let half=capture(&mut rt,&mut r).get_pixel(5,5).0;
    assert_eq!(half[3],128);assert!(half[0].abs_diff(188)<=2&&half[1]<=1&&half[2]<=1,"{half:?}");
    assert_eq!(bakes(&mut r),1,"outer opacity should not re-evaluate captured mesh");
    submit(&mut rt,json!({"layers":[
        {"op":"put","layer":{"id":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]}}},
        {"op":"put","layer":{"id":2,"parent":1,"rect":[0,0,16,16],"paint":{"kind":"solid","color":[0,0,0,0]},"order":[0,1]}}
    ]}));
    let mut changed=frame;changed.parts[0].positions=vec![[4.,4.],[12.,4.],[12.,12.],[4.,12.]];
    changed.parts[0].colors=vec![[0.,0.,1.,1.];4];
    rt.host.engine.layers.set_dynamic_puppet(1,2,Arc::new(changed)).unwrap();
    submit(&mut rt,json!({"canvases":[
        {"op":"copy_subtree","source":1,"destination":10,"rect":[0,0,16,16],"position":[0,0]}
    ],"layers":[{"op":"remove","id":1},{"op":"set_opacity","id":10,"opacity":255}]}));
    let revised=capture(&mut rt,&mut r);
    assert_eq!(revised.get_pixel(3,3).0,[0;4]);
    assert!(revised.get_pixel(11,11).0[2]>=250,"mesh content was omitted from the snapshot cache identity");
    assert_eq!(bakes(&mut r),2);

}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn published_image_capture_keeps_admitted_resource_after_live_release_without_png_encoding(){
    use crysirror_core::{image_processing::{ImageInput,ImageProcessState},service::HostServices};
    let (_root,mut rt,mut renderer)=fixture();rt.set_canvas_image_presenter(true);
    let mut source=rt.host.image_metadata(ClientId(1)).unwrap().begin_process(ImageInput::Solid{size:[4,4],color:[255,0,0,255]},b"[]".as_slice().into()).unwrap();
    let deadline=Instant::now()+Duration::from_secs(10);
    let image=loop{match source.poll().unwrap(){ImageProcessState::Ready(r)=>break r,ImageProcessState::Failed(e)=>panic!("{e}"),ImageProcessState::Pending=>{}}assert!(Instant::now()<deadline);std::thread::yield_now();};
    let published=rt.host.publish_image_resource(ClientId(1),100,image).unwrap();let path=published.path.relative();
    submit(&mut rt,json!({"layers":[{"op":"put","layer":{"id":1,"rect":[0,0,4,4],"paint":{"kind":"image","asset":path}}}]}));
    submit(&mut rt,json!({"canvases":[{"op":"create","id":7,"width":4,"height":4},{"op":"copy_subtree","source":1,"destination":7,"rect":[0,0,4,4],"position":[0,0]}]}));
    let mut capture=rt.host.begin_canvas_image(ClientId(1),7).unwrap();
    submit(&mut rt,json!({"layers":[{"op":"remove","id":1}],"canvases":[{"op":"clear","id":7,"color":[0,0,255,255]}]}));
    rt.host.release_image_resource(ClientId(1),path).unwrap();rt.tick(0,Default::default()).unwrap();
    assert!(rt.assets.surface(ClientId(1),path).is_none(),"only the admitted capture retains this resource generation");
    let image=loop{
        rt.prepare_canvas_images(|request,assets|renderer.snapshot_readback(assets,request.client,request.size,&request.layers)).unwrap();
        match capture.poll().unwrap(){ImageProcessState::Ready(r)=>break r,ImageProcessState::Failed(e)=>panic!("{e}"),ImageProcessState::Pending=>{}}
        assert!(Instant::now()<deadline);std::thread::yield_now();
    };
    assert_eq!(image.size(),[4,4]);assert!(image.rgba().chunks_exact(4).all(|p|p==[255,0,0,255]));
    assert_eq!(rt.host.now_ms(),0);
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn same_size_snapshots_remain_independent_after_removal_and_recreation() {
    let (_root, mut rt, mut renderer) = fixture();
    let mut commands = Vec::new();
    for (id, x, color) in [(1, 0, [255, 0, 0, 255]), (2, 8, [0, 0, 255, 255])] {
        commands.push(json!({"op":"put","layer":{
            "id":id,"rect":[x,0,8,8],"paint":{"kind":"snapshot","size":[8,8],
            "layers":[{"id":1,"rect":[0,0,8,8],"paint":{"kind":"solid","color":color}}]}
        }}));
    }
    submit(&mut rt, json!({"layers":commands.clone()}));
    let frame = capture(&mut rt, &mut renderer);
    assert_eq!(frame.get_pixel(4, 4).0, [255, 0, 0, 255]);
    assert_eq!(frame.get_pixel(12, 4).0, [0, 0, 255, 255]);

    submit(&mut rt, json!({"layers":[{"op":"remove","id":1},{"op":"remove","id":2}]}));
    assert!(capture(&mut rt, &mut renderer).pixels().all(|p| p.0 == [0; 4]));
    submit(&mut rt, json!({"layers":commands}));
    assert_eq!(capture(&mut rt, &mut renderer), frame);
}

// Oversized image geometry and translucent meshes must stay inside the Fit
// viewport, including after target recreation and a retained-frame wipe.
#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn fit_clips_images_meshes_and_snapshots_at_all_four_edges() {
    use crysirror_puppet::{FramePart, PartBlend, PuppetFrame};
    use crysirror_scene::layer::TransitionFrame;
    use crysirror_wgpu::RenderTarget;
    let (_root, mut rt, mut renderer) = fixture();
    let key = "__crysirror/overscan.png";
    rt.assets
        .register_generated(ClientId(1), key, png([240, 90, 35, 255]))
        .unwrap();
    let source = serde_json::from_value(json!({"kind":"image","asset":key})).unwrap();
    let sprite = rectangle(1, 1, 0, [-8., -8., 32., 32.], source, None, [0, 0]);
    let mut snapshot = snapshot_image(key);
    snapshot.quad = sprite.quad;
    snapshot.extent = sprite.extent;
    snapshot.size = sprite.size;
    let mut mesh = rectangle(
        1,
        2,
        0,
        [0., 0., 16., 16.],
        Paint::Solid { color: [0; 4] },
        None,
        [1, 0],
    );
    mesh.puppet = Some(Arc::new(PuppetFrame {
        stored_rgb: true,
        coverage_masks: true,
        size: [16.; 2],
        textures: vec![key.into()],
        layers: vec![],
        parts: vec![FramePart {
            id: "overhang".into(),
            texture: 0,
            visible: true,
            blend: PartBlend::Normal,
            positions: vec![[-8., -8.], [24., -8.], [24., 24.], [-8., 24.]],
            uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
            indices: vec![0, 1, 2, 0, 2, 3],
            colors: vec![[1., 1., 1., 0.5]; 4],
            masks: vec![],
            screen: vec![],
            alpha_transfer: None,
            invert_mask: false,
        }],
    }));
    for [width, height] in [[64, 80], [80, 64], [64, 80]] {
        let target = renderer
            .gpu
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("fit test"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
        let view = target.create_view(&Default::default());
        for (index, item) in [&sprite, &mesh, &snapshot, &sprite].into_iter().enumerate() {
            renderer.set_engine_frame(vec![item.clone()]).unwrap();
            renderer
                .set_transition((index == 3).then_some(TransitionFrame {
                    owner: 1,
                    serial: 1,
                    code: 0,
                    options: [0; 16],
                    progress: 0.5,
                    mask: None,
                    generated_mask: false,
                }))
                .unwrap();
            renderer
                .render(
                    &rt.host.scene,
                    &mut rt.assets,
                    RenderTarget {
                        view: &view,
                        size: [width, height],
                    },
                    [16, 16],
                    [0, 0, 0, 255],
                )
                .unwrap();
            let pixels = renderer.read_texture(&target, width, height).unwrap();
            let (left, top) = ((width - 64) / 2, (height - 64) / 2);
            for (x, y, pixel) in pixels.enumerate_pixels() {
                let inside = (left..left + 64).contains(&x) && (top..top + 64).contains(&y);
                assert_eq!(pixel.0[..3] != [0; 3], inside, "pass {index} ({x},{y})");
                if inside && index == 1 {
                    assert!(pixel[0] > 0 && pixel[0] < 240);
                }
            }
        }
    }
}

fn test_font() -> Vec<u8> {
    use std::path::PathBuf;

    let path = match std::env::var_os("CRYSIRROR_TEST_FONT") {
        Some(path) => PathBuf::from(path),
        None if cfg!(windows) => PathBuf::from(
            std::env::var_os("WINDIR").expect("set CRYSIRROR_TEST_FONT to a readable TTF font"),
        ).join("Fonts/arial.ttf"),
        None if cfg!(target_os = "macos") => "/System/Library/Fonts/Supplemental/Arial.ttf".into(),
        None => panic!("set CRYSIRROR_TEST_FONT to a readable TTF font"),
    };
    std::fs::read(&path).unwrap_or_else(|error| {
        panic!("could not read {} ({error}). Set CRYSIRROR_TEST_FONT to a readable TTF font", path.display())
    })
}

#[test]
#[ignore = "requires a real wgpu adapter and a system font; execute explicitly"]
fn raster_glyph_view_applies_one_rule_across_both_glyphs() {
    let (root, mut rt, mut renderer) = fixture();
    rt.assets.text.add_font("ui", test_font()).unwrap();
    image::RgbaImage::from_fn(16, 16, |x, _| {
        let value = if x < 8 { 0u8 } else { 255 };
        image::Rgba([value, value, value, 255])
    })
    .save(root.path().join("assets/rule.png"))
    .unwrap();
    submit(&mut rt, json!({"layers":[{"op":"put","layer":{
        "id":1,"rect":[0,0,16,16],"visible":false,
        "paint":{"kind":"glyph_run","font":"ui","size":8,"color":[255,255,255,255],
                 "glyphs":[{"character":"M","baseline":[0,11]},
                           {"character":"M","baseline":[8,11]}]}
    }}]}));
    // With a per-glyph mask both Ms would lose their right half.
    for phase in [510, 255] {
        submit(&mut rt, json!({"layers":[{"op":"put","layer":{
            "id":2,"rect":[0,0,16,16],
            "paint":{"kind":"glyph_view","source":1,"raster_size":[16,16]},
            "filter":{"mask":{"asset":"rule.png","channel":"red","scale":-1,
                              "offset":phase,"preserve_source_alpha":true}}
        }}]}));
        let frame = capture(&mut rt, &mut renderer);
        let visible = |start| (start..start + 8).any(|x| {
            (0..16).any(|y| frame.get_pixel(x, y).0[3] > 64)
        });
        assert!(visible(0));
        assert_eq!(visible(8), phase == 510);
    }
}

#[test]
#[ignore = "requires a real wgpu adapter; execute explicitly"]
fn byte_table_blends_match_the_image_kernels_on_the_scene_target() {
    use crysirror_core::image_blend::ByteTableBlend;
    let (dir, mut rt, mut renderer) = fixture();
    let assets = dir.path().join("assets");
    let px = |x: u32, y: u32, k: u32| ((x * 37 + y * 101 + k * 59) % 256) as u8;
    let dst = image::RgbaImage::from_fn(16, 16, |x, y| image::Rgba([px(x, y, 0), px(x, y, 1), px(x, y, 2), 255]));
    let src = image::RgbaImage::from_fn(16, 16, |x, y| image::Rgba([px(y, x, 3), px(y, x, 4), px(y, x, 5), px(x + 3, y, 6)]));
    dst.save(assets.join("dst.png")).unwrap();
    src.save(assets.join("src.png")).unwrap();
    for blend in ByteTableBlend::ALL {
        for (opacity, alpha_channel) in [(256u16, true), (100, true), (256, false), (77, false)] {
            submit(&mut rt, json!({"layers":[
                {"op":"put","layer":{"id":1,"rect":[0,0,16,16],"paint":{"kind":"image","asset":"dst.png"}}},
                {"op":"put","layer":{"id":2,"order":[2,0],"rect":[0,0,16,16],"paint":{"kind":"image","asset":"src.png"},
                 "blend":{"stored_byte":{"mode":{"table":{"blend":blend,"opacity":opacity,"alpha_channel":alpha_channel}},"force_source_opaque":!alpha_channel}}}}
            ]}));
            let frame = capture(&mut rt, &mut renderer);
            for y in 0..16 {
                for x in 0..16 {
                    let source = src.get_pixel(x, y).0;
                    let source = if alpha_channel { source } else { [source[0], source[1], source[2], 255] };
                    let expected = crysirror_image::rgb_lut::byte_table::pixel(blend, dst.get_pixel(x, y).0, source, opacity, alpha_channel);
                    assert_eq!(frame.get_pixel(x, y).0, expected, "{blend:?} opacity {opacity} alpha {alpha_channel} at {x},{y}");
                }
            }
        }
    }
}
